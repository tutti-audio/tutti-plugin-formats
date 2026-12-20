//! `background-state-context.h` (draft, `clap.background-state-context/1`): saving and loading a plugin's
//! state from a background thread.
//!
//! A plugin with a large state (sample data, a long history) can take long to save or load, and the main
//! thread is the one the user is typing on. A plugin with this extension has a second pair of state calls
//! that the host may make from a background thread. This is a draft: it may change in any CLAP release.
//!
//! The binding starts no thread. A save or a load is an inert job value, [`SaveJob`] or [`LoadJob`], that
//! owns the stream and the plugin's state slot; the app runs it where it likes with `run(self)`.
//!
//! # Using it
//!
//! 1. On the main thread, call [`Plugin::save_in_background`](crate::plugin::Plugin::save_in_background)
//!    with a [`Write`] that is `Send + 'static`, or
//!    [`Plugin::load_in_background`](crate::plugin::Plugin::load_in_background) with a [`Read`], and a
//!    [`StateContext`]. The plugin may be inactive or active. The call fails with
//!    [`ErrorKind::Unsupported`] when the plugin has no `clap.background-state-context/1`,
//!    [`ErrorKind::Malformed`] when it lacks the function, and [`ErrorKind::Busy`] when another background
//!    save or load holds the state slot.
//! 2. Move the job to a thread of the app's choice and call [`SaveJob::run`] or [`LoadJob::run`]. It
//!    **blocks** that thread for the length of the plugin's call, and gives back the stream with the
//!    result as a tuple `(stream, Result<(), Error>)`: the writer or reader is the app's again whether the
//!    call succeeded or not.
//! 3. Meanwhile the main thread may read [`Plugin::state_progress`](crate::plugin::Plugin::state_progress)
//!    and ask the plugin to stop with [`Plugin::cancel_state`](crate::plugin::Plugin::cancel_state) (see
//!    [`background_progress`](crate::ext::background_progress)).
//!
//! # While a job is out
//!
//! Background save and load must not run concurrently with a main-thread one (CLAP). So while a job is out
//! (made and not yet run to its end, or dropped) `state().save`, `state().load` and the contextual ones
//! answer [`ErrorKind::Busy`], and so does a second `save_in_background` or `load_in_background`. Every
//! other call of the plugin is unaffected. A job dropped without running frees the slot; one that ran
//! frees it when `run` returns.
//!
//! The job holds a lease on the instance as the activation jobs do (see
//! [`background_activation`](crate::ext::background_activation)): dropping or closing the plugin cancels
//! the job and waits for a call it is in, and a job that runs after the plugin was closed or dropped
//! returns [`ErrorKind::Gone`] without calling the plugin.
//!
//! The stream is valid on the thread that runs the job only: the plugin using it from another thread is
//! [`ErrorKind::Malformed`].
//!
//! # Examples
//!
//! ```no_run
//! use std::thread;
//!
//! use tutti_clap::ext::state_context::StateContext;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! // Save a project's state on a worker thread, and take the bytes back.
//! fn save(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
//!     let job = plugin.save_in_background(Vec::new(), StateContext::ForProject)?;
//!     let worker = thread::spawn(move || job.run());
//!     let (bytes, result) = worker.join().expect("the save thread panicked");
//!     result?;
//!     Ok(bytes)
//! }
//! # let _ = save;
//! ```

use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use clap_sys::plugin::clap_plugin;
use clap_sys::stream::{clap_istream, clap_ostream};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::background_progress::Job;
use crate::ext::state_context::StateContext;
use crate::plugin::PluginPtr;
use crate::shared::Shared;
use crate::stream::{InStream, OutStream};

pub(crate) type SaveFn = unsafe extern "C" fn(*const clap_plugin, *const clap_ostream, u32) -> bool;
pub(crate) type LoadFn = unsafe extern "C" fn(*const clap_plugin, *const clap_istream, u32) -> bool;

/// The state slot a background job holds; the slot is free again when this drops.
pub(crate) struct StateSlot(pub(crate) Arc<Shared>);

impl StateSlot {
    /// Takes the slot, or `None` when a job already holds it.
    pub(crate) fn take(shared: &Arc<Shared>) -> Option<StateSlot> {
        shared
            .state_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| StateSlot(Arc::clone(shared)))
    }
}

impl Drop for StateSlot {
    fn drop(&mut self) {
        self.0.state_busy.store(false, Ordering::Release);
    }
}

fn gone(operation: Operation) -> Error {
    Error::new(
        operation,
        ErrorKind::Gone,
        "the plugin was closed before the job ran",
    )
}

/// A state save to run on a background thread, writing to a `W`: made by
/// [`Plugin::save_in_background`](crate::plugin::Plugin::save_in_background), inert until
/// [`run`](Self::run). `Send + Sync` when `W` is. Dropping it unrun frees the state slot.
pub struct SaveJob<W> {
    pub(crate) writer: W,
    pub(crate) context: StateContext,
    pub(crate) call: SaveFn,
    pub(crate) plugin: PluginPtr,
    pub(crate) job: Arc<Job>,
    pub(crate) slot: StateSlot,
}

impl<W> fmt::Debug for SaveJob<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveJob").finish_non_exhaustive()
    }
}

impl<W: Write + Send> SaveJob<W> {
    /// Runs the plugin's `save_from_background_thread` (`[background-thread]`) on the calling thread, and
    /// frees the state slot. Returns the writer with the result.
    ///
    /// This **blocks** the calling thread for the length of the plugin's call, which includes every
    /// `write` the plugin makes to `W`; run it on a thread the app can spare.
    ///
    /// The stream is valid on this thread only. The writer comes back in every case, with what the plugin
    /// wrote before a failure still in it.
    ///
    /// # Errors
    ///
    /// The tuple's `Result` is, with the plugin called unless stated:
    ///
    /// - [`ErrorKind::Gone`], without calling the plugin, when the plugin was closed or dropped before the
    ///   job ran;
    /// - [`ErrorKind::Io`] when `W` returned an error (it is the error's source);
    /// - [`ErrorKind::Panicked`] when `W` panicked (its message is the source);
    /// - [`ErrorKind::Malformed`] when the plugin misused the stream: wrote from a null buffer, wrote
    ///   from inside the writer, or used the stream from another thread;
    /// - [`ErrorKind::Refused`] when the plugin returned false with none of those.
    ///
    /// A use of the stream from another thread outranks the rest; otherwise the first failure of the
    /// stream is the error, whatever the plugin returned afterward.
    pub fn run(self) -> (W, Result<(), Error>) {
        let SaveJob {
            mut writer,
            context,
            call,
            plugin,
            job,
            slot,
        } = self;
        let operation = Operation::StateContextSave;
        let state = job.call.lock();
        if state.closed {
            return (writer, Err(gone(operation)));
        }
        job.begin();
        let result = {
            let stream = OutStream::on_current_thread(&mut writer, &slot.0);
            let raw = stream.c_stream();
            // SAFETY: the plugin's own function, `[background-thread]`; `raw` and the stream it points at
            // outlive the call, and the lease keeps the instance alive.
            let accepted = unsafe { call(plugin.0.as_ptr(), &raw const raw, context.into()) };
            stream.finish(operation, accepted)
        };
        job.end();
        drop(state);
        (writer, result)
    }
}

/// A state load to run on a background thread, reading from an `R`: made by
/// [`Plugin::load_in_background`](crate::plugin::Plugin::load_in_background), inert until
/// [`run`](Self::run). `Send + Sync` when `R` is. Dropping it unrun frees the state slot.
pub struct LoadJob<R> {
    pub(crate) reader: R,
    pub(crate) context: StateContext,
    pub(crate) call: LoadFn,
    pub(crate) plugin: PluginPtr,
    pub(crate) job: Arc<Job>,
    pub(crate) slot: StateSlot,
}

impl<R> fmt::Debug for LoadJob<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadJob").finish_non_exhaustive()
    }
}

impl<R: Read + Send> LoadJob<R> {
    /// Runs the plugin's `load_from_background_thread` (`[background-thread]`) on the calling thread, and
    /// frees the state slot. Returns the reader with the result.
    ///
    /// This **blocks** the calling thread for the length of the plugin's call, which includes every `read`
    /// the plugin makes from `R`; run it on a thread the app can spare. The reader comes back in every case.
    ///
    /// # Errors
    ///
    /// The tuple's `Result` has the kinds of [`SaveJob::run`], with the reader for the writer:
    /// [`ErrorKind::Gone`] (the plugin is not called), [`ErrorKind::Io`], [`ErrorKind::Panicked`],
    /// [`ErrorKind::Malformed`] (the plugin read into a null buffer, read from inside the reader, or used
    /// the stream from another thread) and [`ErrorKind::Refused`].
    pub fn run(self) -> (R, Result<(), Error>) {
        let LoadJob {
            mut reader,
            context,
            call,
            plugin,
            job,
            slot,
        } = self;
        let operation = Operation::StateContextLoad;
        let state = job.call.lock();
        if state.closed {
            return (reader, Err(gone(operation)));
        }
        job.begin();
        let result = {
            let stream = InStream::on_current_thread(&mut reader, &slot.0);
            let raw = stream.c_stream();
            // SAFETY: as in `SaveJob::run`.
            let accepted = unsafe { call(plugin.0.as_ptr(), &raw const raw, context.into()) };
            stream.finish(operation, accepted)
        };
        job.end();
        drop(state);
        (reader, result)
    }
}

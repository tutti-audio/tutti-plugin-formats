//! `background-state-context.h` (draft, `clap.background-state-context/1`): saving and loading a plugin's
//! state from a background thread.
//!
//! [`Plugin::save_in_background`](crate::plugin::Plugin::save_in_background) and
//! [`Plugin::load_in_background`](crate::plugin::Plugin::load_in_background) make an inert job that owns
//! the stream and the plugin's state slot; the app runs it where it likes (`run(self)`). Background save and
//! load must not run concurrently with a main-thread one (CLAP), so while a job is out (made and not yet run
//! to its end, or dropped) `state().save`, `state().load` and the contextual ones answer
//! [`ErrorKind::Busy`](crate::ErrorKind::Busy). The job holds a lease on the instance as the activation jobs
//! do (see [`background_activation`](crate::ext::background_activation)).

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

/// A state save to run on a background thread, writing to a `W`.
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
    /// The stream is valid on this thread only. After the plugin was closed or dropped the call returns
    /// [`ErrorKind::Gone`] without calling the plugin.
    #[must_use]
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

/// A state load to run on a background thread, reading from an `R`.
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
    /// frees the state slot. Returns the reader with the result; see [`SaveJob::run`].
    #[must_use]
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

use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;

use clap_sys::plugin::clap_plugin;
use clap_sys::stream::{clap_istream, clap_ostream};

use crate::error::{Error, ErrorKind};
use crate::ext::background_progress::Job;
use crate::ext::state_context::StateContext;
use crate::host_state::HostState;
use crate::plugin::PluginPtr;
use crate::stream::{InStream, OutStream};

pub(crate) type SaveFn = unsafe extern "C" fn(*const clap_plugin, *const clap_ostream, u32) -> bool;
pub(crate) type LoadFn = unsafe extern "C" fn(*const clap_plugin, *const clap_istream, u32) -> bool;

/// The state slot a background job holds; the slot is free again when this drops.
pub(crate) struct StateSlot(pub(crate) Arc<HostState>);

impl StateSlot {
    /// Takes the slot, or `None` when a job already holds it.
    pub(crate) fn take(host_state: &Arc<HostState>) -> Option<StateSlot> {
        host_state
            .drafts
            .state_busy
            .claim()
            .then(|| StateSlot(Arc::clone(host_state)))
    }
}

impl Drop for StateSlot {
    fn drop(&mut self) {
        self.0.drafts.state_busy.release();
    }
}

fn gone(call: &'static str) -> Error {
    Error::new(
        ErrorKind::Gone,
        call,
        "the plugin was closed before the job ran",
    )
}

/// A state save to run on a background thread, writing to a `W`: made by
/// [`Plugin::save_in_background`](crate::Plugin::save_in_background), inert until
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
        let state = job.call.lock();
        if state.closed {
            return (writer, Err(gone("save the state in the background")));
        }
        job.begin();
        let result = {
            let stream = OutStream::on_current_thread(&mut writer, &slot.0);
            let raw = stream.c_stream();
            // SAFETY: the plugin's own function, `[background-thread]`; `raw` and the stream it points at
            // outlive the call, and the lease keeps the instance alive.
            let accepted = unsafe { call(plugin.0.as_ptr(), &raw const raw, context.into()) };
            stream.finish("save the state in the background", accepted)
        };
        job.end();
        drop(state);
        (writer, result)
    }
}

/// A state load to run on a background thread, reading from an `R`: made by
/// [`Plugin::load_in_background`](crate::Plugin::load_in_background), inert until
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
        let state = job.call.lock();
        if state.closed {
            return (reader, Err(gone("load the state in the background")));
        }
        job.begin();
        let result = {
            let stream = InStream::on_current_thread(&mut reader, &slot.0);
            let raw = stream.c_stream();
            // SAFETY: as in `SaveJob::run`.
            let accepted = unsafe { call(plugin.0.as_ptr(), &raw const raw, context.into()) };
            stream.finish("load the state in the background", accepted)
        };
        job.end();
        drop(state);
        (reader, result)
    }
}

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
            .jobs
            .state_busy
            .claim()
            .then(|| StateSlot(Arc::clone(host_state)))
    }
}

impl Drop for StateSlot {
    fn drop(&mut self) {
        self.0.jobs.state_busy.release();
    }
}

fn gone(call: &'static str) -> Error {
    Error::new(
        ErrorKind::Gone,
        call,
        "the plugin was closed before the job ran",
    )
}

/// Saves a plugin's state on a background thread, so that saving a large project does not freeze
/// it.
///
/// A plugin's *state* is the bytes a project keeps to bring it back. Make the job with
/// [`Plugin::save_in_background`](crate::Plugin::save_in_background) and [`run`](Self::run) it on a
/// thread of the app's. This is `clap_plugin_background_state_context`, a draft.
///
/// The job does nothing until run. It is `Send + Sync` when `W` is, and dropping it unrun frees the
/// plugin's state for the next job.
///
/// # Examples
///
/// Saving on another thread, then loading the bytes back the same way:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use std::io::Cursor;
/// use tutti_clap::StateContext;
///
/// let job = plugin.save_in_background(Vec::new(), StateContext::ForProject)?;
/// let (saved, result) = std::thread::spawn(move || job.run()).join().map_err(|_| "panicked")?;
/// result?;
/// assert!(!saved.is_empty());
///
/// let job = plugin.load_in_background(Cursor::new(saved), StateContext::ForProject)?;
/// let (_reader, result) = std::thread::spawn(move || job.run()).join().map_err(|_| "panicked")?;
/// result?;
/// # Ok(())
/// # }
/// ```
///
/// Saving on a worker thread:
///
/// ```no_run
/// use std::thread;
///
/// use tutti_clap::StateContext;
/// use tutti_clap::{Inactive, Plugin};
///
/// // Save a project's state on a worker thread, and take the bytes back.
/// fn save(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
///     let job = plugin.save_in_background(Vec::new(), StateContext::ForProject)?;
///     let worker = thread::spawn(move || job.run());
///     let (bytes, result) = worker.join().expect("the save thread panicked");
///     result?;
///     Ok(bytes)
/// }
/// # let _ = save;
/// ```
///
/// # Using it
///
/// The binding starts no thread. A save or a load is an inert job value that owns the stream and
/// the plugin's state slot. [`Plugin::save_in_background`](crate::Plugin::save_in_background) takes
/// a [`Write`] that is `Send + 'static`,
/// [`Plugin::load_in_background`](crate::Plugin::load_in_background) a [`Read`], and
/// both a [`StateContext`]. The plugin may be inactive or active. The call
/// fails with [`ErrorKind::Unsupported`] when the plugin has no
/// `clap.background-state-context/1`, [`ErrorKind::Malformed`] when it
/// lacks the function, and [`ErrorKind::Busy`] when another background save
/// or load holds the state slot. Meanwhile the main thread may read
/// [`Plugin::state_progress`](crate::Plugin::state_progress) and ask the plugin to stop with
/// [`Plugin::cancel_state`](crate::Plugin::cancel_state).
///
/// # While a job is out
///
/// Background save and load must not run concurrently with a main-thread one (CLAP). So while a job
/// is out (made and not yet run to its end, or dropped) `state().save`, `state().load` and the
/// contextual ones answer [`ErrorKind::Busy`], and so does a second
/// `save_in_background` or `load_in_background`. Every other call of the plugin is unaffected. A
/// job dropped without running frees the slot; one that ran frees it when `run` returns.
///
/// The job holds a lease on the instance as an [`ActivateJob`](crate::ActivateJob) does: dropping
/// or closing the plugin cancels the job and waits for a call it is in, and a job that runs after
/// the plugin was closed or dropped returns [`ErrorKind::Gone`] without
/// calling the plugin. The stream is valid on the thread that runs the job only: the plugin using
/// it from another thread is [`ErrorKind::Malformed`].
///
/// # Specification
///
/// `background-state-context.h` (draft, `clap.background-state-context/1`).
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
    /// Runs the plugin's `save_from_background_thread` (`[background-thread]`) on the calling
    /// thread, and frees the state slot. Returns the writer with the result.
    ///
    /// This **blocks** the calling thread for the length of the plugin's call, which includes every
    /// `write` the plugin makes to `W`; run it on a thread the app can spare.
    ///
    /// The stream is valid on this thread only. The writer comes back in every case, with what the
    /// plugin wrote before a failure still in it.
    ///
    /// # Errors
    ///
    /// The tuple's `Result` is, with the plugin called unless stated:
    ///
    /// - [`ErrorKind::Gone`], without calling the plugin, when the plugin was closed or dropped
    ///   before the job ran;
    /// - [`ErrorKind::Io`] when `W` returned an error (it is the error's source);
    /// - [`ErrorKind::Panicked`] when `W` panicked (its message is the source);
    /// - [`ErrorKind::Malformed`] when the plugin misused the stream: wrote from a null buffer,
    ///   wrote from inside the writer, or used the stream from another thread;
    /// - [`ErrorKind::Refused`] when the plugin returned false with none of those.
    ///
    /// A use of the stream from another thread outranks the rest; otherwise the first failure of
    /// the stream is the error, whatever the plugin returned afterward.
    ///
    /// # Examples
    ///
    /// See [`SaveJob`] for an example.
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

/// Loads a plugin's state on a background thread, reading from an `R`.
///
/// Make it with [`Plugin::load_in_background`](crate::Plugin::load_in_background), then
/// [`run`](Self::run) it. It is `Send + Sync` when `R` is, and dropping it unrun frees the plugin's
/// state for the next job. See [`SaveJob`] for an example.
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
    /// Runs the plugin's `load_from_background_thread` (`[background-thread]`) on the calling
    /// thread, and frees the state slot. Returns the reader with the result.
    ///
    /// This **blocks** the calling thread for the length of the plugin's call, which includes every
    /// `read` the plugin makes from `R`; run it on a thread the app can spare. The reader comes
    /// back in every case.
    ///
    /// # Errors
    ///
    /// The tuple's `Result` has the kinds of [`SaveJob::run`], with the reader for the writer:
    /// [`ErrorKind::Gone`] (the plugin is not called), [`ErrorKind::Io`], [`ErrorKind::Panicked`],
    /// [`ErrorKind::Malformed`] (the plugin read into a null buffer, read from inside the reader,
    /// or used the stream from another thread) and [`ErrorKind::Refused`].
    ///
    /// # Examples
    ///
    /// See [`SaveJob`] for an example.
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

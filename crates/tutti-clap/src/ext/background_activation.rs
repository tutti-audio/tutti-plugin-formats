use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use clap_sys::plugin::clap_plugin;

use crate::error::{Error, ErrorKind};
use crate::ext::background_progress::Job;
use crate::host_state::HostState;
use crate::plugin::PluginPtr;
use crate::plugin::activate::Ready;
use crate::plugin::activation::Activation;

/// What a transition job's call came to.
#[allow(
    clippy::large_enum_variant,
    reason = "one value per job, taken once by `finish`; boxing it would allocate for nothing"
)]
pub(crate) enum Outcome {
    /// `activate_from_background_thread`: the activation to install, or why there is none.
    Activated(Result<Ready, Error>),
    /// `deactivate_from_background_thread`: done, or why the plugin was not called.
    Deactivated(Result<(), Error>),
}

pub(crate) type ActivateFn = unsafe extern "C" fn(*mut clap_plugin, f64, u32, u32) -> bool;
pub(crate) type DeactivateFn = unsafe extern "C" fn(*const clap_plugin);

/// Starts a plugin on a background thread, so that the app's window stays responsive while it
/// loads.
///
/// A plugin that loads large samples may take seconds to *activate* (get ready to process audio).
/// Make the job with [`Plugin::activate_in_background`](crate::Plugin::activate_in_background), run
/// it on a thread of the app's, and give what it returns to
/// [`Plugin::finish`](crate::Plugin::finish). This is `clap_plugin_background_activation`, a draft.
///
/// The job is `Send` and not `Sync`, and does nothing until [`run`](Self::run).
///
/// # Examples
///
/// Activating on another thread, then deactivating the same way:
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
/// use tutti_clap::EventCapacity;
/// use tutti_clap::tutti_buffers::MaxBlock;
/// use tutti_clap::tutti_units::{SampleRate, Samples};
///
/// let (plugin, job) = plugin.activate_in_background::<f32>(
///     SampleRate::new(48_000.0).ok_or("rate")?,
///     Samples::new(1),
///     MaxBlock::new(Samples::new(256)).ok_or("block")?,
///     EventCapacity::new(16, 256),
/// )?;
/// let activated = std::thread::spawn(move || job.run()).join().map_err(|_| "panicked")?;
/// let (plugin, _processor) = plugin.finish(activated)?;
///
/// let (plugin, job) = plugin.deactivate_in_background()?;
/// let deactivated = std::thread::spawn(move || job.run()).join().map_err(|_| "panicked")?;
/// let _inactive = plugin.finish(deactivated)?;
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// A plugin's `activate` can take long (it loads samples, builds tables) and blocks whichever
/// thread calls it. A plugin with this extension has a second pair of calls that the host may make
/// from any thread but the main one. The binding starts no thread. A transition is a pair of inert
/// values the app runs where it likes: a job (`run(self)`) and the plugin in a transition state.
/// While one is out, `activate`, `deactivate` and every other call that needs the plugin inactive
/// or active do not exist.
///
/// 1. On the main thread, call
///    [`Plugin::activate_in_background`](crate::Plugin::activate_in_background) on an inactive
///    plugin with the arguments of [`activate`](crate::Plugin::activate). It reads the audio ports
///    and reserves the scratch here, then gives back the plugin as a
///    [`Plugin<Activating>`](crate::Activating) and the job. The call fails, giving the inactive
///    plugin back in a [`Failed<Inactive>`](crate::Failed), when the arguments are out of range,
///    the ports cannot be read, or the plugin has no `clap.background-activation/1`
///    ([`ErrorKind::Unsupported`]) or lacks
///    `activate_from_background_thread` ([`ErrorKind::Malformed`]).
/// 2. Move the job to a thread of the app's choice and call [`run`](Self::run).
/// 3. Meanwhile the main thread may read [`Plugin::progress`](crate::Plugin::progress), call
///    [`Plugin::cancel`](crate::Plugin::cancel), read the plugin's
///    [`Plugin::latency`](crate::Plugin::latency) once the activation succeeded, take notices and
///    host events, and drop or [close](crate::Plugin::close) the plugin. The other calls are not
///    defined on [`Activating`](crate::Activating).
/// 4. Carry the token back to the main thread and call [`Plugin::finish`](crate::Plugin::finish).
///    It gives the [`Plugin<Active>`](crate::Plugin) and its [`Processor`](crate::Processor), as
///    `activate` does.
///
/// A token that is another plugin's job gives the plugin back unchanged
/// ([`Unfinished::WrongJob`](crate::Unfinished::WrongJob)); a job that failed gives it back
/// inactive ([`Unfinished::Failed`](crate::Unfinished::Failed)). A job dropped without running
/// leaves the plugin activating: drop or close the plugin to undo it.
///
/// # Lifetime of a job
///
/// A job holds a lease on the instance: dropping or closing the plugin cancels the job (the
/// plugin's `is_canceled` answers true), and dropping it then waits for a call the job is in. A
/// plugin that ignores `is_canceled` makes that wait as long as its call takes.
/// [`Plugin::close`](crate::Plugin::close) never waits: it answers `Err(self)` while a job is in a
/// call. After the plugin was closed or dropped a job's `run` returns at once without calling the
/// plugin. Progress and cancelation are in [`Progress`](crate::Progress).
///
/// While the job runs, the main thread can show its progress:
///
/// ```no_run
/// use std::thread;
///
/// use tutti_clap::EventCapacity;
/// use tutti_clap::{Active, Inactive, Plugin, Processor};
/// use tutti_clap::tutti_buffers::MaxBlock;
/// use tutti_clap::tutti_units::{SampleRate, Samples};
///
/// // Activate on a worker thread, and read the plugin's progress from here while it runs.
/// fn bring_up(
///     plugin: Plugin<Inactive>,
///     rate: SampleRate,
///     min: Samples,
///     max: MaxBlock,
///     events: EventCapacity,
/// ) -> Result<(Plugin<Active>, Processor), Box<dyn std::error::Error>> {
///     let (activating, job) = plugin.activate_in_background::<f32>(rate, min, max, events)?;
///     let worker = thread::spawn(move || job.run());
///     while !worker.is_finished() {
///         if let Some(fraction) = activating.progress().fraction {
///             println!("activating: {fraction:?}");
///         }
///         thread::yield_now();
///     }
///     let done = worker.join().expect("the activation thread panicked");
///     Ok(activating.finish(done)?)
/// }
/// # let _ = bring_up;
/// ```
///
/// # Specification
///
/// `background-activation.h` (draft, `clap.background-activation/1`).
pub struct ActivateJob {
    pub(crate) plugin: PluginPtr,
    pub(crate) host_state: Arc<HostState>,
    pub(crate) job: Arc<Job>,
    pub(crate) call: ActivateFn,
    pub(crate) rate: f64,
    pub(crate) min: u32,
    pub(crate) max: u32,
    pub(crate) ready: Ready,
    pub(crate) _not_sync: PhantomData<Cell<()>>,
}

impl fmt::Debug for ActivateJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActivateJob").finish_non_exhaustive()
    }
}

/// What a job came to, to carry back to the main thread for
/// [`Plugin::finish`](crate::Plugin::finish). Never made except by running a job. `Send + Sync`.
///
/// It carries what the call returned, success or not: [`Plugin::finish`](crate::Plugin::finish)
/// turns a failure into an error that gives the plugin back.
pub struct Activated {
    pub(crate) job: Arc<Job>,
}

impl fmt::Debug for Activated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Activated").finish_non_exhaustive()
    }
}

impl ActivateJob {
    /// Runs the plugin's `activate_from_background_thread` (`[background-thread]`) on the calling
    /// thread.
    ///
    /// This **blocks** the calling thread for the length of the plugin's call; run it on a thread
    /// the app can spare, never on the audio thread or the main thread.
    ///
    /// The thread is the job's from the start of the call to its end, which is how the plugin's
    /// `background_progress` calls find it, and a `scratch_memory.reserve` it makes is accepted
    /// from it.
    ///
    /// There is no `Result` here: the failure is in the token, and
    /// [`Plugin::finish`](crate::Plugin::finish) reports it, giving the plugin back inactive.
    /// What the token carries:
    ///
    /// - success: the activation, installed by `finish`;
    /// - [`ErrorKind::Refused`] when the plugin's call returns false (the scratch reservation it
    ///   made is ended);
    /// - [`ErrorKind::Busy`] when this thread holds the plugin's audio-thread role: the call
    ///   returns at once without calling the plugin;
    /// - [`ErrorKind::Gone`] when the plugin was closed or dropped before the job ran: the same, at
    ///   once.
    ///
    /// # Examples
    ///
    /// See [`ActivateJob`] for an example.
    #[must_use]
    pub fn run(self) -> Activated {
        let ActivateJob {
            plugin,
            host_state,
            job,
            call,
            rate,
            min,
            max,
            ready,
            ..
        } = self;
        let mut state = job.call.lock();
        let outcome = if host_state.threads.is_audio_thread() {
            Err(Error::new(
                ErrorKind::Busy,
                "activate",
                "the job ran on a thread that holds the plugin's audio-thread role",
            ))
        } else if state.closed {
            Err(Error::new(
                ErrorKind::Gone,
                "activate",
                "the plugin was closed before the job ran",
            ))
        } else {
            job.begin();
            host_state.threads.set_activating(true);
            // SAFETY: the plugin's own function, `[background-thread]`; the lease (`state.closed` is false
            // and the lock is held) keeps the instance from being destroyed during the call.
            let accepted = unsafe { call(plugin.0.as_ptr(), rate, min, max) };
            host_state.threads.set_activating(false);
            job.end();
            if accepted {
                Ok(ready)
            } else {
                // A refused activation ends the reservation the plugin made on the way.
                host_state.release_scratch();
                Err(Error::new(
                    ErrorKind::Refused,
                    "activate",
                    "the plugin refused to activate",
                ))
            }
        };
        state.outcome = Some(Outcome::Activated(outcome));
        drop(state);
        Activated { job }
    }
}

/// The deactivation to run on a background thread, so that a slow one does not freeze the app.
///
/// Make it with [`Plugin::deactivate_in_background`](crate::Plugin::deactivate_in_background). It
/// is `Send` and not `Sync`, and does nothing until [`run`](Self::run).
///
/// [`Plugin::deactivate_in_background`](crate::Plugin::deactivate_in_background) on an active
/// plugin gives a [`Plugin<Deactivating>`](crate::Deactivating) and this job, [`run`](Self::run)
/// gives a [`Deactivated`] token, and [`Plugin::finish`](crate::Plugin::finish) takes it. The
/// activation's [`Processor`](crate::Processor) keeps working until the job runs: `run` takes the
/// audio-thread role, waiting for the block in flight (which is allowed off the audio thread),
/// stops processing if it is on, and calls the plugin. The `Processor` then answers
/// [`ErrorKind::Gone`].
pub struct DeactivateJob {
    pub(crate) plugin: PluginPtr,
    pub(crate) host_state: Arc<HostState>,
    pub(crate) activation: Arc<Activation>,
    pub(crate) job: Arc<Job>,
    pub(crate) call: DeactivateFn,
    pub(crate) _not_sync: PhantomData<Cell<()>>,
}

impl fmt::Debug for DeactivateJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeactivateJob").finish_non_exhaustive()
    }
}

/// What a deactivation job came to, for [`Plugin::finish`](crate::Plugin::finish). Never made
/// except by running a [`DeactivateJob`]. `Send + Sync`.
pub struct Deactivated {
    pub(crate) job: Arc<Job>,
}

impl fmt::Debug for Deactivated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deactivated").finish_non_exhaustive()
    }
}

impl DeactivateJob {
    /// Runs the deactivation (`[background-thread]`) on the calling thread: it takes the
    /// audio-thread role (waiting for the block in flight, which is allowed here), stops processing
    /// if it is on (this thread is the audio thread meanwhile), and calls
    /// `deactivate_from_background_thread`. The activation's [`Processor`](crate::Processor) then
    /// answers [`ErrorKind::Gone`].
    ///
    /// This **blocks** the calling thread for the wait on the block in flight and the length of the
    /// plugin's call. As [`ActivateJob::run`] it returns no `Result`: the result is in the token,
    /// and [`Plugin::finish`](crate::Plugin::finish) reports it, giving the plugin back active. The
    /// error is [`ErrorKind::Busy`] on a thread that holds this plugin's audio-thread role (the
    /// call returns at once without calling the plugin and the plugin stays active) and
    /// [`ErrorKind::Gone`] when the plugin was closed or dropped before the job ran; the plugin's
    /// call itself has no failure.
    ///
    /// # Examples
    ///
    /// See [`ActivateJob`] for an example.
    #[must_use]
    pub fn run(self) -> Deactivated {
        let DeactivateJob {
            plugin,
            host_state,
            activation,
            job,
            call,
            ..
        } = self;
        let mut state = job.call.lock();
        let outcome = if host_state.threads.is_audio_thread() {
            Err(Error::new(
                ErrorKind::Busy,
                "deactivate",
                "the job ran on a thread that holds the plugin's audio-thread role",
            ))
        } else if state.closed {
            Err(Error::new(
                ErrorKind::Gone,
                "deactivate",
                "the plugin was closed before the job ran",
            ))
        } else {
            job.begin();
            let mut activation_state = activation.state.lock();
            activation_state.gone = true;
            activation_state
                .ports
                .hand_back(&mut host_state.ports_off.lock());
            if activation_state.processing {
                host_state.threads.hold(false);
                if let Some(stop) = plugin.get().stop_processing {
                    // SAFETY: the plugin's own call; this thread holds the role, so it is the audio thread.
                    unsafe { stop(plugin.0.as_ptr()) };
                }
                activation_state.processing = false;
                host_state.threads.release();
            }
            activation.span.close(host_state.audio_totals());
            drop(activation_state);
            host_state.release_scratch();
            // SAFETY: the plugin's own function, `[background-thread]`, with the role released and the
            // lease held.
            unsafe { call(plugin.0.as_ptr()) };
            job.end();
            Ok(())
        };
        state.outcome = Some(Outcome::Deactivated(outcome));
        drop(state);
        Deactivated { job }
    }
}

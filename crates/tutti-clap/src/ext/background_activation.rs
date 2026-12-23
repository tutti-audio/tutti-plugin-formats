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

/// The activation to run on a background thread: made by
/// [`Plugin::activate_in_background`](crate::Plugin::activate_in_background). `Send`, not `Sync`.
///
/// It is inert until [`run`](Self::run); the module page has the order of calls.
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
/// It holds the outcome of the call, success or not: [`Plugin::finish`](crate::Plugin::finish)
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
    /// Runs the plugin's `activate_from_background_thread` (`[background-thread]`) on the calling thread.
    ///
    /// This **blocks** the calling thread for the length of the plugin's call; run it on a thread the app
    /// can spare, never on the audio thread or the main thread.
    ///
    /// The thread is the job's from the start of the call to its end, which is how the plugin's
    /// `background_progress` calls find it, and a `scratch_memory.reserve` it makes is accepted from it.
    ///
    /// There is no `Result` here: the failure is in the token, and
    /// [`Plugin::finish`](crate::Plugin::finish) reports it, giving the plugin back inactive.
    /// What the outcome carries:
    ///
    /// - success: the activation, installed by `finish`;
    /// - [`ErrorKind::Refused`] when the plugin's call returns false (the scratch reservation it made is
    ///   ended);
    /// - [`ErrorKind::Busy`] when this thread holds the plugin's audio-thread role: the call returns at once
    ///   without calling the plugin;
    /// - [`ErrorKind::Gone`] when the plugin was closed or dropped before the job ran: the same, at once.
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
                host_state.drafts.release_scratch();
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

/// The deactivation to run on a background thread: made by
/// [`Plugin::deactivate_in_background`](crate::Plugin::deactivate_in_background). `Send`, not `Sync`.
///
/// It is inert until [`run`](Self::run); the module page has the order of calls.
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

/// What a deactivation job came to, for [`Plugin::finish`](crate::Plugin::finish). Never made except
/// by running a [`DeactivateJob`]. `Send + Sync`.
pub struct Deactivated {
    pub(crate) job: Arc<Job>,
}

impl fmt::Debug for Deactivated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deactivated").finish_non_exhaustive()
    }
}

impl DeactivateJob {
    /// Runs the deactivation (`[background-thread]`) on the calling thread: it takes the audio-thread role
    /// (waiting for the block in flight, which is allowed here), stops processing if it is on (this thread
    /// is the audio thread meanwhile), and calls `deactivate_from_background_thread`. The activation's
    /// [`Processor`](crate::Processor) then answers [`ErrorKind::Gone`].
    ///
    /// This **blocks** the calling thread for the wait on the block in flight and the length of the plugin's
    /// call. As [`ActivateJob::run`] it returns no `Result`: the outcome is in the token, and
    /// [`Plugin::finish`](crate::Plugin::finish) reports it, giving the plugin back active. The
    /// outcome is [`ErrorKind::Busy`] on a thread that holds this plugin's audio-thread role (the call
    /// returns at once without calling the plugin and the plugin stays active) and [`ErrorKind::Gone`]
    /// when the plugin was closed or dropped before the job ran; the plugin's call itself has no failure.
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
            host_state.drafts.release_scratch();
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

//! `background-activation.h` (draft, `clap.background-activation/1`): activating and deactivating a plugin
//! from a background thread.
//!
//! The binding starts no thread. [`Plugin::activate_in_background`](crate::plugin::Plugin::activate_in_background)
//! gives the plugin in the transition state [`Activating`](crate::plugin::Activating) and an
//! [`ActivateJob`] that the app runs where it likes; [`Plugin::finish`](crate::plugin::Plugin::finish) takes
//! the [`Activated`] it returns. Deactivation is the same with [`DeactivateJob`] and
//! [`Deactivating`](crate::plugin::Deactivating).
//!
//! The exclusions CLAP states are the types: while a transition is out, `activate`, `deactivate` and every
//! other call that needs the plugin inactive or active do not exist. A job holds a lease on the instance:
//! dropping or closing the plugin cancels the job (`is_canceled` answers true), and dropping it then waits
//! for a call the job is in; a plugin that ignores `is_canceled` makes that wait as long as its call
//! takes. [`Plugin::close`](crate::plugin::Plugin::close) never waits: it answers `Err(self)` while a job is in
//! a call.

use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use clap_sys::plugin::clap_plugin;

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::background_progress::Job;
use crate::plugin::{PluginPtr, Ready, Role};
use crate::shared::Shared;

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
/// [`Plugin::activate_in_background`](crate::plugin::Plugin::activate_in_background). `Send`, not `Sync`.
pub struct ActivateJob {
    pub(crate) plugin: PluginPtr,
    pub(crate) shared: Arc<Shared>,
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
/// [`Plugin::finish`](crate::plugin::Plugin::finish). Never made except by running a job. `Send + Sync`.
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
    /// The thread is the job's from the start of the call to its end, which is how the plugin's
    /// `background_progress` calls find it, and a `scratch_memory.reserve` it makes is accepted from it. On a
    /// thread that holds this plugin's audio-thread role the call returns at once without calling the plugin:
    /// the outcome carries [`ErrorKind::Busy`]. After the plugin was closed or dropped it does the same with
    /// [`ErrorKind::Gone`].
    #[must_use]
    pub fn run(self) -> Activated {
        let ActivateJob {
            plugin,
            shared,
            job,
            call,
            rate,
            min,
            max,
            ready,
            ..
        } = self;
        let mut state = job.call.lock();
        let outcome = if shared.is_audio_thread() {
            Err(Error::new(
                Operation::Activate,
                ErrorKind::Busy,
                "the job ran on a thread that holds the plugin's audio-thread role",
            ))
        } else if state.closed {
            Err(Error::new(
                Operation::Activate,
                ErrorKind::Gone,
                "the plugin was closed before the job ran",
            ))
        } else {
            job.begin();
            shared.set_activating(true);
            // SAFETY: the plugin's own function, `[background-thread]`; the lease (`state.closed` is false
            // and the lock is held) keeps the instance from being destroyed during the call.
            let accepted = unsafe { call(plugin.0.as_ptr(), rate, min, max) };
            shared.set_activating(false);
            job.end();
            if accepted {
                Ok(ready)
            } else {
                // A refused activation ends the reservation the plugin made on the way.
                shared.release_scratch();
                Err(Error::new(
                    Operation::Activate,
                    ErrorKind::Refused,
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
/// [`Plugin::deactivate_in_background`](crate::plugin::Plugin::deactivate_in_background). `Send`, not `Sync`.
pub struct DeactivateJob {
    pub(crate) plugin: PluginPtr,
    pub(crate) shared: Arc<Shared>,
    pub(crate) role: Arc<Role>,
    pub(crate) job: Arc<Job>,
    pub(crate) call: DeactivateFn,
    pub(crate) _not_sync: PhantomData<Cell<()>>,
}

impl fmt::Debug for DeactivateJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeactivateJob").finish_non_exhaustive()
    }
}

/// What a deactivation job came to, for [`Plugin::finish`](crate::plugin::Plugin::finish). `Send + Sync`.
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
    /// [`Processor`](crate::plugin::Processor) then answers [`ErrorKind::Gone`].
    ///
    /// On a thread that holds this plugin's role the call returns at once without calling the plugin; the
    /// outcome carries [`ErrorKind::Busy`] and the plugin stays active.
    #[must_use]
    pub fn run(self) -> Deactivated {
        let DeactivateJob {
            plugin,
            shared,
            role,
            job,
            call,
            ..
        } = self;
        let mut state = job.call.lock();
        let outcome = if shared.is_audio_thread() {
            Err(Error::new(
                Operation::Deactivate,
                ErrorKind::Busy,
                "the job ran on a thread that holds the plugin's audio-thread role",
            ))
        } else if state.closed {
            Err(Error::new(
                Operation::Deactivate,
                ErrorKind::Gone,
                "the plugin was closed before the job ran",
            ))
        } else {
            job.begin();
            let mut role_state = role.state.lock();
            role_state.gone = true;
            if role_state.processing {
                shared.hold(false);
                if let Some(stop) = plugin.get().stop_processing {
                    // SAFETY: the plugin's own call; this thread holds the role, so it is the audio thread.
                    unsafe { stop(plugin.0.as_ptr()) };
                }
                role_state.processing = false;
                shared.release();
            }
            drop(role_state);
            shared.release_scratch();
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

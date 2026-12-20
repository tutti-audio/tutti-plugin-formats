//! `background-activation.h` (draft, `clap.background-activation/1`): activating and deactivating a plugin
//! from a background thread.
//!
//! A plugin's `activate` can take long (it loads samples, builds tables) and blocks whichever thread calls
//! it. A plugin with this extension has a second pair of calls that the host may make from any thread but
//! the main one, so the main thread stays free while it runs. This is a draft: it may change in any CLAP
//! release.
//!
//! The binding starts no thread. The transition is a pair of inert values the app runs where it likes: a
//! job (`run(self)`) and the plugin in a transition state. The exclusions CLAP states are the types: while
//! a transition is out, `activate`, `deactivate` and every other call that needs the plugin inactive or
//! active do not exist.
//!
//! # Activating in the background
//!
//! 1. On the main thread, call
//!    [`Plugin::activate_in_background`](crate::plugin::Plugin::activate_in_background) on an inactive
//!    plugin with the arguments of [`activate`](crate::plugin::Plugin::activate). It reads the audio ports
//!    and reserves the scratch here, then gives back the plugin as a
//!    [`Plugin<Activating>`](crate::plugin::Activating) and an [`ActivateJob`]. The call fails, giving the
//!    inactive plugin back in an [`ActivateError`](crate::error::ActivateError), when the arguments are out
//!    of range, the ports cannot be read, or the plugin has no `clap.background-activation/1`
//!    ([`ErrorKind::Unsupported`]) or lacks `activate_from_background_thread` ([`ErrorKind::Malformed`]).
//! 2. Move the job to a thread of the app's choice (it is `Send`, not `Sync`) and call
//!    [`ActivateJob::run`]. It **blocks** that thread for the length of the plugin's call, and returns an
//!    [`Activated`] token that is `Send + Sync`.
//! 3. Meanwhile the main thread may read [`Plugin::progress`](crate::plugin::Plugin::progress), call
//!    [`Plugin::cancel`](crate::plugin::Plugin::cancel), read the plugin's
//!    [`latency`](crate::plugin::Plugin::latency) once the activation succeeded, take notices and host
//!    events, and drop or [close](crate::plugin::Plugin::close) the plugin. Nothing else: the other calls
//!    are not defined on [`Activating`](crate::plugin::Activating).
//! 4. Carry the token back to the main thread and call
//!    [`Plugin::finish`](crate::plugin::Plugin::finish). It gives the
//!    [`Plugin<Active>`](crate::plugin::Plugin) and its [`Processor`](crate::plugin::Processor), as
//!    [`activate`](crate::plugin::Plugin::activate) does.
//!
//! A token that is another plugin's job gives the plugin back unchanged
//! ([`FinishActivationError::WrongJob`](crate::plugin::FinishActivationError::WrongJob)); a job that
//! failed gives it back inactive
//! ([`FinishActivationError::Failed`](crate::plugin::FinishActivationError::Failed)). A job dropped without
//! running leaves the plugin activating: drop or close the plugin to undo it.
//!
//! # Deactivating in the background
//!
//! The same with [`Plugin::deactivate_in_background`](crate::plugin::Plugin::deactivate_in_background) on an
//! active plugin, which gives a [`Plugin<Deactivating>`](crate::plugin::Deactivating) and a
//! [`DeactivateJob`], and [`DeactivateJob::run`], which gives a [`Deactivated`] token for
//! [`Plugin::finish`](crate::plugin::Plugin::finish). The activation's
//! [`Processor`](crate::plugin::Processor) keeps working until the job runs: `run` takes the audio-thread
//! role, waiting for the block in flight (which is allowed off the audio thread), stops processing if it
//! is on, and calls the plugin. The `Processor` then answers [`ErrorKind::Gone`].
//!
//! # Lifetime of a job
//!
//! A job holds a lease on the instance: dropping or closing the plugin cancels the job (the plugin's
//! `is_canceled` answers true), and dropping it then waits for a call the job is in; a plugin that ignores
//! `is_canceled` makes that wait as long as its call takes.
//! [`Plugin::close`](crate::plugin::Plugin::close) never waits: it answers `Err(self)` while a job is in a
//! call. After the plugin was closed or dropped a job's `run` returns at once without calling the plugin.
//! Progress and cancelation are in [`background_progress`](crate::ext::background_progress).
//!
//! # Examples
//!
//! ```no_run
//! use std::thread;
//!
//! use tutti_clap::events::EventCapacity;
//! use tutti_clap::plugin::{Active, Inactive, Plugin, Processor};
//! use tutti_clap::tutti_buffers::MaxBlock;
//! use tutti_clap::tutti_units::{SampleRate, Samples};
//!
//! // Activate on a worker thread, and read the plugin's progress from here while it runs.
//! fn bring_up(
//!     plugin: Plugin<Inactive>,
//!     rate: SampleRate,
//!     min: Samples,
//!     max: MaxBlock,
//!     events: EventCapacity,
//! ) -> Result<(Plugin<Active>, Processor), Box<dyn std::error::Error>> {
//!     let (activating, job) = plugin.activate_in_background(rate, min, max, events)?;
//!     let worker = thread::spawn(move || job.run());
//!     while !worker.is_finished() {
//!         if let Some(fraction) = activating.progress().fraction {
//!             println!("activating: {fraction:?}");
//!         }
//!         thread::yield_now();
//!     }
//!     let done = worker.join().expect("the activation thread panicked");
//!     Ok(activating.finish(done)?)
//! }
//! # let _ = bring_up;
//! ```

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
///
/// It is inert until [`run`](Self::run); the module page has the order of calls.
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
///
/// It holds the outcome of the call, success or not: [`Plugin::finish`](crate::plugin::Plugin::finish)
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
    /// [`Plugin::finish`](crate::plugin::Plugin::finish) reports it, giving the plugin back inactive.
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
///
/// It is inert until [`run`](Self::run); the module page has the order of calls.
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

/// What a deactivation job came to, for [`Plugin::finish`](crate::plugin::Plugin::finish). Never made except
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
    /// [`Processor`](crate::plugin::Processor) then answers [`ErrorKind::Gone`].
    ///
    /// This **blocks** the calling thread for the wait on the block in flight and the length of the plugin's
    /// call. As [`ActivateJob::run`] it returns no `Result`: the outcome is in the token, and
    /// [`Plugin::finish`](crate::plugin::Plugin::finish) reports it, giving the plugin back active. The
    /// outcome is [`ErrorKind::Busy`] on a thread that holds this plugin's audio-thread role (the call
    /// returns at once without calling the plugin and the plugin stays active) and [`ErrorKind::Gone`]
    /// when the plugin was closed or dropped before the job ran; the plugin's call itself has no failure.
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

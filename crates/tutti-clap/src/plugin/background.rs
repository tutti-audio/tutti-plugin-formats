//! Background activation, deactivation and state (`unstable-drafts`): the states in between and the
//! jobs.

use super::activate::frame_counts;
use super::audio_thread::Processor;
use super::states::{Active, Inactive, Main, State, sealed};
use super::{Inner, Plugin};
use crate::error::{Error, ErrorKind, Failed};
use crate::events::EventCapacity;
use crate::ext::latency::PluginLatency;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use tutti_buffers::MaxBlock;
use tutti_buffers::{Float, FloatWidth};
use tutti_units::SampleRate;
use tutti_units::Samples;

/// The state of a plugin whose activation runs on a background thread
/// ([`Plugin::activate_in_background`](crate::Plugin::activate_in_background)): none of the calls
/// that need it inactive or active exist.
#[derive(Debug)]
pub struct Activating;

/// The state of an active plugin whose deactivation runs on a background thread
/// ([`Plugin::deactivate_in_background`](crate::Plugin::deactivate_in_background)).
#[derive(Debug)]
pub struct Deactivating;

impl sealed::Sealed for Activating {}

impl sealed::Sealed for Deactivating {}

impl State for Activating {}

impl State for Deactivating {}

/// A [`Plugin`] state that is the transition of a background job: [`Activating`] or
/// [`Deactivating`].
pub trait Transition: State {}

impl Transition for Activating {}

impl Transition for Deactivating {}

impl Inner {
    /// Ends the lease of the background jobs the plugin has: cancels them, waits for a call they
    /// are in (`wait`) or answers `false` while one is, and undoes what the transition did: an
    /// activation nobody finished is deactivated; a deactivation that ran is taken as done.
    ///
    /// All or nothing: without `wait`, every job's call lock is taken before anything is canceled
    /// or closed, so a `false` leaves every job as it was.
    pub(super) fn settle_transition(&mut self, wait: bool) -> bool {
        use crate::ext::background_activation::Outcome;
        let state_job = self.host_state.jobs.state.lock().clone();
        let transition = self.transition.clone();
        if wait {
            // Canceled first, so a call in progress can end and release its lease.
            for job in state_job.iter().chain(transition.iter()) {
                job.cancel();
            }
        }
        fn acquire(
            job: &crate::ext::background_progress::Job,
            wait: bool,
        ) -> Option<impl std::ops::DerefMut<Target = crate::ext::background_progress::CallState> + '_>
        {
            if wait {
                Some(job.call.lock())
            } else {
                job.call.try_lock()
            }
        }
        let mut state_guard = match &state_job {
            Some(job) => match acquire(job, wait) {
                Some(guard) => Some(guard),
                None => return false,
            },
            None => None,
        };
        let mut transition_guard = match &transition {
            Some(job) => match acquire(job, wait) {
                Some(guard) => Some(guard),
                None => return false,
            },
            None => None,
        };
        // Every lease is held: from here nothing fails.
        for (job, guard) in [
            (&state_job, &mut state_guard),
            (&transition, &mut transition_guard),
        ] {
            if let (Some(job), Some(guard)) = (job, guard) {
                job.cancel();
                guard.closed = true;
            }
        }
        if state_job.is_some() {
            *self.host_state.jobs.state.lock() = None;
        }
        drop(state_guard);
        let Some(guard) = transition_guard.as_mut() else {
            return true;
        };
        let outcome = guard.outcome.take();
        drop(transition_guard);
        self.transition = None;
        *self.host_state.jobs.activation.lock() = None;
        match outcome {
            Some(Outcome::Activated(Ok(_))) => {
                self.host_state.release_scratch();
                if let Some(deactivate) = self.plugin.get().deactivate {
                    // SAFETY: the plugin's own call; the job activated it and nobody else has the role.
                    unsafe { deactivate(self.plugin.0.as_ptr()) };
                }
            }
            Some(Outcome::Activated(Err(_))) => self.host_state.release_scratch(),
            Some(Outcome::Deactivated(Ok(()))) => self.activation = None,
            _ => {}
        }
        true
    }
}

impl<S: Main> Plugin<S> {
    /// Saves the plugin's state on a thread of your own.
    ///
    /// It returns a job (`clap.background-state-context/1`) that owns `writer` and the plugin's
    /// state slot until it is run or dropped. See [`SaveJob`](crate::SaveJob) for an example.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin has no background-state-context extension and
    /// [`ErrorKind::Malformed`] when it lacks the function; [`ErrorKind::Busy`] when
    /// another background save or load holds the slot.
    pub fn save_in_background<W: std::io::Write + Send + 'static>(
        &mut self,
        writer: W,
        context: crate::ext::state_context::StateContext,
    ) -> Result<crate::ext::background_state_context::SaveJob<W>, Error> {
        const SAVE: &str = "save the state in the background";
        let view = crate::ext::View::<
            clap_sys::ext::draft::background_state_context::clap_plugin_background_state_context,
        >::lookup(
            self.inner.plugin,
            &[clap_sys::ext::draft::background_state_context::CLAP_EXT_BACKGROUND_STATE_CONTEXT],
        )
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                SAVE,
                "the plugin has no background-state-context extension",
            )
        })?;
        let call = view.ext().save_from_background_thread.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                SAVE,
                "the plugin has no save_from_background_thread",
            )
        })?;
        let (slot, job) = self.state_job(SAVE)?;
        Ok(crate::ext::background_state_context::SaveJob {
            writer,
            context,
            call,
            plugin: self.inner.plugin,
            job,
            slot,
        })
    }

    /// Loads the plugin's state on a thread of your own.
    ///
    /// It works as [`save_in_background`](Self::save_in_background) does. See
    /// [`SaveJob`](crate::SaveJob) for an example.
    ///
    /// # Errors
    ///
    /// As [`save_in_background`](Self::save_in_background), for `load_from_background_thread`.
    pub fn load_in_background<R: std::io::Read + Send + 'static>(
        &mut self,
        reader: R,
        context: crate::ext::state_context::StateContext,
    ) -> Result<crate::ext::background_state_context::LoadJob<R>, Error> {
        const LOAD: &str = "load the state in the background";
        let view = crate::ext::View::<
            clap_sys::ext::draft::background_state_context::clap_plugin_background_state_context,
        >::lookup(
            self.inner.plugin,
            &[clap_sys::ext::draft::background_state_context::CLAP_EXT_BACKGROUND_STATE_CONTEXT],
        )
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                LOAD,
                "the plugin has no background-state-context extension",
            )
        })?;
        let call = view.ext().load_from_background_thread.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                LOAD,
                "the plugin has no load_from_background_thread",
            )
        })?;
        let (slot, job) = self.state_job(LOAD)?;
        self.inner.host_state.mark_used();
        Ok(crate::ext::background_state_context::LoadJob {
            reader,
            context,
            call,
            plugin: self.inner.plugin,
            job,
            slot,
        })
    }

    fn state_job(
        &self,
        call: &'static str,
    ) -> Result<
        (
            crate::ext::background_state_context::StateSlot,
            Arc<crate::ext::background_progress::Job>,
        ),
        Error,
    > {
        let slot = crate::ext::background_state_context::StateSlot::take(&self.inner.host_state)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Busy,
                    call,
                    "a background save or load already holds the plugin's state",
                )
            })?;
        let job = crate::ext::background_progress::Job::new();
        *self.inner.host_state.jobs.state.lock() = Some(Arc::clone(&job));
        Ok((slot, job))
    }

    /// Returns what the last background save or load reported (`background_progress.progress`).
    #[must_use]
    pub fn state_progress(&self) -> crate::ext::background_progress::Progress {
        self.inner
            .host_state
            .jobs
            .state
            .lock()
            .as_ref()
            .map(|job| job.progress())
            .unwrap_or_default()
    }

    /// Cancels the background save or load.
    ///
    /// The plugin's `background_progress.is_canceled` then answers true.
    pub fn cancel_state(&self) {
        if let Some(job) = &*self.inner.host_state.jobs.state.lock() {
            job.cancel();
        }
    }
}

impl<S: Transition> Plugin<S> {
    /// Returns what the transition's job last reported (`background_progress.progress`).
    #[must_use]
    pub fn progress(&self) -> crate::ext::background_progress::Progress {
        self.inner
            .transition
            .as_ref()
            .map(|job| job.progress())
            .unwrap_or_default()
    }

    /// Cancels the transition's job.
    ///
    /// The plugin's `background_progress.is_canceled` answers true from now on.
    pub fn cancel(&self) {
        if let Some(job) = &self.inner.transition {
            job.cancel();
        }
    }
}

impl Plugin<Inactive> {
    /// Activates the plugin on a thread of your own.
    ///
    /// This is `clap.background-activation/1`: the plugin goes into the [`Activating`] state, and
    /// the [`ActivateJob`](crate::ActivateJob) is the call, for the app to run where it likes. The
    /// arguments are those of [`activate`](Self::activate); the ports are read and the scratch
    /// reserved here, on the main thread.
    ///
    /// # Errors
    ///
    /// As [`activate`](Self::activate), and [`ErrorKind::Unsupported`] when the plugin has no
    /// background-activation extension, [`ErrorKind::Malformed`] when it lacks
    /// `activate_from_background_thread`.
    ///
    /// # Examples
    ///
    /// See the [background activation examples](crate::ActivateJob).
    pub fn activate_in_background<F: Float>(
        self,
        sample_rate: SampleRate,
        min_frames: Samples,
        max_frames: MaxBlock,
        events: EventCapacity,
    ) -> Result<
        (
            Plugin<Activating>,
            crate::ext::background_activation::ActivateJob,
        ),
        Failed<Inactive>,
    > {
        let (min, max) = match frame_counts(min_frames, max_frames) {
            Ok(counts) => counts,
            Err(reason) => {
                return Err(Failed::new(
                    self,
                    Error::new(
                        ErrorKind::InvalidInput,
                        "activate in the background",
                        reason,
                    ),
                    "the plugin was not activated",
                ));
            }
        };
        let mut inner = self.into_inner();
        match inner.begin_activation(F::WIDTH, sample_rate, min, max, events) {
            Ok(job) => Ok((Plugin::wrap(inner), job)),
            Err(error) => Err(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not activated",
            )),
        }
    }
}

impl Inner {
    fn begin_activation(
        &mut self,
        width: FloatWidth,
        sample_rate: SampleRate,
        min: usize,
        max: usize,
        capacity: EventCapacity,
    ) -> Result<crate::ext::background_activation::ActivateJob, Error> {
        use clap_sys::ext::draft::background_activation::{
            CLAP_EXT_BACKGROUND_ACTIVATION, clap_plugin_background_activation,
        };
        let view = crate::ext::View::<clap_plugin_background_activation>::lookup(
            self.plugin,
            &[CLAP_EXT_BACKGROUND_ACTIVATION],
        )
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                "activate",
                "the plugin has no background-activation extension",
            )
        })?;
        let call = view.ext().activate_from_background_thread.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "activate",
                "the plugin has no activate_from_background_thread",
            )
        })?;
        self.host_state.mark_used();
        let ready = self.prepare(width, min, max, capacity)?;
        let job = crate::ext::background_progress::Job::new();
        self.transition = Some(Arc::clone(&job));
        *self.host_state.jobs.activation.lock() = Some(Arc::clone(&job));
        Ok(crate::ext::background_activation::ActivateJob {
            plugin: self.plugin,
            host_state: Arc::clone(&self.host_state),
            job,
            call,
            rate: sample_rate.get(),
            min: ready.min,
            max: ready.max,
            ready,
            _not_sync: PhantomData,
        })
    }
}

impl Plugin<Activating> {
    /// The plugin's latency (`clap.latency`), if it has it and the activation has run and
    /// succeeded: `[main-thread & (being-activated | active)]` holds only then. `None` while the
    /// job runs or before it ran, and after a refused activation (never an error: the plugin is not
    /// asked).
    pub fn latency(&mut self) -> Option<PluginLatency<'_, Activating>> {
        use crate::ext::background_activation::Outcome;
        let job = self.inner.transition.as_ref()?;
        // `try_lock`: a running call holds the lock for its whole length.
        let done = matches!(
            job.call.try_lock()?.outcome,
            Some(Outcome::Activated(Ok(_)))
        );
        if !done {
            return None;
        }
        PluginLatency::new(self.inner.plugin)
    }

    /// Returns what the job came to: the activated plugin and its [`Processor`].
    ///
    /// The token must be this plugin's own job. Another job's token gives the plugin back
    /// unchanged, still activating, with its own job untouched ([`Unfinished::WrongJob`]).
    ///
    /// # Errors
    ///
    /// [`Unfinished::Failed`] gives the plugin back inactive: the error the job came to
    /// ([`ErrorKind::Refused`] when the plugin refused, [`ErrorKind::Busy`] when it ran on a thread
    /// holding the plugin's audio-thread role, [`ErrorKind::Gone`] when it never ran); a refusal
    /// also ends the scratch reservation the plugin made.
    ///
    /// # Examples
    ///
    /// See the [background activation examples](crate::ActivateJob).
    pub fn finish(
        self,
        done: crate::ext::background_activation::Activated,
    ) -> Result<(Plugin<Active>, Processor), Unfinished<Inactive, Activating>> {
        use crate::ext::background_activation::Outcome;
        let mut inner = self.into_inner();
        let own = match &inner.transition {
            Some(job) if Arc::ptr_eq(job, &done.job) => Arc::clone(job),
            _ => {
                return Err(Unfinished::WrongJob(Failed::new(
                    Plugin::wrap(inner),
                    Error::new(
                        ErrorKind::InvalidInput,
                        "activate",
                        "the job is not this plugin's activation",
                    ),
                    "the activation did not finish",
                )));
            }
        };
        inner.transition = None;
        *inner.host_state.jobs.activation.lock() = None;
        let outcome = own.call.lock().outcome.take();
        let failed = |inner: Box<Inner>, error| {
            Unfinished::Failed(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not activated",
            ))
        };
        match outcome {
            Some(Outcome::Activated(Ok(ready))) => {
                let processor = inner.install(ready);
                Ok((Plugin::wrap(inner), processor))
            }
            Some(Outcome::Activated(Err(error))) => {
                inner.host_state.release_scratch();
                Err(failed(inner, error))
            }
            _ => Err(failed(
                inner,
                Error::new(ErrorKind::Gone, "activate", "the job did not run"),
            )),
        }
    }
}

/// Why [`Plugin::<Activating>::finish`](Plugin::finish) or
/// [`Plugin::<Deactivating>::finish`](Plugin::finish) gave the plugin back: the plugin in the state
/// it returned to, or unchanged in its transition.
///
/// `Back` is the state before the transition and `Still` the transition itself. `Display` says the
/// job did not finish and the cause is the [source](std::error::Error::source).
#[non_exhaustive]
pub enum Unfinished<Back: State, Still: State> {
    /// The job came to an error; the plugin is back in the state before the transition.
    Failed(Failed<Back>),
    /// The token is another job's ([`ErrorKind::InvalidInput`]); the plugin is unchanged, still in
    /// its transition.
    WrongJob(Failed<Still>),
}

impl<Back: State, Still: State> fmt::Debug for Unfinished<Back, Still> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(failed) => f.debug_tuple("Failed").field(failed).finish(),
            Self::WrongJob(wrong) => f.debug_tuple("WrongJob").field(wrong).finish(),
        }
    }
}

impl<Back: State, Still: State> Unfinished<Back, Still> {
    /// Returns why the transition did not finish.
    #[must_use]
    pub fn error(&self) -> &Error {
        match self {
            Self::Failed(failed) => failed.error(),
            Self::WrongJob(wrong) => wrong.error(),
        }
    }

    /// Returns the plugin, and drops the cause.
    ///
    /// `Ok` is the plugin in the state it went back to. `Err` is the plugin unchanged in its
    /// transition, because the token was another job's.
    ///
    /// # Errors
    ///
    /// `Err` is not a failure: it holds the plugin still in its transition.
    ///
    /// # Examples
    ///
    /// See the [background activation examples](crate::ActivateJob).
    pub fn into_inner(self) -> Result<Plugin<Back>, Plugin<Still>> {
        self.into_parts().0
    }

    /// Returns the plugin, as [`into_inner`](Self::into_inner) does, and the cause.
    ///
    /// See [`finish`](Plugin::finish) for the errors this comes from.
    ///
    /// # Examples
    ///
    /// See the [background activation examples](crate::ActivateJob).
    pub fn into_parts(self) -> (Result<Plugin<Back>, Plugin<Still>>, Error) {
        match self {
            Self::Failed(failed) => {
                let (plugin, error) = failed.into_parts();
                (Ok(plugin), error)
            }
            Self::WrongJob(wrong) => {
                let (plugin, error) = wrong.into_parts();
                (Err(plugin), error)
            }
        }
    }
}

impl<Back: State, Still: State> fmt::Display for Unfinished<Back, Still> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the job did not finish")
    }
}

impl<Back: State, Still: State> std::error::Error for Unfinished<Back, Still> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error())
    }
}

impl Plugin<Active> {
    /// Deactivates the plugin on a thread of your own.
    ///
    /// This is `clap.background-activation/1`: the plugin goes into
    /// the [`Deactivating`] state, and the [`DeactivateJob`](crate::DeactivateJob)
    /// is the call, for the app to run where it likes.
    ///
    /// # Errors
    ///
    /// Gives the plugin back: [`ErrorKind::Busy`] when this thread forgot an
    /// [`AudioThread`](crate::AudioThread) of the plugin, [`ErrorKind::Unsupported`] when the
    /// plugin has no background-activation extension, [`ErrorKind::Malformed`] when it lacks
    /// `deactivate_from_background_thread`.
    ///
    /// # Examples
    ///
    /// See the [background activation examples](crate::ActivateJob).
    pub fn deactivate_in_background(
        self,
    ) -> Result<
        (
            Plugin<Deactivating>,
            crate::ext::background_activation::DeactivateJob,
        ),
        Failed<Active>,
    > {
        use clap_sys::ext::draft::background_activation::{
            CLAP_EXT_BACKGROUND_ACTIVATION, clap_plugin_background_activation,
        };
        let mut inner = self.into_inner();
        let refusal = if inner.host_state.threads.holds_via_enter() {
            Some((
                ErrorKind::Busy,
                "this thread holds the plugin's audio-thread role",
            ))
        } else {
            None
        };
        let view = crate::ext::View::<clap_plugin_background_activation>::lookup(
            inner.plugin,
            &[CLAP_EXT_BACKGROUND_ACTIVATION],
        );
        let missing = if view.is_some() {
            (
                ErrorKind::Malformed,
                "the plugin has no deactivate_from_background_thread",
            )
        } else {
            (
                ErrorKind::Unsupported,
                "the plugin has no background-activation extension",
            )
        };
        let call = view.and_then(|view| view.ext().deactivate_from_background_thread);
        let activation = inner.activation.clone();
        let (call, activation) = match (refusal, call, activation) {
            (None, Some(call), Some(activation)) => (call, activation),
            (refusal, _, _) => {
                let (kind, reason) = refusal.unwrap_or(missing);
                return Err(Failed::new(
                    Plugin::wrap(inner),
                    Error::new(kind, "deactivate in the background", reason),
                    "the plugin was not deactivated",
                ));
            }
        };
        let job = crate::ext::background_progress::Job::new();
        inner.transition = Some(Arc::clone(&job));
        *inner.host_state.jobs.activation.lock() = Some(Arc::clone(&job));
        let deactivation = crate::ext::background_activation::DeactivateJob {
            plugin: inner.plugin,
            host_state: Arc::clone(&inner.host_state),
            activation,
            job,
            call,
            _not_sync: PhantomData,
        };
        Ok((Plugin::wrap(inner), deactivation))
    }
}

impl Plugin<Deactivating> {
    /// Returns what the job came to: the inactive plugin.
    ///
    /// The token must be this plugin's own job. Another job's token gives the plugin back
    /// unchanged, still deactivating, with its own job untouched ([`Unfinished::WrongJob`]). A job
    /// that never ran is canceled and closed, and the plugin comes back active.
    ///
    /// # Errors
    ///
    /// [`Unfinished::Failed`] gives the plugin back active: [`ErrorKind::Busy`] when the job ran on
    /// a thread holding the plugin's audio-thread role, [`ErrorKind::Gone`] when it never ran.
    ///
    /// # Examples
    ///
    /// See the [background activation examples](crate::ActivateJob).
    pub fn finish(
        self,
        done: crate::ext::background_activation::Deactivated,
    ) -> Result<Plugin<Inactive>, Unfinished<Active, Deactivating>> {
        use crate::ext::background_activation::Outcome;
        let mut inner = self.into_inner();
        let own = match &inner.transition {
            Some(job) if Arc::ptr_eq(job, &done.job) => Arc::clone(job),
            _ => {
                return Err(Unfinished::WrongJob(Failed::new(
                    Plugin::wrap(inner),
                    Error::new(
                        ErrorKind::InvalidInput,
                        "deactivate",
                        "the job is not this plugin's deactivation",
                    ),
                    "the deactivation did not finish",
                )));
            }
        };
        inner.transition = None;
        *inner.host_state.jobs.activation.lock() = None;
        // A job that never ran is closed here, so it never will.
        own.close(true);
        let outcome = own.call.lock().outcome.take();
        let failed = |inner: Box<Inner>, error| {
            Unfinished::Failed(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not deactivated",
            ))
        };
        match outcome {
            Some(Outcome::Deactivated(Ok(()))) => {
                inner.activation = None;
                Ok(Plugin::wrap(inner))
            }
            Some(Outcome::Deactivated(Err(error))) => Err(failed(inner, error)),
            _ => Err(failed(
                inner,
                Error::new(ErrorKind::Gone, "deactivate", "the job did not run"),
            )),
        }
    }
}

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::current_thread_id;
use tutti_units::Normalized;

use crate::busy::Busy;
use crate::ext::background_activation::Outcome;

/// What a background job last reported (`progress(x, msg)`): the app reads it with
/// [`Plugin::progress`](crate::Plugin::progress) or
/// [`Plugin::state_progress`](crate::Plugin::state_progress). A report replaces the one before; a
/// message the plugin gives past the host's
/// [`with_max_command_bytes`](crate::Host::with_max_command_bytes) is dropped with it.
///
/// # Examples
///
/// ```
/// use tutti_clap::Progress;
///
/// assert_eq!(Progress::default().fraction, None);
/// ```
///
/// # Using it
///
/// A plugin's `*_from_background_thread` calls can take long. While one runs, the plugin reports
/// how far it is (`progress`) and checks whether the host wants it to stop (`is_canceled`). From
/// the main thread, while a job is in flight, the app:
///
/// - reads how far a transition is with [`Plugin::progress`](crate::Plugin::progress), and how far
///   a background save or load is with [`Plugin::state_progress`](crate::Plugin::state_progress);
///   each answers a `Progress`, the plugin's last report, and a default one before it reported;
/// - asks the plugin to stop with [`Plugin::cancel`](crate::Plugin::cancel) or
///   [`Plugin::cancel_state`](crate::Plugin::cancel_state): the plugin's `is_canceled` answers true
///   from then on. A cancelation is a request: the plugin ends its call when it chooses, and the
///   job's result says whether it did (a canceled activation may still succeed).
///
/// The jobs are [`ActivateJob`](crate::ActivateJob), [`DeactivateJob`](crate::DeactivateJob),
/// [`SaveJob`](crate::SaveJob) and [`LoadJob`](crate::LoadJob).
///
/// ```no_run
/// use tutti_clap::{Active, Plugin};
///
/// // Show the progress of a background save, and cancel it once it reports over a half.
/// fn follow(plugin: &Plugin<Active>) {
///     let progress = plugin.state_progress();
///     if let Some(fraction) = progress.fraction {
///         println!("{:?}: {fraction:?}", progress.message);
///         if fraction.get() > 0.5 {
///             plugin.cancel_state();
///         }
///     }
/// }
/// # let _ = follow;
/// ```
///
/// # The host's side
///
/// The extension (`clap.background-progress/1`, a draft) is the host's, and the binding answers it
/// itself, as it does `log`: there is no flag to offer it and nothing for the app to implement. A
/// plugin calls `is_canceled` and `progress` from the thread that runs one of its background calls.
/// The binding finds the job by the calling thread, else the instance's running activation job,
/// else its running state job. With no job, `is_canceled` answers false and `progress` is dropped.
/// A call made on the audio thread or a realtime thread is refused (it is not a background call)
/// and counted in [`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls).
///
/// # Specification
///
/// `background-progress.h` (draft, `clap.background-progress/1`).
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Progress {
    /// How far the job is, 0 to 1; `None` until the plugin reports, and when it reported a value
    /// outside `0..=1` or NaN (dropped, never clamped). The plugin may report it going backward.
    pub fraction: Option<Normalized>,
    /// What the plugin is doing; `None` when it gave none or it is not UTF-8.
    pub message: Option<String>,
}

/// What a job's call holds: the lease the plugin's drop waits on.
pub(crate) struct CallState {
    /// The instance is going: the job returns without calling the plugin.
    pub(crate) closed: bool,
    /// What the job's call came to, for `finish` to read.
    pub(crate) outcome: Option<Outcome>,
}

/// One background job of an instance: its cancelation, its progress, and its lease.
pub(crate) struct Job {
    canceled: AtomicBool,
    /// The OS thread running the job's call; 0 when none.
    pub(crate) thread: AtomicUsize,
    running: AtomicBool,
    progress: Mutex<Progress>,
    /// Held by `run` for the length of the plugin's call: the plugin's drop waits on it.
    pub(crate) call: Mutex<CallState>,
}

impl Job {
    pub(crate) fn new() -> Arc<Job> {
        Arc::new(Job {
            canceled: AtomicBool::new(false),
            thread: AtomicUsize::new(0),
            running: AtomicBool::new(false),
            progress: Mutex::new(Progress::default()),
            call: Mutex::new(CallState {
                closed: false,
                outcome: None,
            }),
        })
    }

    pub(crate) fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
    }

    pub(crate) fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::Acquire)
    }

    pub(crate) fn progress(&self) -> Progress {
        self.progress.lock().clone()
    }

    pub(crate) fn report(&self, fraction: f64, message: Option<String>) {
        *self.progress.lock() = Progress {
            fraction: Normalized::new(fraction),
            message,
        };
    }

    /// Marks the call as running on this thread.
    pub(crate) fn begin(&self) {
        self.thread
            .store(current_thread_id().get(), Ordering::SeqCst);
        self.running.store(true, Ordering::SeqCst);
    }

    pub(crate) fn end(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.thread.store(0, Ordering::SeqCst);
    }

    /// Cancels the job and ends the lease: waits for a call in progress when `wait`, else gives up
    /// (`false`) while one is. Afterwards `run` returns without calling the plugin.
    pub(crate) fn close(&self, wait: bool) -> bool {
        self.cancel();
        let guard = if wait {
            Some(self.call.lock())
        } else {
            self.call.try_lock()
        };
        match guard {
            Some(mut state) => {
                state.closed = true;
                true
            }
            None => false,
        }
    }
}

/// An instance's jobs, which the host's `background_progress` looks up.
pub(crate) struct Jobs {
    pub(crate) activation: Mutex<Option<Arc<Job>>>,
    /// The last background save or load, kept after it ends for its progress.
    pub(crate) state: Mutex<Option<Arc<Job>>>,
    /// Whether a background save or load holds the state slot: from the job's making until the app
    /// drops it, so a shorter time than `state` names it.
    pub(crate) state_busy: Busy,
}

impl Default for Jobs {
    fn default() -> Self {
        Self {
            activation: Mutex::new(None),
            state: Mutex::new(None),
            state_busy: Busy::new(),
        }
    }
}

impl Jobs {
    /// The job a call from this thread belongs to: the one whose call runs here, else the running
    /// activation job, else the running state job.
    pub(crate) fn current(&self) -> Option<Arc<Job>> {
        let candidates = [self.activation.lock().clone(), self.state.lock().clone()];
        let me = current_thread_id().get();
        candidates
            .iter()
            .flatten()
            .find(|job| job.thread.load(Ordering::SeqCst) == me)
            .or_else(|| {
                candidates
                    .iter()
                    .flatten()
                    .find(|job| job.running.load(Ordering::SeqCst))
            })
            .cloned()
    }
}

//! `background-progress.h` (draft, `clap.background-progress/1`): a background job's progress and
//! cancelation.
//!
//! The extension is the host's, and the binding answers it itself (as it does `log`): it is the host's answer
//! about the binding's own job. A plugin calls `is_canceled` and `progress` from the thread that runs one of
//! its `*_from_background_thread` calls; the binding finds the job by the calling thread, else the
//! instance's running activation job, else its running state job. With no job, `is_canceled` answers false
//! and `progress` is dropped. The app reads progress with
//! [`Plugin::progress`](crate::plugin::Plugin::progress) and
//! [`Plugin::state_progress`](crate::plugin::Plugin::state_progress), and cancels with
//! [`Plugin::cancel`](crate::plugin::Plugin::cancel) and
//! [`Plugin::cancel_state`](crate::plugin::Plugin::cancel_state).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tutti_rt_lock::Mutex;
use tutti_units::Normalized;

use crate::ext::background_activation::Outcome;
use crate::thread_id;

/// What a background job last reported (`progress(x, msg)`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::background_progress::Progress;
///
/// assert_eq!(Progress::default().fraction, None);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Progress {
    /// How far the job is, 0 to 1; `None` until the plugin reports, and when it reported a value outside
    /// `0..=1` or NaN (dropped, never clamped). The plugin may report it going backward.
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
        self.thread.store(thread_id::current(), Ordering::SeqCst);
        self.running.store(true, Ordering::SeqCst);
    }

    pub(crate) fn end(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.thread.store(0, Ordering::SeqCst);
    }

    /// Cancels the job and ends the lease: waits for a call in progress when `wait`, else gives up (`false`)
    /// while one is. Afterwards `run` returns without calling the plugin.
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
    pub(crate) state: Mutex<Option<Arc<Job>>>,
}

impl Default for Jobs {
    fn default() -> Self {
        Self {
            activation: Mutex::new(None),
            state: Mutex::new(None),
        }
    }
}

impl Jobs {
    /// The job a call from this thread belongs to: the one whose call runs here, else the running activation
    /// job, else the running state job.
    pub(crate) fn current(&self) -> Option<Arc<Job>> {
        let candidates = [self.activation.lock().clone(), self.state.lock().clone()];
        let me = thread_id::current();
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

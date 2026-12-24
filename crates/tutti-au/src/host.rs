use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tutti_rt_main_thread::MainThreadMarker;
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::{PanicCounter, PayloadBin};

/// A number for one plugin instance, unique in the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(u64);

impl InstanceId {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

pub(crate) type WakeCall = Arc<dyn Fn(InstanceId) + Send + Sync>;

/// The app's call that wakes its main thread, for one plugin.
pub(crate) struct Notify {
    id: InstanceId,
    call: Option<WakeCall>,
    guard: PanicCounter<u64>,
    panics: SharedCounter<u64>,
    /// What the panics carried, which a render thread must not free.
    payloads: PayloadBin,
}

impl Notify {
    pub(crate) fn new(call: Option<WakeCall>, id: InstanceId) -> Self {
        let panics = SharedCounter::new();
        Self {
            id,
            call,
            guard: PanicCounter::new(panics.clone()),
            panics,
            payloads: PayloadBin::new(),
        }
    }

    /// Wakes the main thread, from any thread. A panic of the app's call ends here, as the caller is Apple's code.
    pub(crate) fn wake(&self) {
        if let Some(call) = &self.call
            && let Err(payload) = self.guard.run(|| call(self.id))
        {
            self.payloads.put(payload);
        }
    }

    /// The panics so far.
    pub(crate) fn panics(&self) -> u64 {
        self.panics.get()
    }

    /// Frees what the panics carried. Main thread.
    pub(crate) fn free_payloads(&self) {
        self.payloads.clear();
    }
}

/// The host that plugins are made with: the main thread, and how that thread is woken.
#[derive(Clone)]
pub struct Host {
    /// Makes the host, and so every plugin's first call, the main thread's.
    _main: MainThreadMarker,
    pub(crate) notify: Option<WakeCall>,
}

impl Host {
    /// A host whose plugins belong to the main thread.
    #[must_use]
    pub fn new(main: MainThreadMarker) -> Self {
        Self {
            _main: main,
            notify: None,
        }
    }

    /// Calls `notify` when there is something to read for a plugin on the main thread: an
    /// [`Instantiation`](crate::Instantiation) or a [`ViewRequest`](crate::ViewRequest) that is ready, or something for
    /// [`take_notices`](crate::Plugin::take_notices) or [`take_edits`](crate::Plugin::take_edits).
    ///
    /// It is called on any thread, the one that renders included, so it must not allocate, lock or wait: it only wakes
    /// the main thread. A panic in it is caught, and counted in the [`Counts::panics`](crate::Counts::panics) of the
    /// plugin it was called for.
    #[must_use]
    pub fn with_notify(mut self, notify: impl Fn(InstanceId) + Send + Sync + 'static) -> Self {
        self.notify = Some(Arc::new(notify));
        self
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

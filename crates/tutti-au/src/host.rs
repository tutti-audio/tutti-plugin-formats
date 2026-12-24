use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tutti_rt_main_thread::MainThreadMarker;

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

pub(crate) type Notify = Arc<dyn Fn(InstanceId) + Send + Sync>;

/// The host that plugins are made with: the main thread, and how that thread is woken.
#[derive(Clone)]
pub struct Host {
    /// Makes the host, and so every plugin's first call, the main thread's.
    _main: MainThreadMarker,
    pub(crate) notify: Option<Notify>,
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
    /// the main thread. It must not panic, as Apple's code calls it.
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

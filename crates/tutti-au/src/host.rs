use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tutti_rt_main_thread::MainThreadMarker;
use tutti_rt_metrics::{SharedCounter, shared_counter};
use tutti_rt_panic::{PanicCounter, PayloadBin};

/// A number that tells one plugin from every other in the process.
///
/// [`Host::with_notify`] gets it, so that the app knows which plugin to look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(u64);

impl InstanceId {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns the number.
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
        let (writer, panics) = shared_counter();
        Self {
            id,
            call,
            guard: PanicCounter::new(writer),
            panics,
            payloads: PayloadBin::new(),
        }
    }

    /// Wakes the main thread, from any thread. A panic of the app's call ends here, as the caller
    /// is Apple's code.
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

/// What your app tells every plugin it makes: which thread is the main one, and how to wake it.
///
/// One host can make any number of plugins. It holds a [`MainThreadMarker`], so it exists only on
/// the main thread.
///
/// # Examples
///
/// A host that sets a flag when a plugin has something to say:
///
/// ```
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicBool, Ordering};
/// use tutti_au::Host;
/// use tutti_au::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
///
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let woken = Arc::new(AtomicBool::new(false));
/// let flag = Arc::clone(&woken);
/// let host = Host::new(main).with_notify(move |_id| flag.store(true, Ordering::Release));
/// # let _ = host;
/// # Ok(())
/// # }
/// ```
///
/// An app with a run loop also wakes that loop in the closure, then looks at its plugins.
#[derive(Clone)]
pub struct Host {
    /// Makes the host, and so every plugin's first call, the main thread's.
    _main: MainThreadMarker,
    pub(crate) notify: Option<WakeCall>,
}

impl Host {
    /// Creates a host. Its plugins belong to the main thread.
    ///
    /// See [`Host`] for an example.
    #[must_use]
    pub fn new(main: MainThreadMarker) -> Self {
        Self {
            _main: main,
            notify: None,
        }
    }

    /// Sets what to call when a plugin has something for the main thread to read.
    ///
    /// That is an [`Instantiation`](crate::Instantiation) or a [`ViewRequest`](crate::ViewRequest)
    /// that is ready, or something for [`take_notices`](crate::Plugin::take_notices) or
    /// [`take_edits`](crate::Plugin::take_edits).
    ///
    /// It is called on any thread, the one that renders included, so it must not allocate, lock or
    /// wait: it only wakes the main thread. A panic in it is caught, and counted in the
    /// [`Counts::panics`](crate::Counts::panics) of the plugin it was called for.
    ///
    /// See [`Host`] for an example.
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

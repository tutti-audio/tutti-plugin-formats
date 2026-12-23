use std::sync::Arc;

use tutti_ara_sys as sys;
use tutti_rt_metrics::SharedCounter;
use tutti_rt_scope::ControlDrop;
use tutti_units::Seconds;

use sync::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence, yield_now};

mod sync {
    //! The atomics, loom's under the loom cfg flag so the model sees every access to them.
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{
        AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence,
    };
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{
        AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence,
    };

    pub(super) fn yield_now() {
        #[cfg(loom)]
        loom::thread::yield_now();
        #[cfg(not(loom))]
        std::thread::yield_now();
    }
}

/// The plug-in's `getPlaybackRegionHeadAndTailTime`.
pub(crate) type Call = unsafe extern "C" fn(
    sys::ARADocumentControllerRef,
    sys::ARAPlaybackRegionRef,
    *mut sys::ARATimeDuration,
    *mut sys::ARATimeDuration,
);

/// The bit of a cell's `state` that says its region is live; the generation sits above it.
const LIVE: u64 = 1;

fn live_state(generation: u32) -> u64 {
    (u64::from(generation) << 1) | LIVE
}

fn dead_state(generation: u32) -> u64 {
    u64::from(generation) << 1
}

/// One region's words.
struct Cell {
    /// `generation << 1 | live`.
    state: AtomicU64,
    plugin_ref: AtomicUsize,
}

/// What the render threads of one controller read: see the module docs.
pub(crate) struct HeadTailShared {
    /// False once the controller is closing: the plug-in is never called again.
    live: AtomicBool,
    /// The calls that are inside `get` between their entry and their exit.
    inflight: AtomicU32,
    call: Call,
    /// The plug-in's controller ref, as the pointer-sized value the tables keep.
    controller: usize,
    cells: Box<[Cell]>,
    bad: SharedCounter<u64>,
}

impl HeadTailShared {
    /// The words of a controller with room for `capacity` regions.
    pub(crate) fn new(
        call: Call,
        controller: usize,
        capacity: usize,
        bad: SharedCounter<u64>,
    ) -> Self {
        Self {
            live: AtomicBool::new(true),
            inflight: AtomicU32::new(0),
            call,
            controller,
            cells: (0..capacity)
                .map(|_| Cell {
                    state: AtomicU64::new(0),
                    plugin_ref: AtomicUsize::new(0),
                })
                .collect(),
            bad,
        }
    }

    /// Whether a region of this table slot has a cell.
    pub(crate) fn has_room(&self, slot: u32) -> bool {
        (slot as usize) < self.cells.len()
    }

    /// A region was created: its cell now names `plugin_ref` at `generation`. Control side.
    pub(crate) fn publish(&self, slot: u32, generation: u32, plugin_ref: usize) {
        let Some(cell) = self.cells.get(slot as usize) else {
            return;
        };
        cell.plugin_ref.store(plugin_ref, Ordering::Relaxed);
        cell.state.store(live_state(generation), Ordering::Release);
    }

    /// A region is about to be destroyed: no `get` of it is inside the plug-in when this returns, and none
    /// starts. Control side.
    pub(crate) fn retire(&self, slot: u32, generation: u32) {
        if let Some(cell) = self.cells.get(slot as usize) {
            cell.state.store(dead_state(generation), Ordering::Release);
        }
        self.drain();
    }

    /// The controller is about to be destroyed: no `get` is inside the plug-in when this returns, and none
    /// calls it again. Control side.
    pub(crate) fn close(&self) {
        self.live.store(false, Ordering::Release);
        self.drain();
    }

    /// Fences after the store a destroy made, then yields until no `get` is inside the plug-in.
    fn drain(&self) {
        fence(Ordering::SeqCst);
        while self.inflight.load(Ordering::Acquire) != 0 {
            yield_now();
        }
    }

    /// The region's head and tail time in seconds, or `None` for a region that is gone, a slot another region
    /// has taken, a closed controller or an answer the header does not allow. Any thread, no lock, no
    /// allocation.
    pub(crate) fn get(&self, slot: u32, generation: u32) -> Option<(f64, f64)> {
        let cell = self.cells.get(slot as usize)?;
        self.inflight.fetch_add(1, Ordering::Relaxed);
        fence(Ordering::SeqCst);
        let answer = if self.live.load(Ordering::Acquire)
            && cell.state.load(Ordering::Acquire) == live_state(generation)
        {
            self.ask(cell.plugin_ref.load(Ordering::Relaxed))
        } else {
            None
        };
        self.inflight.fetch_sub(1, Ordering::Release);
        answer
    }

    /// Calls the plug-in for the region it gave `plugin_ref`.
    fn ask(&self, plugin_ref: usize) -> Option<(f64, f64)> {
        let mut head = 0.0;
        let mut tail = 0.0;
        // SAFETY: the plug-in's own function with its own controller ref and a ref it gave for a live region,
        // both valid because `get` holds `inflight`, which `retire` and `close` wait for before the region, the
        // controller or the library goes. The out-pointers are locals. The function is `extern "C"`: a Rust
        // panic in a plug-in written in Rust aborts at its boundary and never unwinds into this call.
        unsafe {
            (self.call)(
                crate::controller_state::from_raw(self.controller),
                crate::controller_state::from_raw(plugin_ref),
                &raw mut head,
                &raw mut tail,
            );
        }
        if head.is_finite() && tail.is_finite() && head >= 0.0 && tail >= 0.0 {
            Some((head, tail))
        } else {
            self.bad.add(1);
            None
        }
    }
}

/// A playback region's head and tail time: how long before the region starts and after it ends the plug-in
/// still renders sound of it (its pre-roll and ring-out).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeadTail {
    head: Seconds,
    tail: Seconds,
}

#[cfg(feature = "serde")]
impl serde::Serialize for HeadTail {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (self.head, self.tail).serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for HeadTail {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (head, tail) = <(Seconds, Seconds)>::deserialize(deserializer)?;
        Self::new(head, tail).ok_or_else(|| {
            serde::de::Error::custom(format_args!(
                "the head {head:?} and tail {tail:?} are finite and not negative"
            ))
        })
    }
}

impl HeadTail {
    /// A head of `head` and a tail of `tail`, or `None` unless both are finite and not negative.
    #[must_use]
    pub fn new(head: Seconds, tail: Seconds) -> Option<Self> {
        let valid = |time: Seconds| time.get().is_finite() && time.get() >= 0.0;
        (valid(head) && valid(tail)).then_some(Self { head, tail })
    }

    /// The time before the region's start.
    #[must_use]
    pub fn head(&self) -> Seconds {
        self.head
    }

    /// The time after the region's end.
    #[must_use]
    pub fn tail(&self) -> Seconds {
        self.tail
    }
}

/// The handle a render thread holds to ask the plug-in for one playback region's [`HeadTail`].
///
/// Made on the control side by [`DocumentController::head_tail_times`](crate::DocumentController::head_tail_times).
/// [`get`](Self::get) takes no lock, allocates nothing and never reaches the registry or the controller's
/// tables, so a render thread (a thread the app marked with a
/// [`RealtimeScope`](tutti_rt_scope::RealtimeScope)) may call it. It is `Send + Sync`.
///
/// **Clone and drop it on the control side** and give the render thread a reference: the last drop frees the
/// shared words, which a render thread must not do (a drop inside a realtime scope panics in a debug build).
///
/// # How `get` avoids a lock
///
/// It reads words kept in an `Arc` the handle holds: one cell per region (`max_regions` of them, allocated
/// once when the controller is made, never moved) and one count of the calls in flight. The control side,
/// before it destroys a region or the controller, marks the cell (or the controller) dead, fences, and
/// waits until no call is in flight, so the plug-in is never called for a region or a controller that is
/// gone; a stale handle of a reused slot compares its generation with the cell's and answers `None`. The
/// plug-in's own call is an `extern "C"` function, so a panic in it aborts at its boundary and is not caught.
/// A destroy of a region and the close of the controller wait for the calls already inside the plug-in (on
/// the control side; unbounded only by the plug-in's own call, which the header makes short and
/// non-blocking).
///
/// The values can change with any edit; the plug-in sends `notifyPlaybackRegionContentChanged` when they do.
/// "The new values can only be reliably queried on the model thread once `endEditing()` has returned. On
/// audio threads, they can only be reliably queried until all render calls that may have occurred
/// concurrently with `endEditing()` have returned" (`ARAInterface.h` line 2866).
pub struct HeadTailTimes {
    shared: Arc<HeadTailShared>,
    slot: u32,
    generation: u32,
    _control: ControlDrop<HeadTailTimes>,
}

impl std::fmt::Debug for HeadTailTimes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadTailTimes")
            .field("slot", &self.slot)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Clone for HeadTailTimes {
    fn clone(&self) -> Self {
        Self::new(Arc::clone(&self.shared), self.slot, self.generation)
    }
}

impl HeadTailTimes {
    pub(crate) fn new(shared: Arc<HeadTailShared>, slot: u32, generation: u32) -> Self {
        Self {
            shared,
            slot,
            generation,
            _control: ControlDrop::new(),
        }
    }

    /// The region's head and tail time, asked of the plug-in.
    ///
    /// `None` for a region that has been destroyed (also when its slot has a new region), after the
    /// controller has closed, and for an answer the header does not allow
    /// (not finite, or negative): the last is counted in
    /// [`bad_head_tail_times`](crate::Counts::bad_head_tail_times). No error is built, so nothing is allocated.
    #[must_use]
    pub fn get(&self) -> Option<HeadTail> {
        self.shared
            .get(self.slot, self.generation)
            .map(|(head, tail)| HeadTail {
                head: Seconds::new(head),
                tail: Seconds::new(tail),
            })
    }
}

#[cfg(all(test, loom))]
mod loom_tests {
    use loom::cell::UnsafeCell;
    use loom::sync::Arc;
    use loom::thread;

    use super::*;

    /// What the "plug-in" owns: its code (loaded until the library is unloaded) and one region's memory.
    /// `get` reads them from the plug-in's call; the control side writes them after the protocol says no call is
    /// inside, and loom reports an access that is not ordered.
    struct Plugin {
        loaded: UnsafeCell<bool>,
        region: UnsafeCell<f64>,
    }

    // SAFETY: the cells are touched by an entered `get`'s call, or by the control side after `retire` or
    // `close` returned: what the model checks (loom's cell reports an unordered access).
    unsafe impl Sync for Plugin {}
    // SAFETY: as for `Sync`.
    unsafe impl Send for Plugin {}

    /// The plug-in's function: answers the region's memory, and asserts that its code is loaded and that the
    /// region it was given is the one published (ref 7 or, after reuse, 8).
    unsafe extern "C" fn model_call(
        controller: sys::ARADocumentControllerRef,
        region: sys::ARAPlaybackRegionRef,
        head: *mut sys::ARATimeDuration,
        tail: *mut sys::ARATimeDuration,
    ) {
        // SAFETY: the model passes the address of a `Plugin` it keeps alive until every thread is joined.
        let plugin = unsafe { &*controller.cast::<Plugin>() };
        plugin.loaded.with(|loaded| {
            // SAFETY: loom's cell: an unordered write is reported.
            assert!(
                unsafe { *loaded },
                "the plug-in was called after its unload"
            );
        });
        let value = plugin.region.with(|value| {
            // SAFETY: as above.
            unsafe { *value }
        });
        assert!(
            matches!(region.addr(), 7 | 8),
            "the plug-in was given a ref nobody published"
        );
        // SAFETY: the out-pointers are the caller's locals.
        unsafe {
            *head = value;
            *tail = value;
        }
    }

    /// The shared words over `plugin`.
    fn shared(plugin: &std::sync::Arc<Plugin>) -> Arc<HeadTailShared> {
        Arc::new(HeadTailShared::new(
            model_call,
            std::sync::Arc::as_ptr(plugin).expose_provenance(),
            2,
            SharedCounter::new(),
        ))
    }

    fn plugin() -> std::sync::Arc<Plugin> {
        std::sync::Arc::new(Plugin {
            loaded: UnsafeCell::new(true),
            region: UnsafeCell::new(0.0),
        })
    }

    /// The render thread asks before the control side publishes the region (generation 1 is the first any slot
    /// has): it answers `None`, or the value the plug-in's memory had when it was published.
    #[test]
    fn loom_head_tail_times_publish() {
        loom::model(|| {
            let plugin = plugin();
            let shared = shared(&plugin);
            let reader = {
                let shared = Arc::clone(&shared);
                thread::spawn(move || shared.get(0, 1))
            };
            // The region's memory is written before it is published, as a plug-in's create call does.
            plugin.region.with_mut(|value| {
                // SAFETY: nothing reads it before the publish.
                unsafe { *value = 1.0 };
            });
            shared.publish(0, 1, 7);
            let got = reader.join().unwrap();
            assert!(
                got.is_none() || got == Some((1.0, 1.0)),
                "a published region answers its own value: {got:?}"
            );
        });
    }

    /// The render thread asks (with the handle of generation 1) while the control side retires the region,
    /// has the plug-in free and rewrite its memory, and reuses the slot for another region (generation 2):
    /// the answer is `None` or the old region's value, and the plug-in's memory is never touched while the
    /// call is inside it.
    #[test]
    fn loom_head_tail_times_retire_and_reuse() {
        loom::model(|| {
            let plugin = plugin();
            let shared = shared(&plugin);
            plugin.region.with_mut(|value| {
                // SAFETY: nothing else exists yet.
                unsafe { *value = 1.0 };
            });
            shared.publish(0, 1, 7);
            let reader = {
                let shared = Arc::clone(&shared);
                thread::spawn(move || shared.get(0, 1))
            };
            shared.retire(0, 1);
            // `destroyPlaybackRegion` frees the region's memory; the slot's next region writes its own.
            plugin.region.with_mut(|value| {
                // SAFETY: `retire` returned: no call is inside the plug-in.
                unsafe { *value = f64::NAN };
            });
            plugin.region.with_mut(|value| {
                // SAFETY: as above.
                unsafe { *value = 2.0 };
            });
            shared.publish(0, 2, 8);
            let got = reader.join().unwrap();
            assert!(
                got.is_none() || got == Some((1.0, 1.0)),
                "a stale handle never answers another region's value: {got:?}"
            );
            assert_eq!(shared.get(0, 2), Some((2.0, 2.0)));
            assert_eq!(shared.get(0, 1), None);
        });
    }

    /// The render thread asks while the controller closes and the library is unloaded.
    #[test]
    fn loom_head_tail_times_close() {
        loom::model(|| {
            let plugin = plugin();
            let shared = shared(&plugin);
            plugin.region.with_mut(|value| {
                // SAFETY: nothing else exists yet.
                unsafe { *value = 1.0 };
            });
            shared.publish(0, 1, 7);
            let reader = {
                let shared = Arc::clone(&shared);
                thread::spawn(move || shared.get(0, 1))
            };
            shared.close();
            // The library is unloaded: its code and memory are gone.
            plugin.loaded.with_mut(|loaded| {
                // SAFETY: `close` returned: no call is inside the plug-in.
                unsafe { *loaded = false };
            });
            let got = reader.join().unwrap();
            assert!(got.is_none() || got == Some((1.0, 1.0)));
            assert_eq!(
                shared.get(0, 1),
                None,
                "a closed controller answers nothing"
            );
        });
    }
}

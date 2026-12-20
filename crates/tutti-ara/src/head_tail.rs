//! The head and tail time of a playback region, which the plug-in may be asked for from a render thread.
//!
//! `getPlaybackRegionHeadAndTailTime` "can be called either from the model thread or from any (realtime or
//! offline) audio rendering thread" (`ARAInterface.h` line 2864). A [`HeadTailTimes`] is the handle a render
//! thread holds for one playback region; [`DocumentController::head_tail_times`] makes it on the control side.
//!
//! # No lock, no allocation, no registry
//!
//! [`HeadTailTimes::get`] takes no lock, allocates nothing and frees nothing, and never reaches the registry
//! or the controller's tables: they are mutexes, and the registry lookup clones an `Arc`. It reads only
//! words the handle's own `Arc` keeps alive (the module's `HeadTailShared`), whose cells are allocated once,
//! when the controller is made, and never move or shrink; their number is
//! [`max_regions`](crate::HostServicesBuilder::with_max_regions). A render thread is, as everywhere in this
//! crate, a thread the app marked with a [`RealtimeScope`](tutti_rt_scope::RealtimeScope):
//!
//! * **Clone and drop a `HeadTailTimes` on the control side.** A clone bumps an `Arc`, and the last drop frees
//!   the shared words; a drop inside a realtime scope panics in a debug build ([`ControlDrop`]). Hand the render
//!   thread a `&HeadTailTimes`.
//! * The plug-in's own call runs under the controller's panic guard; a payload it caught on a render thread is
//!   leaked, not freed there.
//!
//! # The protocol
//!
//! Every region has a **cell** (the slot of its entry in the controller's table): `state` is
//! `generation:32 | live:1` and `plugin_ref` the plug-in's ref of it. There is one `inflight` count and one
//! `live` flag for the controller.
//!
//! * **`get`** adds one to `inflight`, fences (`SeqCst`), and compares the cell's whole `state` word with the
//!   handle's own `(generation, live)` and reads `live`. A mismatch (a destroyed region, a slot reused by
//!   another region, a closed controller) gives the count back and answers `None`. Otherwise it reads
//!   `plugin_ref`, calls the plug-in, and gives the count back with `Release`.
//! * **`publish`** (a region was created) writes `plugin_ref`, then `state` with `Release`.
//! * **`retire`** (a region is about to be destroyed) stores `(generation, dead)`, fences (`SeqCst`) and waits
//!   until `inflight` reads zero (an `Acquire` load), and only then does the control side call
//!   `destroyPlaybackRegion`. **`close`** does the same with `live`, before `destroyDocumentController`.
//!
//! The two fences make the store-then-load pairs a total order: either `get` sees the region dead, or the
//! destroying thread sees `get`'s count and waits for it; the `Release`/`Acquire` on `inflight` orders the plug-in
//! call before the destroy that follows it. The wait is bounded by the calls already inside the plug-in on
//! render threads (a call is short and does not block, by the header), takes no lock, and runs on the control
//! side. One count per controller is coarse (a destroy also waits for a `get` of another region) and simple.
//!
//! # The loom models
//!
//! They run the shipped `HeadTailShared` under `cfg(loom)`, with a "plug-in" that is an `extern "C"` function
//! reading loom cells (its memory), so an access the protocol does not order is a race loom reports. Each starts
//! the render thread **before** the control side publishes, retires or closes (`thread::spawn` is itself an
//! ordering edge, so a thread started after would see the writes whatever the orderings are). They were not
//! compiled or run where this was written (loom runs in CI only); the weakenings below are what each model's
//! cells and assertions are built to catch:
//!
//! * `loom_head_tail_times_publish`: `publish`'s `Release` store of `state`, or `get`'s `Acquire` load of it,
//!   weakened: `get` sees the region live and reads an unwritten `plugin_ref` or the plug-in's memory before
//!   it was written.
//! * `loom_head_tail_times_retire_and_reuse`: either `SeqCst` fence (in `get`, in the drain), `get`'s
//!   `Release` count-back, the drain's `Acquire` load, a drain that does not wait, or a compare of the `live`
//!   bit only (a stale handle answered from the next region of the slot): the plug-in frees and rewrites the
//!   region's memory while `get` reads it, or `get` answers the next region's value for the old handle.
//! * `loom_head_tail_times_close`: the same fences and orderings with `close`: the plug-in's code is unloaded
//!   (a loom cell written) while `get` is inside it, or `get` calls it after the unload (it asserts it is
//!   loaded).
//!
//! They do not cover the chunk-free table (there is none: the cells are a fixed slice), the handle's `Arc`
//! (a count, never freed on a render thread) or the plug-in's own code.
//!
//! [`DocumentController::head_tail_times`]: crate::DocumentController::head_tail_times
//! [`ControlDrop`]: tutti_rt_scope::ControlDrop

use std::sync::Arc;

use tutti_ara_sys as sys;
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::PanicCounter;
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

/// What the render threads of one controller read: see the [module docs](self).
pub(crate) struct HeadTailShared {
    /// False once the controller is closing: the plug-in is never called again.
    live: AtomicBool,
    /// The calls that are inside `get` between their entry and their exit.
    inflight: AtomicU32,
    call: Call,
    /// The plug-in's controller ref, as the pointer-sized value the tables keep.
    controller: usize,
    cells: Box<[Cell]>,
    panics: PanicCounter<u64>,
    bad: SharedCounter<u64>,
}

impl HeadTailShared {
    /// The words of a controller with room for `capacity` regions.
    pub(crate) fn new(
        call: Call,
        controller: usize,
        capacity: usize,
        panics: SharedCounter<u64>,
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
            panics: PanicCounter::new(panics),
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

    /// Calls the plug-in for the region it gave `plugin_ref`, under the panic guard.
    fn ask(&self, plugin_ref: usize) -> Option<(f64, f64)> {
        let mut head = 0.0;
        let mut tail = 0.0;
        let called = self.panics.run(|| {
            // SAFETY: the plug-in's own function with its own controller ref and a ref it gave for a live
            // region, both valid because `get` holds `inflight`, which `retire` and `close` wait for before
            // the region, the controller or the library goes. The out-pointers are locals.
            unsafe {
                (self.call)(
                    crate::record::from_raw(self.controller),
                    crate::record::from_raw(plugin_ref),
                    &raw mut head,
                    &raw mut tail,
                );
            }
        });
        if let Err(payload) = called {
            // A render thread must not free it.
            crate::record::dispose(payload);
            return None;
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

impl HeadTail {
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
/// plug-in's own call runs under the controller's panic guard, and a payload it caught on a render thread is
/// leaked, not freed there. A destroy therefore waits for the calls already inside the plug-in (the header
/// makes the call short and non-blocking), on the control side.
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
    /// controller has closed, when the plug-in panicked, and for an answer the header does not allow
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

    /// The shared words over `plugin`, and the count of panics the plug-in's call made: `get` contains a panic
    /// of the call (a race loom reported in the plug-in's cells, a broken assertion of `model_call`), so each
    /// model checks that count after the threads have joined.
    fn shared(plugin: &std::sync::Arc<Plugin>) -> (Arc<HeadTailShared>, SharedCounter<u64>) {
        let panics = SharedCounter::new();
        let shared = Arc::new(HeadTailShared::new(
            model_call,
            std::sync::Arc::as_ptr(plugin).expose_provenance(),
            2,
            panics.clone(),
            SharedCounter::new(),
        ));
        (shared, panics)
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
            let (shared, panics) = shared(&plugin);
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
            assert_eq!(panics.get(), 0, "the plug-in's call panicked");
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
            let (shared, panics) = shared(&plugin);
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
            assert_eq!(panics.get(), 0, "the plug-in's call panicked");
        });
    }

    /// The render thread asks while the controller closes and the library is unloaded.
    #[test]
    fn loom_head_tail_times_close() {
        loom::model(|| {
            let plugin = plugin();
            let (shared, panics) = shared(&plugin);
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
            assert_eq!(panics.get(), 0, "the plug-in's call panicked");
        });
    }
}

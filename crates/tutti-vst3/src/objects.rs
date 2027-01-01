//! Private: the COM objects a plugin sees during `process` (`IEventList`, `IParameterChanges`,
//! `IParamValueQueue`).
//!
//! A plugin may `addRef` any of them, keep it and call it later or from any thread. So each owns
//! its arrays (nothing borrows the app's memory), checks a gate that is open only while a block
//! runs, and honours a call only on the thread that holds the audio-thread role. Any other call
//! answers the refusal and touches nothing. They are `PinnedWrapper`s: a count never frees them,
//! [`Scratch`]'s drop does, after the plugin object is released and the role is gone.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tutti_rt_metrics::{SharedCounterWriter, shared_counter};
use tutti_units::Losses;
use tutti_vst3_sys::Steinberg::Vst::{
    Event, IEventList, IEventListTrait, IParamValueQueue, IParamValueQueueTrait, IParameterChanges,
    IParameterChangesTrait, ParamID, ParamValue,
};
use tutti_vst3_sys::Steinberg::{int32, kResultFalse, kResultOk, tresult};
use tutti_vst3_sys::{Class, PinnedWrapper};

use crate::events::BlockCapacity;
use crate::events::Event as PubEvent;
use crate::events::codec::{self, Arena, Payload, PlainEvent, Refusal};
use crate::host_state::HostState;
use crate::param_changes::ParamQueue;
use crate::parking::{Fate, retire, standing};
use crate::process::{OutChanges, OutEvents};
use crate::role_token::BlockOpen;

/// The gate and the thread check every process-time object shares.
pub(crate) struct Gate {
    open: BlockOpen,
    frames: AtomicU32,
    want_events: std::sync::atomic::AtomicBool,
    want_changes: std::sync::atomic::AtomicBool,
    is_flush: std::sync::atomic::AtomicBool,
    host_state: Arc<HostState>,
}

impl Gate {
    fn new(host_state: Arc<HostState>) -> Arc<Self> {
        Arc::new(Self {
            open: BlockOpen::new(),
            frames: AtomicU32::new(0),
            want_events: std::sync::atomic::AtomicBool::new(false),
            want_changes: std::sync::atomic::AtomicBool::new(false),
            is_flush: std::sync::atomic::AtomicBool::new(false),
            host_state,
        })
    }

    /// Whether a block is running and the caller is the role holder. A call outside a block is
    /// refused silently; a call from another thread during one is counted.
    fn admit(&self) -> bool {
        if !self.open.get() {
            return false;
        }
        if !self.host_state.threads.is_audio_thread() {
            self.host_state.refuse_thread();
            return false;
        }
        true
    }

    fn frames(&self) -> u32 {
        self.frames.load(Ordering::Relaxed)
    }
}

/// A cell the gate guards: touched on the role holder's thread only.
struct Guarded<T>(UnsafeCell<T>);

// SAFETY: the value is touched only (a) by the role holder's thread outside a block, through `Scratch`
// (which holds the role's lock), and (b) by a method of an object that `Gate::admit` let in, which is the same
// thread inside a block. A plugin's call from another thread, or from outside a block, never reaches it.
unsafe impl<T: Send> Sync for Guarded<T> {}
// SAFETY: as above; the value moves with its owner only.
unsafe impl<T: Send> Send for Guarded<T> {}

impl<T> Guarded<T> {
    fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    /// # Safety
    ///
    /// The caller is on the role holder's thread and no other reference to the value is live (every
    /// method of an object takes the reference for its own body only).
    #[allow(clippy::mut_from_ref)]
    unsafe fn get(&self) -> &mut T {
        // SAFETY: the caller's contract.
        unsafe { &mut *self.0.get() }
    }
}

// ---- input events ----

struct InEvents {
    gate: Arc<Gate>,
    items: Guarded<Vec<PlainEvent>>,
}

impl Class for InEvents {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for InEvents {
    unsafe fn getEventCount(&self) -> int32 {
        if !self.gate.admit() {
            return 0;
        }
        // SAFETY: admitted: the role holder's thread, inside a block.
        unsafe { self.items.get() }.len() as int32
    }

    unsafe fn getEvent(&self, index: int32, e: *mut Event) -> tresult {
        if !self.gate.admit() || e.is_null() {
            return kResultFalse;
        }
        // SAFETY: admitted.
        let items = unsafe { self.items.get() };
        match usize::try_from(index).ok().and_then(|i| items.get(i)) {
            Some(item) => {
                // SAFETY: `e` is non-null and the plugin's buffer for one `Event`.
                unsafe { e.write(item.0) };
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn addEvent(&self, _e: *mut Event) -> tresult {
        kResultFalse
    }
}

// ---- output events ----

#[derive(Clone, Copy)]
struct Stored {
    raw: PlainEvent,
    payload: Payload,
}

struct OutEventsState {
    items: Vec<Stored>,
    arena: Arena,
    capacity: usize,
}

struct OutEventsObject {
    gate: Arc<Gate>,
    state: Guarded<OutEventsState>,
    buses: u32,
    channels: Box<[u32]>,
    refused: SharedCounterWriter<Losses>,
}

impl Class for OutEventsObject {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for OutEventsObject {
    unsafe fn getEventCount(&self) -> int32 {
        0
    }

    unsafe fn getEvent(&self, _index: int32, _e: *mut Event) -> tresult {
        kResultFalse
    }

    unsafe fn addEvent(&self, e: *mut Event) -> tresult {
        if !self.gate.admit() {
            return kResultFalse;
        }
        let refuse = || {
            self.refused.add(Losses::refused(1));
            kResultFalse
        };
        if !self.gate.want_events.load(Ordering::Relaxed) {
            // A flush has no list the app could give, so what is written is lost. In a block the app asked
            // for no events, so none is.
            return if self.gate.is_flush.load(Ordering::Relaxed) {
                refuse()
            } else {
                kResultFalse
            };
        }
        if e.is_null() {
            return refuse();
        }
        // SAFETY: admitted.
        let state = unsafe { self.state.get() };
        // SAFETY: `e` is non-null and the plugin's own `Event`.
        let raw = unsafe { *e };
        let frames = self.gate.frames() as i32;
        if state.items.len() >= state.capacity
            || raw.sampleOffset < 0
            || raw.sampleOffset >= frames.max(1)
            || state
                .items
                .last()
                .is_some_and(|last| raw.sampleOffset < last.raw.0.sampleOffset)
        {
            return refuse();
        }
        // SAFETY: the pointer fields are the plugin's, valid for the lengths they state (the codec checks
        // null and the arena).
        match unsafe { codec::decode_into(&raw, &mut state.arena, self.buses, &self.channels) } {
            Ok((stored, payload)) => {
                state.items.push(Stored {
                    raw: PlainEvent(stored),
                    payload,
                });
                kResultOk
            }
            Err(Refusal::Arena | Refusal::Range | Refusal::Bus | Refusal::Channel) => refuse(),
        }
    }
}

// ---- input parameter changes ----

struct QueueIn {
    gate: Arc<Gate>,
    id: Guarded<ParamID>,
    points: Guarded<Vec<(i32, f64)>>,
}

impl Class for QueueIn {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for QueueIn {
    unsafe fn getParameterId(&self) -> ParamID {
        if !self.gate.admit() {
            return u32::MAX;
        }
        // SAFETY: admitted.
        unsafe { *self.id.get() }
    }

    unsafe fn getPointCount(&self) -> int32 {
        if !self.gate.admit() {
            return 0;
        }
        // SAFETY: admitted.
        unsafe { self.points.get() }.len() as int32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        if !self.gate.admit() || offset.is_null() || value.is_null() {
            return kResultFalse;
        }
        // SAFETY: admitted.
        let points = unsafe { self.points.get() };
        match usize::try_from(index).ok().and_then(|i| points.get(i)) {
            Some(&(o, v)) => {
                // SAFETY: both pointers are non-null and the plugin's.
                unsafe {
                    offset.write(o);
                    value.write(v);
                }
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn addPoint(&self, _offset: int32, _value: ParamValue, _index: *mut int32) -> tresult {
        kResultFalse
    }
}

struct ChangesIn {
    gate: Arc<Gate>,
    queues: Box<[PinnedWrapper<QueueIn>]>,
    count: Guarded<usize>,
}

impl Class for ChangesIn {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ChangesIn {
    unsafe fn getParameterCount(&self) -> int32 {
        if !self.gate.admit() {
            return 0;
        }
        // SAFETY: admitted.
        unsafe { *self.count.get() as int32 }
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        if !self.gate.admit() {
            return std::ptr::null_mut();
        }
        // SAFETY: admitted.
        let count = unsafe { *self.count.get() };
        match usize::try_from(index).ok().filter(|&i| i < count) {
            Some(i) => self.queues[i]
                .as_com_ref::<IParamValueQueue>()
                .map_or(std::ptr::null_mut(), |r| r.as_ptr()),
            None => std::ptr::null_mut(),
        }
    }

    unsafe fn addParameterData(
        &self,
        _id: *const ParamID,
        _index: *mut int32,
    ) -> *mut IParamValueQueue {
        std::ptr::null_mut()
    }
}

// ---- output parameter changes ----

struct QueueOut {
    gate: Arc<Gate>,
    refused: SharedCounterWriter<Losses>,
    id: Guarded<ParamID>,
    points: Guarded<Vec<(i32, f64)>>,
    capacity: usize,
}

impl Class for QueueOut {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for QueueOut {
    unsafe fn getParameterId(&self) -> ParamID {
        if !self.gate.admit() {
            return u32::MAX;
        }
        // SAFETY: admitted.
        unsafe { *self.id.get() }
    }

    unsafe fn getPointCount(&self) -> int32 {
        if !self.gate.admit() {
            return 0;
        }
        // SAFETY: admitted.
        unsafe { self.points.get() }.len() as int32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        if !self.gate.admit() || offset.is_null() || value.is_null() {
            return kResultFalse;
        }
        // SAFETY: admitted.
        let points = unsafe { self.points.get() };
        match usize::try_from(index).ok().and_then(|i| points.get(i)) {
            Some(&(o, v)) => {
                // SAFETY: both pointers are non-null and the plugin's.
                unsafe {
                    offset.write(o);
                    value.write(v);
                }
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        if !self.gate.admit() {
            return kResultFalse;
        }
        let refuse = || {
            self.refused.add(Losses::refused(1));
            kResultFalse
        };
        let frames = self.gate.frames() as i32;
        if !(0.0..=1.0).contains(&value) || offset < 0 || offset >= frames.max(1) {
            return refuse();
        }
        // SAFETY: admitted.
        let points = unsafe { self.points.get() };
        let at = match points.binary_search_by_key(&offset, |p| p.0) {
            Ok(at) => {
                points[at].1 = value;
                at
            }
            Err(at) => {
                if points.len() >= self.capacity {
                    return refuse();
                }
                points.insert(at, (offset, value));
                at
            }
        };
        if !index.is_null() {
            // SAFETY: non-null and the plugin's.
            unsafe { index.write(at as int32) };
        }
        kResultOk
    }
}

struct ChangesOut {
    gate: Arc<Gate>,
    queues: Box<[PinnedWrapper<QueueOut>]>,
    used: Guarded<usize>,
    refused: SharedCounterWriter<Losses>,
}

impl Class for ChangesOut {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ChangesOut {
    unsafe fn getParameterCount(&self) -> int32 {
        if !self.gate.admit() {
            return 0;
        }
        // SAFETY: admitted.
        unsafe { *self.used.get() as int32 }
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        if !self.gate.admit() {
            return std::ptr::null_mut();
        }
        // SAFETY: admitted.
        let used = unsafe { *self.used.get() };
        match usize::try_from(index).ok().filter(|&i| i < used) {
            Some(i) => self.queues[i]
                .as_com_ref::<IParamValueQueue>()
                .map_or(std::ptr::null_mut(), |r| r.as_ptr()),
            None => std::ptr::null_mut(),
        }
    }

    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if !self.gate.admit() || id.is_null() {
            return std::ptr::null_mut();
        }
        if !self.gate.want_changes.load(Ordering::Relaxed) {
            // The app asked for no changes, so none is lost.
            return std::ptr::null_mut();
        }
        // SAFETY: non-null and the plugin's.
        let id = unsafe { *id };
        // SAFETY: admitted.
        let used = unsafe { self.used.get() };
        // SAFETY: admitted; each queue's cell is touched by this thread only.
        let found = (0..*used).find(|&i| unsafe { *self.queues[i].id.get() } == id);
        let at = match found {
            Some(i) => i,
            None => {
                if *used >= self.queues.len() {
                    self.refused.add(Losses::refused(1));
                    return std::ptr::null_mut();
                }
                let i = *used;
                // SAFETY: admitted.
                unsafe {
                    *self.queues[i].id.get() = id;
                    self.queues[i].points.get().clear();
                }
                *used += 1;
                i
            }
        };
        if !index.is_null() {
            // SAFETY: non-null and the plugin's.
            unsafe { index.write(at as int32) };
        }
        self.queues[at]
            .as_com_ref::<IParamValueQueue>()
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }
}

// ---- the set the role owns ----

/// Why a block's input did not fit the objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fit {
    /// More events than the capacity.
    Events,
    /// An event the plugin cannot be given.
    Event(Refusal),
    /// More queues or points than the capacity.
    Changes,
}

/// What a set of process-time objects is built for: a parked set is taken back only for the same
/// shape.
#[derive(PartialEq)]
struct Shape {
    input: BlockCapacity,
    output: BlockCapacity,
    event_in: Box<[u32]>,
    event_out: Box<[u32]>,
}

/// The four lists of a block and the gate over them, built at `activate`.
pub(crate) struct Bundle {
    shape: Shape,
    gate: Arc<Gate>,
    in_events: PinnedWrapper<InEvents>,
    out_events: PinnedWrapper<OutEventsObject>,
    in_changes: PinnedWrapper<ChangesIn>,
    out_changes: PinnedWrapper<ChangesOut>,
    event_capacity: usize,
    /// What the app's events refused or lost counts here; the plugin's output refusals too.
    pub(crate) refused_events: SharedCounterWriter<Losses>,
    pub(crate) refused_changes: SharedCounterWriter<Losses>,
    arena_in: Guarded<Arena>,
    event_buses: u32,
    event_channels: Box<[u32]>,
}

/// The role's process-time objects: a [`Bundle`] it owns while it lives.
///
/// A plugin may keep a pointer to an object past its block, with or without a count. The set is
/// parked, inert (outside a block every method answers a refusal), in the plugin's lot, never freed
/// while the module lives. If every object's count is at the owner's the next activation of the
/// same shape takes the set back; if one is above it the set is kept until the module unloads and
/// never reused.
///
/// What is parked is the objects and the input arena, which an input event's data points into. The
/// arrays the objects held, which are nearly all of a set's memory, are freed as it is parked and
/// built again when it is taken back: a plugin gets copies of what is in them, never a pointer.
pub(crate) struct Scratch {
    bundle: Option<Bundle>,
    host_state: Arc<HostState>,
}

impl std::ops::Deref for Scratch {
    type Target = Bundle;

    #[inline]
    fn deref(&self) -> &Bundle {
        self.bundle.as_ref().expect("a scratch holds its bundle")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(bundle) = self.bundle.take() {
            // Here and on no audio thread: a scratch goes with its activation, which is dropped
            // where the `Processor` is.
            bundle.free_arrays();
            let fate = bundle.fate();
            retire(Some(&self.host_state.lot), bundle, fate);
        }
    }
}

impl Scratch {
    pub(crate) fn new(
        host_state: Arc<HostState>,
        input: BlockCapacity,
        output: BlockCapacity,
        event_in: &[u32],
        event_out: &[u32],
    ) -> Self {
        let shape = Shape {
            input,
            output,
            event_in: event_in.into(),
            event_out: event_out.into(),
        };
        let bundle = match host_state.lot.take_if::<Bundle>(|b| b.shape == shape) {
            Some(parked) => {
                parked.build_arrays();
                parked
            }
            None => Bundle::build(&host_state, shape),
        };
        Self {
            bundle: Some(bundle),
            host_state,
        }
    }
}

impl Bundle {
    /// The worst fate of the set's objects: one held part keeps the whole set.
    fn fate(&self) -> Fate {
        let queues_in = self.in_changes.queues.iter().map(standing);
        let queues_out = self.out_changes.queues.iter().map(standing);
        [
            standing(&self.in_events),
            standing(&self.out_events),
            standing(&self.in_changes),
            standing(&self.out_changes),
        ]
        .into_iter()
        .chain(queues_in)
        .chain(queues_out)
        .fold(Fate::Reusable, Fate::and)
    }

    /// Frees the arrays of the objects, which stay. The gate is closed for good, until the set is
    /// taken back: every method is refused before it reaches an array.
    fn free_arrays(&self) {
        debug_assert!(!self.gate.open.get());
        // SAFETY: the gate is closed and the role is gone, so no other reference to the cells of
        // this set is live.
        unsafe {
            *self.in_events.items.get() = Vec::new();
            let out = self.out_events.state.get();
            out.items = Vec::new();
            out.arena = Arena::new(0);
            for queue in &self.in_changes.queues {
                *queue.points.get() = Vec::new();
            }
            for queue in &self.out_changes.queues {
                *queue.points.get() = Vec::new();
            }
        }
    }

    /// Builds again what [`free_arrays`](Self::free_arrays) freed, for the shape the set was built
    /// for.
    fn build_arrays(&self) {
        let Shape { input, output, .. } = &self.shape;
        // SAFETY: the set is taken from its lot and no block has begun: the gate is closed.
        unsafe {
            *self.in_events.items.get() = Vec::with_capacity(input.events.count);
            let out = self.out_events.state.get();
            out.items = Vec::with_capacity(output.events.count);
            out.arena = Arena::new(output.events.raw_bytes);
            for queue in &self.in_changes.queues {
                *queue.points.get() = Vec::with_capacity(input.changes.points);
            }
            for queue in &self.out_changes.queues {
                *queue.points.get() = Vec::with_capacity(output.changes.points);
            }
        }
    }

    fn build(host_state: &Arc<HostState>, shape: Shape) -> Self {
        let Shape {
            input,
            output,
            event_in,
            event_out,
        } = &shape;
        let (input, output) = (*input, *output);
        let gate = Gate::new(Arc::clone(host_state));
        let refused_events = shared_counter().0;
        let refused_changes = shared_counter().0;
        let queues_in = (0..input.changes.queues)
            .map(|_| {
                PinnedWrapper::new(QueueIn {
                    gate: Arc::clone(&gate),
                    id: Guarded::new(u32::MAX),
                    points: Guarded::new(Vec::with_capacity(input.changes.points)),
                })
            })
            .collect();
        let queues_out = (0..output.changes.queues)
            .map(|_| {
                PinnedWrapper::new(QueueOut {
                    gate: Arc::clone(&gate),
                    refused: refused_changes.clone(),
                    id: Guarded::new(u32::MAX),
                    points: Guarded::new(Vec::with_capacity(output.changes.points)),
                    capacity: output.changes.points,
                })
            })
            .collect();
        Self {
            in_events: PinnedWrapper::new(InEvents {
                gate: Arc::clone(&gate),
                items: Guarded::new(Vec::with_capacity(input.events.count)),
            }),
            out_events: PinnedWrapper::new(OutEventsObject {
                gate: Arc::clone(&gate),
                state: Guarded::new(OutEventsState {
                    items: Vec::with_capacity(output.events.count),
                    arena: Arena::new(output.events.raw_bytes),
                    capacity: output.events.count,
                }),
                buses: u32::try_from(event_out.len()).unwrap_or(u32::MAX),
                channels: event_out.clone(),
                refused: refused_events.clone(),
            }),
            in_changes: PinnedWrapper::new(ChangesIn {
                gate: Arc::clone(&gate),
                queues: queues_in,
                count: Guarded::new(0),
            }),
            out_changes: PinnedWrapper::new(ChangesOut {
                gate: Arc::clone(&gate),
                queues: queues_out,
                used: Guarded::new(0),
                refused: refused_changes.clone(),
            }),
            event_capacity: input.events.count,
            refused_events,
            refused_changes,
            arena_in: Guarded::new(Arena::new(input.events.raw_bytes)),
            event_buses: u32::try_from(event_in.len()).unwrap_or(u32::MAX),
            event_channels: event_in.clone(),
            gate,
            shape,
        }
    }

    #[inline]
    pub(crate) fn in_events_ptr(&self) -> *mut IEventList {
        self.in_events
            .as_com_ref::<IEventList>()
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }

    #[inline]
    pub(crate) fn out_events_ptr(&self) -> *mut IEventList {
        self.out_events
            .as_com_ref::<IEventList>()
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }

    #[inline]
    pub(crate) fn in_changes_ptr(&self) -> *mut IParameterChanges {
        self.in_changes
            .as_com_ref::<IParameterChanges>()
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }

    #[inline]
    pub(crate) fn out_changes_ptr(&self) -> *mut IParameterChanges {
        self.out_changes
            .as_com_ref::<IParameterChanges>()
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }

    /// Copies the app's events and queues into the objects. The gate is closed, so no plugin call
    /// can see the arrays change. On failure the objects are left empty.
    ///
    /// Called on the role holder's thread, with the role's lock held, before `begin`.
    pub(crate) fn fill(
        &self,
        events: Option<&tutti_events::Events<'_, PubEvent<'_>>>,
        queues: &[ParamQueue<'_>],
        frames: u32,
        want_events: bool,
        want_changes: bool,
        is_flush: bool,
    ) -> Result<(), Fit> {
        debug_assert!(!self.gate.open.get());
        // SAFETY: the gate is closed and the caller holds the role, so no other reference to
        // these cells is live.
        let items = unsafe { self.in_events.items.get() };
        items.clear();
        // SAFETY: as above.
        let arena = unsafe { self.arena_in.get() };
        arena.clear();
        if let Some(events) = events {
            if events.len() > self.event_capacity {
                return Err(Fit::Events);
            }
            for timed in events.iter() {
                let offset =
                    i32::try_from(timed.offset.get()).map_err(|_| Fit::Event(Refusal::Range))?;
                let raw = codec::encode(
                    timed.value,
                    offset,
                    arena,
                    self.event_buses,
                    &self.event_channels,
                )
                .map_err(|r| {
                    items.clear();
                    Fit::Event(r)
                })?;
                items.push(PlainEvent(raw));
            }
        }
        // SAFETY: as above.
        let count = unsafe { self.in_changes.count.get() };
        *count = 0;
        if queues.len() > self.in_changes.queues.len() {
            return Err(Fit::Changes);
        }
        for (queue, slot) in queues.iter().zip(self.in_changes.queues.iter()) {
            // SAFETY: as above.
            let points = unsafe { slot.points.get() };
            points.clear();
            if queue.points.len() > points.capacity() {
                return Err(Fit::Changes);
            }
            points.extend(
                queue
                    .points
                    .iter()
                    .map(|p| (p.offset.get() as i32, p.value.get())),
            );
            // SAFETY: as above.
            unsafe { *slot.id.get() = queue.id.get() };
            *count += 1;
        }
        // SAFETY: as above.
        unsafe {
            let out = self.out_events.state.get();
            out.items.clear();
            out.arena.clear();
            *self.out_changes.used.get() = 0;
        }
        self.gate.frames.store(frames, Ordering::Relaxed);
        self.gate.want_events.store(want_events, Ordering::Relaxed);
        self.gate
            .want_changes
            .store(want_changes, Ordering::Relaxed);
        self.gate.is_flush.store(is_flush, Ordering::Relaxed);
        Ok(())
    }

    /// Opens the gate.
    #[inline]
    pub(crate) fn begin(&self) {
        self.gate.open.set(true);
    }

    /// Closes the gate.
    #[inline]
    pub(crate) fn end(&self) {
        self.gate.open.set(false);
    }

    /// Copies the events the plugin wrote into the app's list, without allocating: each that does not
    /// fit is counted in the list's `losses`. Gate closed; the caller holds the role.
    pub(crate) fn copy_events(&self, events: &mut OutEvents) {
        // SAFETY: the gate is closed and the caller holds the role.
        let state = unsafe { self.out_events.state.get() };
        events.items.clear();
        if events.arena.copy_from(&state.arena) {
            let take = state.items.len().min(events.capacity());
            events
                .items
                .extend(state.items[..take].iter().map(|s| (s.raw, s.payload)));
            events.losses += Losses::refused((state.items.len() - take) as u64);
        } else {
            events.losses += Losses::refused(state.items.len() as u64);
        }
    }

    /// Copies the parameter changes the plugin wrote, as [`copy_events`](Self::copy_events) does the
    /// events: each point that does not fit is counted.
    pub(crate) fn copy_changes(&self, changes: &mut OutChanges) {
        // SAFETY: the gate is closed and the caller holds the role.
        let used = unsafe { *self.out_changes.used.get() };
        changes.clear();
        for q in &self.out_changes.queues[..used] {
            // SAFETY: as above.
            let (id, points) = unsafe { (*q.id.get(), q.points.get()) };
            changes.push(id, points);
        }
    }
}

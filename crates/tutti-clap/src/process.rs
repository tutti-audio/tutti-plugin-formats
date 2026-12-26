use std::collections::TryReserveError;
use std::ffi::c_void;
use std::fmt;
use std::ptr;

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::events::{
    clap_event_header, clap_event_transport, clap_input_events, clap_output_events,
};
use clap_sys::plugin::clap_plugin;
use clap_sys::process::{
    CLAP_PROCESS_CONTINUE, CLAP_PROCESS_CONTINUE_IF_NOT_QUIET, CLAP_PROCESS_ERROR,
    CLAP_PROCESS_SLEEP, CLAP_PROCESS_TAIL, clap_process, clap_process_status,
};
use std::sync::MutexGuard;
use tutti_buffers::{ChannelCount, Float, FloatWidth};
use tutti_events::{Events, Timed};
use tutti_rt_metrics::{Counter, CounterWriter};
use tutti_units::Samples;
use tutti_units::{Frame, Losses};

use crate::audio_buffer::{AudioBufferMut, AudioInput, ConstantMask};
use crate::codec::{self, CookieKey, Decoded, Fault, InScratch};
use crate::error::{Error, ErrorKind, static_error};
use crate::events::{Event, EventBody, EventCapacity, EventFlags, PortIndex, Transport};
use crate::ext::audio_ports::Direction;
use crate::host_state::HostState;
use crate::plugin::PluginPtr;
use crate::plugin::activation::Activation;
use crate::plugin::activation::ActivationState;
use crate::plugin::layout::PortDecl;
use crate::plugin::layout::PortLayout;
use crate::port_activation::ActiveFlags;

/// What `process` returned (`CLAP_PROCESS_*`); `CLAP_PROCESS_ERROR` is an `Err`.
///
/// A host uses it to decide whether to keep calling `process`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ProcessStatus {
    /// The plugin has more to do: call `process` again.
    Continue,
    /// The plugin has more to do unless its output is quiet: keep calling until it is.
    ContinueIfNotQuiet,
    /// The plugin is producing its tail: keep calling until the tail is over (see
    /// [`PluginTail`](crate::PluginTail)).
    Tail,
    /// The plugin has nothing to do until it gets input: the host may stop calling until there is
    /// input, an event or a [`Requests::PROCESS`](crate::Requests::PROCESS) notice.
    Sleep,
}

impl fmt::Display for ProcessStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Continue => "continue",
            Self::ContinueIfNotQuiet => "continue if not quiet",
            Self::Tail => "tail",
            Self::Sleep => "sleep",
        })
    }
}

/// The audio, events and timing of one block.
///
/// Build it with [`new`](Self::new) and the methods below, then give it to
/// [`Processing::process`](crate::Processing::process).
///
/// `F` is the sample type: `f32` fills CLAP's `data32`, `f64` fills `data64` (in an
/// [`activate::<f64>`](crate::Plugin::activate) activation).
///
/// # Examples
///
/// A block of 64 frames with one stereo output, a sample counter and a list for the plugin's
/// events:
///
/// ```
/// use tutti_clap::AudioBufferMut;
/// use tutti_clap::EventCapacity;
/// use tutti_clap::{OutEvents, Process};
/// use tutti_clap::tutti_buffers::{ChannelCount, PlanesMut};
/// use tutti_clap::tutti_units::{Frame, Samples};
///
/// let mut data = [0.0f32; 2 * 64];
/// let mut out = [AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?)];
/// let mut events = OutEvents::with_capacity(EventCapacity::new(16, 0));
/// let block = Process::<f32>::new(Samples::new(64))
///     .steady_time(Frame::new(0))
///     .audio_outputs(&mut out)
///     .out_events(&mut events);
/// // `Processing::process(block)` is what runs it; the `Debug` form names the frame count.
/// assert!(format!("{block:?}").contains("64"));
///
/// # Ok::<(), tutti_clap::tutti_buffers::BufferError>(())
/// ```
///
/// # Which ports get a buffer
///
/// A block carries one buffer per *active* port: input slot `i` is the `i`-th active input port,
/// output slot `j` the `j`-th active output port. An inactive port (see
/// [`PluginAudioPortsActivation`](crate::PluginAudioPortsActivation)) gets the binding's own zeros.
///
/// A plugin that declares audio ports refuses a block without them
/// (`InvalidInput`): a block built with
/// [`new`](Self::new) alone is for a plugin with none.
///
/// `'a` is the borrow of shared data, `'b` the borrow of the mutable slices, and `'c` the lifetime
/// of the buffers inside them.
///
/// # What a block must be
///
/// - `frames` is within the `[min, max]` of the activation. Every buffer has exactly `frames`
///   frames per channel.
/// - Audio is planar: a port's channels are one plane each, back to back
///   ([`PlanesMut::new`](tutti_buffers::PlanesMut::new) over one slice and a `ChannelCount`).
/// - `f32` blocks are always legal; `f64` blocks need an
///   [`activate::<f64>`](crate::Plugin::activate), which needs `SUPPORTS_64BITS` on every active
///   port.
/// - There are at most as many input events as the activation's [`EventCapacity`].
/// - Steady time is monotonic: a set time may not go backward except after
///   [`reset`](crate::AudioThread::reset) and at a new activation.
///
/// [`Processing::process`](crate::Processing::process) lists under `# Errors` what is refused
/// before the plugin is called, and returns a [`ProcessStatus`].
///
/// A parameter change 16 frames into the block:
///
/// ```
/// use tutti_clap::{Event, EventBody, ParamValue};
/// use tutti_clap::Process;
/// use tutti_clap::tutti_events::{Events, Timed};
/// use tutti_clap::tutti_units::Samples;
/// use tutti_clap::tutti_param::ParamId;
///
/// let frames = Samples::new(64);
/// // One parameter change, 16 frames into the block.
/// let items = [Timed::new(
///     Samples::new(16),
///     Event::from(ParamValue::new(ParamId::new(1), 0.5)),
/// )];
/// let events = Events::new(&items, frames).expect("sorted and inside the block");
/// let block = Process::<f32>::new(frames).in_events(events);
/// assert_eq!(format!("{block:?}").contains("frames"), true);
/// ```
///
/// # Sample types
///
/// A block of `f32` takes `f32` buffers:
///
/// ```compile_fail,E0308
/// use tutti_clap::AudioBufferMut;
/// use tutti_clap::Process;
/// use tutti_units::Samples;
/// fn mixed(out: &mut [AudioBufferMut<'_, f64>]) {
///     let _ = Process::<f32>::new(Samples::new(64)).audio_outputs(out);
/// }
/// ```
pub struct Process<'a, 'b, 'c, F: Float> {
    pub(crate) frames: Samples,
    pub(crate) steady_time: Option<Frame>,
    pub(crate) transport: Option<&'a Transport>,
    pub(crate) inputs: &'a [AudioInput<'c, F>],
    pub(crate) outputs: Option<&'b mut [AudioBufferMut<'c, F>]>,
    pub(crate) in_events: Option<Events<'a, Event<'a>>>,
    pub(crate) out_events: Option<&'b mut OutEvents>,
}

impl<F: Float> fmt::Debug for Process<'_, '_, '_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Process")
            .field("frames", &self.frames)
            .field("steady_time", &self.steady_time)
            .finish_non_exhaustive()
    }
}

impl<'a, 'b, 'c, F: Float> Process<'a, 'b, 'c, F> {
    /// Creates a block of `frames` frames (`frames_count`) with no audio, no events and no
    /// transport.
    ///
    /// A plugin that declares audio ports refuses such a block (`InvalidInput`): add the ports with
    /// [`audio_inputs`](Self::audio_inputs) and [`audio_outputs`](Self::audio_outputs). See the
    /// [type's example](Self#examples).
    #[must_use]
    pub fn new(frames: Samples) -> Self {
        Self {
            frames,
            steady_time: None,
            transport: None,
            inputs: &[],
            outputs: None,
            in_events: None,
            out_events: None,
        }
    }

    /// Sets the steady sample counter at the block's start (unset: -1).
    ///
    /// A set time must be at least the last set time plus that block's frames, except after
    /// [`reset`](crate::AudioThread::reset) and at a new activation. An unset time is always
    /// accepted and leaves the last one as it was.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn steady_time(mut self, time: Frame) -> Self {
        self.steady_time = Some(time);
        self
    }

    /// Sets the transport: the tempo and play position (unset: null, a free-running host).
    ///
    /// See [`Transport`] for an example.
    #[must_use]
    pub fn transport(mut self, transport: &'a Transport) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Sets the input buffers, one per active input port, in port order.
    ///
    /// See [`Processing::process`](crate::Processing::process) and the
    /// [quick start](crate#quick-start) for an example.
    #[must_use]
    pub fn audio_inputs(mut self, inputs: &'a [AudioInput<'c, F>]) -> Self {
        self.inputs = inputs;
        self
    }

    /// Sets the output buffers, one per active output port, in port order.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn audio_outputs(mut self, outputs: &'b mut [AudioBufferMut<'c, F>]) -> Self {
        self.outputs = Some(outputs);
        self
    }

    /// Sets the input events: sorted, each inside the block, in a view made for this block's
    /// length.
    ///
    /// Build it with `Events::new(&items, frames)` over a slice of `Timed<Event>`. A view made for
    /// another length is refused (`InvalidInput`).
    ///
    /// On the audio thread the slice is a list allocated once and reused (`clear`, then push below
    /// its capacity), never a `Vec` made per block: see [Building a block's events without
    /// allocating](crate::Event#building-a-blocks-events-without-allocating), which has an example.
    #[must_use]
    pub fn in_events(mut self, events: Events<'a, Event<'a>>) -> Self {
        self.in_events = Some(events);
        self
    }

    /// Sets where the plugin's events go.
    ///
    /// Without a list, the plugin is told that the host did not take them, and they are not counted as
    /// lost: the app did not ask for them.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn out_events(mut self, events: &'b mut OutEvents) -> Self {
        self.out_events = Some(events);
        self
    }
}

enum Body {
    Plain(EventBody<'static>),
    Sysex {
        port_index: PortIndex,
        start: usize,
        len: usize,
    },
    Raw {
        space_id: u16,
        type_id: u16,
        start: usize,
        len: usize,
    },
}

struct Stored {
    time: u32,
    flags: EventFlags,
    body: Body,
}

/// The events a plugin sends during one block.
///
/// It is made once, with room for a fixed number of events, so that `process` never allocates.
///
/// `process` empties the list when it starts, so the events are the last block's: read them with
/// [`iter`](Self::iter) before the next call. [`clear`](Self::clear) empties it early.
///
/// # Examples
///
/// ```
/// use tutti_clap::EventCapacity;
/// use tutti_clap::OutEvents;
///
/// // Built once, before the stream: room for 32 events and 1 KiB of SysEx payload.
/// let mut out = OutEvents::with_capacity(EventCapacity::new(32, 1024));
/// assert_eq!(out.len(), 0);
/// assert!(out.is_empty());
/// // After each `process`, read what the plugin sent (its offsets are inside that block) ...
/// for event in &out {
///     let _ = (event.offset, event.value);
/// }
/// // ... the next `process` empties it by itself; `clear` does it early.
/// out.clear();
/// ```
///
/// # Refused events
///
/// The plugin's `try_push` copies each event in. It answers `false`, which in CLAP means "the host
/// did not take it", and the binding counts the event in
/// [`ProcessorCounts::events_lost`](crate::ProcessorCounts::events_lost), when:
///
/// - the list, or the space for payloads, is full;
/// - the event is before the last one, or its time is at or past the block's frames (a flush without
///   frames takes time 0);
/// - a field is outside the ranges events.h states (velocity, pan, volume, tuning, vibrato,
///   expression, brightness, pressure, key, channel, port index, note id).
///
/// A plugin's note end ([`EventBody::NoteEnd`]) is the exception to the time rules: CLAP ignores
/// its time (events.h). So it is taken whatever it says, and stored at the time of the event before
/// it (0 when it is the first), which keeps the list in order. Only a full list refuses it.
pub struct OutEvents {
    items: Vec<Stored>,
    arena: Vec<u8>,
    max_events: usize,
    max_bytes: usize,
    frames: u32,
}

/// An iterator over the events of an [`OutEvents`], from [`OutEvents::iter`].
///
/// It is `ExactSizeIterator + FusedIterator` and clones.
///
/// ```
/// use tutti_clap::EventCapacity;
/// use tutti_clap::OutEvents;
///
/// let out = OutEvents::with_capacity(EventCapacity::new(4, 64));
/// let mut events = out.iter();
/// assert_eq!(events.len(), 0);
/// assert_eq!((&out).into_iter().count(), 0);
/// assert!(events.next().is_none());
/// ```
#[derive(Clone)]
pub struct OutEventsIter<'a> {
    arena: &'a [u8],
    items: std::slice::Iter<'a, Stored>,
}

impl fmt::Debug for OutEventsIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutEventsIter")
            .field("remaining", &self.items.len())
            .finish_non_exhaustive()
    }
}

impl<'a> OutEventsIter<'a> {
    fn event(&self, stored: &Stored) -> Timed<Event<'a>> {
        let arena = self.arena;
        let bytes = |start: usize, len: usize| arena.get(start..start + len).unwrap_or(&[]);
        let body = match &stored.body {
            Body::Plain(body) => *body,
            Body::Sysex {
                port_index,
                start,
                len,
            } => EventBody::MidiSysex(codec::sysex(*port_index, bytes(*start, *len))),
            Body::Raw {
                space_id,
                type_id,
                start,
                len,
            } => EventBody::Raw(codec::raw(*space_id, *type_id, bytes(*start, *len))),
        };
        Timed::new(
            Samples::new(stored.time as usize),
            Event {
                flags: stored.flags,
                body,
            },
        )
    }
}

impl<'a> Iterator for OutEventsIter<'a> {
    type Item = Timed<Event<'a>>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let stored = self.items.next()?;
        Some(self.event(stored))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl ExactSizeIterator for OutEventsIter<'_> {}

impl std::iter::FusedIterator for OutEventsIter<'_> {}

impl<'a> IntoIterator for &'a OutEvents {
    type Item = Timed<Event<'a>>;
    type IntoIter = OutEventsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for OutEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutEvents")
            .field("len", &self.items.len())
            .field("max_events", &self.max_events)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

impl OutEvents {
    /// Creates a list for up to `capacity.count` events whose SysEx and raw payloads total up to
    /// `capacity.raw_bytes` bytes.
    ///
    /// It allocates here, never in `process`.
    ///
    /// # Panics
    ///
    /// Panics if the capacity overflows `isize::MAX` bytes or the allocator fails, as
    /// [`Vec::with_capacity`] does.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_capacity(capacity: EventCapacity) -> Self {
        let (events, bytes) = (capacity.count, capacity.raw_bytes);
        Self {
            items: Vec::with_capacity(events),
            arena: Vec::with_capacity(bytes),
            max_events: events,
            max_bytes: bytes,
            frames: 0,
        }
    }

    /// Returns how many events the list has.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` if the list has no event.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Returns the events, each with its offset in the block.
    ///
    /// Their payloads borrow the list.
    #[must_use]
    #[inline]
    pub fn iter(&self) -> OutEventsIter<'_> {
        OutEventsIter {
            arena: &self.arena,
            items: self.items.iter(),
        }
    }

    /// Empties the list, keeping its capacity.
    ///
    /// See the [type's example](Self#examples).
    #[inline]
    pub fn clear(&mut self) {
        self.items.clear();
        self.arena.clear();
    }

    /// Sets the block the next events belong to.
    fn begin(&mut self, frames: u32) {
        self.clear();
        self.frames = frames;
    }

    /// Takes one event; `false` when it is refused.
    fn push(&mut self, time: u32, flags: EventFlags, decoded: Decoded<'_>) -> bool {
        if self.items.len() >= self.max_events {
            return false;
        }
        // A note end's time is ignored (events.h: `NoteEnd(.., time:ignored)`): it is stored at the time of the
        // event before it, or 0 if none, so the list stays ordered and inside the block.
        let ends_note = matches!(decoded, Decoded::Plain(EventBody::NoteEnd(_)));
        let time = if ends_note {
            self.items.last().map_or(0, |last| last.time)
        } else {
            time
        };
        if !ends_note && time >= self.frames {
            return false;
        }
        if self.items.last().is_some_and(|last| time < last.time) {
            return false;
        }
        let mut store = |bytes: &[u8]| -> Option<usize> {
            let start = self.arena.len();
            if start + bytes.len() > self.max_bytes {
                return None;
            }
            self.arena.extend_from_slice(bytes);
            Some(start)
        };
        let body = match decoded {
            Decoded::Plain(body) => Body::Plain(body),
            Decoded::Sysex { port_index, bytes } => match store(bytes) {
                Some(start) => Body::Sysex {
                    port_index,
                    start,
                    len: bytes.len(),
                },
                None => return false,
            },
            Decoded::Raw {
                space_id,
                type_id,
                payload,
            } => match store(payload) {
                Some(start) => Body::Raw {
                    space_id,
                    type_id,
                    start,
                    len: payload.len(),
                },
                None => return false,
            },
        };
        self.items.push(Stored { time, flags, body });
        true
    }
}

/// The scratch an activation reserves: the `float**` tables, the C buffers and the input events.
pub(crate) struct Scratch {
    pointers: Vec<*mut c_void>,
    inputs: Vec<clap_audio_buffer>,
    outputs: Vec<clap_audio_buffer>,
    paired: Vec<bool>,
    events: InScratch,
    /// The frames one silent channel holds: the activation's largest block.
    frames: usize,
    /// The zeroed channel every channel of an inactive input points at; empty when no input can be
    /// inactive.
    silent_in: Vec<u64>,
    /// One channel per channel of each output in `spare`, in port order: what an inactive output is
    /// given.
    silent_out: Vec<u64>,
    /// Which outputs can be inactive during this activation.
    spare: Vec<bool>,
}

// SAFETY: the pointers are rebuilt in every `process` and read only during that call, under the
// audio-thread role; none is kept between calls or shared.
unsafe impl Send for Scratch {}

const EMPTY_BUFFER: clap_audio_buffer = clap_audio_buffer {
    data32: ptr::null_mut(),
    data64: ptr::null_mut(),
    channel_count: 0,
    latency: 0,
    constant_mask: 0,
};

/// A vector of `n` copies of `value`, or the allocation error.
fn filled<T: Clone>(n: usize, value: T) -> Result<Vec<T>, TryReserveError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)?;
    v.resize(n, value);
    Ok(v)
}

impl Scratch {
    /// Reserves everything one block needs; an allocation that fails (a plugin that declares more
    /// channels than memory holds) is the error, never an abort. A port can be inactive when it is
    /// off now, or, with `switchable`, whenever the audio thread says so: each such port gets
    /// silent buffers of `frames` 64-bit words a channel, which hold either sample width.
    pub(crate) fn new(
        layout: &PortLayout,
        capacity: EventCapacity,
        frames: usize,
        ports: &ActiveFlags,
        switchable: bool,
    ) -> Result<Self, TryReserveError> {
        let channels: usize = layout
            .inputs
            .iter()
            .chain(&layout.outputs)
            .map(|p| p.channels as usize)
            .fold(0usize, usize::saturating_add);
        let may_be_off = |direction, i: usize| switchable || !ports.is_active(direction, i);
        let silent_in = (0..layout.inputs.len()).any(|i| may_be_off(Direction::Input, i));
        let mut spare = filled(layout.outputs.len(), false)?;
        let mut silent_channels = 0usize;
        for (j, (spare, port)) in spare.iter_mut().zip(&layout.outputs).enumerate() {
            *spare = may_be_off(Direction::Output, j);
            if *spare {
                silent_channels = silent_channels.saturating_add(port.channels as usize);
            }
        }
        Ok(Self {
            pointers: filled(channels, ptr::null_mut())?,
            inputs: filled(layout.inputs.len(), EMPTY_BUFFER)?,
            outputs: filled(layout.outputs.len(), EMPTY_BUFFER)?,
            paired: filled(layout.outputs.len(), false)?,
            events: InScratch::new(capacity)?,
            frames,
            silent_in: filled(if silent_in { frames } else { 0 }, 0)?,
            silent_out: filled(silent_channels.saturating_mul(frames), 0)?,
            spare,
        })
    }
}

struct InList {
    host_state: *const HostState,
    pointers: *const *const clap_event_header,
    len: u32,
}

impl InList {
    /// The list over `events`; it points into both arguments.
    fn new(host_state: &HostState, events: &InScratch) -> Self {
        InList {
            host_state: ptr::from_ref(host_state),
            pointers: events.pointers().as_ptr(),
            // At most `capacity.count`, which `activate` took as a `usize` that `fill` bounded by the slots.
            len: events.pointers().len() as u32,
        }
    }

    /// The C list, which points at `self`.
    fn as_clap(&self) -> clap_input_events {
        clap_input_events {
            ctx: ptr::from_ref(self).cast_mut().cast(),
            size: Some(in_size),
            get: Some(in_get),
        }
    }
}

unsafe extern "C" fn in_size(list: *const clap_input_events) -> u32 {
    // SAFETY: `ctx` is the `InList` that the caller of the plugin keeps alive for the call.
    let ctx = unsafe { &*(*list).ctx.cast::<InList>() };
    // SAFETY: the host state outlives the call.
    unsafe { &*ctx.host_state }.guarded(0, || ctx.len)
}

unsafe extern "C" fn in_get(
    list: *const clap_input_events,
    index: u32,
) -> *const clap_event_header {
    // SAFETY: as in `in_size`.
    let ctx = unsafe { &*(*list).ctx.cast::<InList>() };
    // SAFETY: as in `in_size`.
    unsafe { &*ctx.host_state }.guarded(ptr::null(), || {
        if index < ctx.len {
            // SAFETY: `pointers` holds `len` entries, and `index < len`.
            unsafe { *ctx.pointers.add(index as usize) }
        } else {
            ptr::null()
        }
    })
}

struct OutList {
    host_state: *const HostState,
    /// The app's list, or null where it asked for no events.
    events: *mut OutEvents,
    refused: *mut CounterWriter<Losses>,
    key: CookieKey,
}

impl OutList {
    /// The C list, which points at `self`.
    fn as_clap(&self) -> clap_output_events {
        clap_output_events {
            ctx: ptr::from_ref(self).cast_mut().cast(),
            try_push: Some(out_try_push),
        }
    }
}

unsafe extern "C" fn out_try_push(
    list: *const clap_output_events,
    event: *const clap_event_header,
) -> bool {
    // SAFETY: `ctx` is the `OutList` that the caller of the plugin keeps alive for the call.
    let ctx = unsafe { &*(*list).ctx.cast::<OutList>() };
    // SAFETY: the host state outlives the call.
    unsafe { &*ctx.host_state }.guarded(false, || {
        if ctx.events.is_null() {
            // The app asked for no events, so none is lost.
            return false;
        }
        // SAFETY: the plugin passes a live event for the call; the list and the counter are the ones
        // borrowed exclusively for that call, and `try_push` is `[audio-thread]`, so no other thread
        // touches them.
        let accepted = unsafe {
            !event.is_null()
                && codec::decode(event, ctx.key)
                    .is_some_and(|(time, flags, decoded)| (*ctx.events).push(time, flags, decoded))
        };
        if !accepted {
            // SAFETY: as above.
            unsafe { (*ctx.refused).add(Losses::refused(1)) };
        }
        accepted
    })
}

/// An error of `process`, which allocates nothing.
macro_rules! process_error {
    ($kind:expr, $what:literal) => {
        static_error!($kind, "process a block", $what)
    };
}

/// The refusal of an input event the scratch could not build, for the call `$call`.
macro_rules! fault_error {
    ($call:literal, $fault:expr) => {
        match $fault {
            Fault::TooManyEvents => static_error!(
                ErrorKind::InvalidInput,
                $call,
                "more input events than the capacity reserved"
            ),
            Fault::OutOfRange => static_error!(
                ErrorKind::InvalidInput,
                $call,
                "an input event is outside CLAP's range"
            ),
            Fault::RawCore => static_error!(
                ErrorKind::InvalidInput,
                $call,
                "a raw event may not be of the core space"
            ),
            #[cfg(feature = "unstable-drafts")]
            Fault::RawDraft => static_error!(
                ErrorKind::InvalidInput,
                $call,
                "a draft event is built from its own type, never as a raw event"
            ),
        }
    };
}

/// The activation reserves what every port that can be inactive needs, so this is not reached.
fn no_silence() -> Error {
    process_error!(
        ErrorKind::InvalidInput,
        "a port's buffer does not fit what the activation reserved"
    )
}

fn not_pair() -> Error {
    process_error!(
        ErrorKind::InvalidInput,
        "an in-place input is not a declared pair of an output"
    )
}

/// Whether a port's buffer lacks the block's frames. A port of no channels has no samples, so its
/// view has no frame count to check: every safe zero-channel view reads 0 frames.
fn short(channels: ChannelCount, held: Samples, frames: Samples) -> bool {
    channels != ChannelCount::EMPTY && held != frames
}

/// The output an in-place input shares: the one it names, which names it back.
fn pair_of(layout: &PortLayout, input: &PortDecl) -> Option<usize> {
    if input.pair == clap_sys::id::CLAP_INVALID_ID {
        return None;
    }
    layout
        .outputs
        .iter()
        .position(|o| o.id == input.pair && o.pair == input.id)
}

/// The sample width an inactive port's zeros are given as, in a block of `block`: 64-bit only to a
/// port that takes it. A port that does not is inactive, so it is not "used" with the others that
/// `REQUIRES_COMMON_SAMPLE_SIZE` (audio-ports.h:36-39) binds to one size.
fn silent_width(block: FloatWidth, port: &PortDecl) -> FloatWidth {
    if port.supports_64 {
        block
    } else {
        FloatWidth::F32
    }
}

/// Builds one C buffer over the channel pointers at `offset` of `table`, which points at the whole
/// table.
fn write_buffer(
    width: FloatWidth,
    buffer: &mut clap_audio_buffer,
    table: *mut *mut c_void,
    offset: usize,
    channels: u32,
    latency: Samples,
    mask: u64,
) -> Result<(), Error> {
    let latency = u32::try_from(latency.get()).map_err(|_| {
        process_error!(
            ErrorKind::InvalidInput,
            "a buffer's latency does not fit u32"
        )
    })?;
    // SAFETY: `offset + channels` is within the table, which `Scratch::new` sized from the same layout.
    let at = unsafe { table.add(offset) };
    let (data32, data64) = match width {
        FloatWidth::F32 => (at.cast(), ptr::null_mut()),
        FloatWidth::F64 => (ptr::null_mut(), at.cast()),
    };
    *buffer = clap_audio_buffer {
        data32,
        data64,
        channel_count: channels,
        latency,
        constant_mask: mask,
    };
    Ok(())
}

/// One `process` call, as `Processing::process` documents it.
pub(crate) fn run_process<F: Float>(
    activation: &Activation,
    guard: &mut MutexGuard<'_, ActivationState>,
    mut process: Process<'_, '_, '_, F>,
) -> Result<ProcessStatus, Error> {
    let state: &mut ActivationState = guard;
    let steady = check_block(activation, state, &process)?;
    let layout = &activation.layout;
    let frames = process.frames;
    let inputs = process.inputs;
    let events = process.in_events.unwrap_or_default();
    let key = activation
        .host_state
        .epochs
        .cookie_key(activation.host_state.id);
    state
        .scratch
        .events
        .fill(&events, activation.capacity, key)
        .map_err(|fault| fault_error!("process a block", fault))?;

    state
        .scratch
        .fill_outputs(layout, &state.ports, outputs(&mut process), frames)?;
    state
        .scratch
        .fill_inputs(layout, &state.ports, inputs, frames)?;
    state
        .scratch
        .write_buffers(layout, &state.ports, outputs(&mut process), inputs)?;

    // SAFETY: the callers hold the role with the plugin processing. The three steps above wrote the scratch
    // for this block; it points into the block's buffers and the scratch, none of which is touched or dropped
    // before the call returns.
    let status = unsafe { call_plugin(activation, state, &mut process, steady, key)? };
    report_constant_masks(&state.scratch, &state.ports, outputs(&mut process));
    read_status(status)
}

/// The block checks that need no buffer: the frames, the number of buffers, the sample width, the
/// steady time and the input events' length. Answers the steady time to give the plugin, as CLAP's
/// `i64` and as given.
fn check_block<F: Float>(
    activation: &Activation,
    state: &ActivationState,
    process: &Process<'_, '_, '_, F>,
) -> Result<Option<(i64, u64)>, Error> {
    let frames = process.frames;
    let n = frames.get();
    if n < activation.min_frames as usize || n > activation.max_frames as usize {
        return Err(process_error!(
            ErrorKind::InvalidInput,
            "frames is outside the activated range"
        ));
    }
    let ports = &state.ports;
    if process.inputs.len() != ports.count_active(Direction::Input)
        || process.outputs.as_ref().map_or(0, |o| o.len()) != ports.count_active(Direction::Output)
    {
        return Err(process_error!(
            ErrorKind::InvalidInput,
            "the audio buffers differ in number from the active ports"
        ));
    }
    if F::WIDTH == FloatWidth::F64 && !activation.f64 {
        return Err(process_error!(
            ErrorKind::InvalidInput,
            "a 64-bit block in an activation for 32-bit audio"
        ));
    }
    let steady = match process.steady_time {
        Some(time) => {
            let raw = i64::try_from(time.get()).map_err(|_| {
                process_error!(ErrorKind::InvalidInput, "the steady time does not fit i64")
            })?;
            if state.next_steady.is_some_and(|least| time.get() < least) {
                return Err(process_error!(
                    ErrorKind::InvalidInput,
                    "steady time goes backward"
                ));
            }
            Some((raw, time.get()))
        }
        None => None,
    };
    if process
        .in_events
        .is_some_and(|events| events.frames() != frames)
    {
        return Err(process_error!(
            ErrorKind::InvalidInput,
            "the input events are for another block length"
        ));
    }
    Ok(steady)
}

/// The block's output buffers: none when it was given none.
fn outputs<'p, 'c, F: Float>(
    process: &'p mut Process<'_, '_, 'c, F>,
) -> &'p mut [AudioBufferMut<'c, F>] {
    process.outputs.as_deref_mut().unwrap_or_default()
}

// The buffers are set up in two passes. Pass one (`fill_outputs`, then `fill_inputs`) checks every buffer
// and fills the channel-pointer table; pass two (`write_buffers`) builds the C buffers from one pointer to
// that table, so no write to the table comes after a pointer into it was taken.
impl Scratch {
    /// Pass one for the outputs: fills their part of the channel-pointer table. The table points
    /// into `outputs` and `self`, which must not move or be freed until the plugin has returned.
    fn fill_outputs<F: Float>(
        &mut self,
        layout: &PortLayout,
        ports: &ActiveFlags,
        outputs: &mut [AudioBufferMut<'_, F>],
        frames: Samples,
    ) -> Result<(), Error> {
        let n = frames.get();
        self.paired.iter_mut().for_each(|p| *p = false);
        // An inactive output is given channels of its own, zeroed again for every block.
        let mut silent = self.silent_out.chunks_exact_mut(self.frames);
        let mut given = outputs.iter_mut();
        for (j, decl) in layout.outputs.iter().enumerate() {
            let channels = decl.channels as usize;
            let at = decl.offset;
            let active = ports.is_active(Direction::Output, j);
            if self.spare[j] {
                for c in 0..channels {
                    let zeros = silent.next().ok_or_else(no_silence)?;
                    if !active {
                        zeros[..n].fill(0);
                        self.pointers[at + c] = zeros.as_mut_ptr().cast();
                    }
                }
            } else if !active {
                return Err(no_silence());
            }
            if !active {
                continue;
            }
            // The count was checked: there is one buffer per active output.
            let buffer = given.next().ok_or_else(no_silence)?;
            if buffer.planes.channels().count() != channels {
                return Err(process_error!(
                    ErrorKind::InvalidInput,
                    "an output's channel count differs from the declared one"
                ));
            }
            if short(buffer.planes.channels(), buffer.planes.frames(), frames) {
                return Err(process_error!(
                    ErrorKind::InvalidInput,
                    "an output buffer does not hold the block's frames"
                ));
            }
            for c in 0..channels {
                self.pointers[at + c] = buffer.planes.plane_mut(c).as_mut_ptr().cast();
            }
        }
        Ok(())
    }

    /// Pass one for the inputs, after the outputs: fills their part of the table and marks the
    /// outputs an in-place input shares. The table points into `inputs` and `self`, as for the
    /// outputs.
    fn fill_inputs<F: Float>(
        &mut self,
        layout: &PortLayout,
        ports: &ActiveFlags,
        inputs: &[AudioInput<'_, F>],
        frames: Samples,
    ) -> Result<(), Error> {
        let n = frames.get();
        // One channel of zeros for every channel of every inactive input.
        let zeros = self.silent_in.len().min(n);
        self.silent_in[..zeros].fill(0);
        let mut given = inputs.iter();
        for (i, decl) in layout.inputs.iter().enumerate() {
            let channels = decl.channels as usize;
            if !ports.is_active(Direction::Input, i) {
                if zeros < n {
                    return Err(no_silence());
                }
                let silent = self.silent_in.as_ptr().cast_mut().cast::<c_void>();
                self.pointers[decl.offset..decl.offset + channels].fill(silent);
                continue;
            }
            match given.next().ok_or_else(no_silence)? {
                AudioInput::Buffer(buffer) => {
                    if buffer.planes.channels().count() != channels {
                        return Err(process_error!(
                            ErrorKind::InvalidInput,
                            "an input's channel count differs from the declared one"
                        ));
                    }
                    if short(buffer.planes.channels(), buffer.planes.frames(), frames) {
                        return Err(process_error!(
                            ErrorKind::InvalidInput,
                            "an input buffer does not hold the block's frames"
                        ));
                    }
                    for c in 0..channels {
                        // The plugin must not write an input that is not in place; the pointer type is CLAP's.
                        self.pointers[decl.offset + c] =
                            buffer.planes.plane(c).as_ptr().cast_mut().cast();
                    }
                }
                AudioInput::InPlace => {
                    let j = pair_of(layout, decl).ok_or_else(not_pair)?;
                    if layout.outputs[j].channels != decl.channels
                        || self.paired[j]
                        || !ports.is_active(Direction::Output, j)
                    {
                        return Err(not_pair());
                    }
                    self.paired[j] = true;
                }
            }
        }
        Ok(())
    }

    /// Pass two: builds the C buffers over the table that pass one filled, for the same ports and
    /// buffers.
    fn write_buffers<F: Float>(
        &mut self,
        layout: &PortLayout,
        ports: &ActiveFlags,
        outputs: &[AudioBufferMut<'_, F>],
        inputs: &[AudioInput<'_, F>],
    ) -> Result<(), Error> {
        let table = self.pointers.as_mut_ptr();
        let mut given = outputs.iter();
        for (j, decl) in layout.outputs.iter().enumerate() {
            let (width, latency, mask) = if ports.is_active(Direction::Output, j) {
                // The plugin's mask is the result: it is never seeded from the last block's.
                let buffer = given.next().ok_or_else(no_silence)?;
                (F::WIDTH, buffer.latency, 0)
            } else {
                (
                    silent_width(F::WIDTH, decl),
                    Samples::ZERO,
                    ConstantMask::first_n(decl.channels as usize).bits(),
                )
            };
            write_buffer(
                width,
                &mut self.outputs[j],
                table,
                decl.offset,
                decl.channels,
                latency,
                mask,
            )?;
        }
        let mut given = inputs.iter();
        for (i, decl) in layout.inputs.iter().enumerate() {
            let (width, offset, latency, mask) = if !ports.is_active(Direction::Input, i) {
                (
                    silent_width(F::WIDTH, decl),
                    decl.offset,
                    Samples::ZERO,
                    ConstantMask::first_n(decl.channels as usize).bits(),
                )
            } else {
                match given.next().ok_or_else(no_silence)? {
                    AudioInput::Buffer(buffer) => (
                        F::WIDTH,
                        decl.offset,
                        buffer.latency,
                        buffer.constant_mask.bits(),
                    ),
                    AudioInput::InPlace => {
                        let j = pair_of(layout, decl).ok_or_else(not_pair)?;
                        // The in-place input shares the output's table.
                        (F::WIDTH, layout.outputs[j].offset, Samples::ZERO, 0)
                    }
                }
            };
            write_buffer(
                width,
                &mut self.inputs[i],
                table,
                offset,
                decl.channels,
                latency,
                mask,
            )?;
        }
        Ok(())
    }
}

/// Builds the event lists and the transport and calls the plugin's `process` over the buffers in
/// the scratch, answering its `clap_process_status`.
///
/// # Safety
///
/// The calling thread holds the role and the plugin is processing. The C buffers in the scratch
/// were written for `process`, whose buffers this does not touch, and what they point at is alive
/// and not otherwise used until this returns.
unsafe fn call_plugin<F: Float>(
    activation: &Activation,
    state: &mut ActivationState,
    process: &mut Process<'_, '_, '_, F>,
    steady: Option<(i64, u64)>,
    key: CookieKey,
) -> Result<clap_process_status, Error> {
    let frames = process.frames;
    let n = frames.get();
    let scratch = &mut state.scratch;
    let in_list = InList::new(&activation.host_state, &scratch.events);
    let in_c = in_list.as_clap();
    let out = process
        .out_events
        .as_deref_mut()
        .map_or(ptr::null_mut(), |out| {
            out.begin(n as u32);
            ptr::from_mut(out)
        });
    let out_list = OutList {
        host_state: ptr::from_ref(&*activation.host_state),
        events: out,
        refused: ptr::from_mut(&mut state.refused),
        key,
    };
    let out_c = out_list.as_clap();
    let transport_c: Option<clap_event_transport> = process
        .transport
        .map(|t| codec::transport_to_c(0, EventFlags::empty(), t))
        .transpose()
        .map_err(|_| {
            process_error!(
                ErrorKind::InvalidInput,
                "the transport is outside CLAP's range, or has a loop range while its loop is not active"
            )
        })?;
    let c_process = clap_process {
        steady_time: steady.map_or(-1, |(raw, _)| raw),
        frames_count: n as u32,
        transport: transport_c.as_ref().map_or(ptr::null(), ptr::from_ref),
        audio_inputs: scratch.inputs.as_ptr(),
        audio_outputs: scratch.outputs.as_mut_ptr(),
        audio_inputs_count: scratch.inputs.len() as u32,
        audio_outputs_count: scratch.outputs.len() as u32,
        in_events: &raw const in_c,
        out_events: &raw const out_c,
    };
    if let Some((_, time)) = steady {
        state.next_steady = Some(time + n as u64);
    }
    let plugin = activation.plugin;
    let Some(call) = plugin.get().process else {
        return Err(process_error!(
            ErrorKind::Malformed,
            "the plugin has no process"
        ));
    };
    activation
        .host_state
        .threads
        .processing
        .enter(plugin.0.as_ptr());
    #[cfg(feature = "unstable-drafts")]
    let scope = crate::call_scope::CallScope::enter(activation.host_state.id);
    // SAFETY: the plugin's own `process`, `[audio-thread & active & processing]`: by the caller's contract
    // this thread holds the role and the plugin is processing. Every pointer in `c_process` names data that
    // lives until the call returns: the scratch tables point into the caller's buffers (the caller's
    // contract), and the event lists point at `in_list`, `out_list` and the scratch.
    let status = unsafe { call(plugin.0.as_ptr(), &raw const c_process) };
    #[cfg(feature = "unstable-drafts")]
    drop(scope);
    activation.host_state.threads.processing.leave();
    Ok(status)
}

/// Gives each active output the constant mask the plugin wrote.
fn report_constant_masks<F: Float>(
    scratch: &Scratch,
    ports: &ActiveFlags,
    outputs: &mut [AudioBufferMut<'_, F>],
) {
    let active = scratch
        .outputs
        .iter()
        .enumerate()
        .filter(|(j, _)| ports.is_active(Direction::Output, *j));
    for (buffer, (_, c)) in outputs.iter_mut().zip(active) {
        buffer.constant_mask = ConstantMask::from_bits(c.constant_mask);
    }
}

fn read_status(status: clap_process_status) -> Result<ProcessStatus, Error> {
    match status {
        CLAP_PROCESS_ERROR => Err(process_error!(
            ErrorKind::Refused,
            "the plugin returned CLAP_PROCESS_ERROR"
        )),
        CLAP_PROCESS_CONTINUE => Ok(ProcessStatus::Continue),
        CLAP_PROCESS_CONTINUE_IF_NOT_QUIET => Ok(ProcessStatus::ContinueIfNotQuiet),
        CLAP_PROCESS_TAIL => Ok(ProcessStatus::Tail),
        CLAP_PROCESS_SLEEP => Ok(ProcessStatus::Sleep),
        _ => Err(process_error!(
            ErrorKind::Malformed,
            "the plugin returned an unknown process status"
        )),
    }
}

/// The input-event adapters of a flush on an inactive plugin, reserved when the plugin is made.
pub(crate) struct Flusher {
    scratch: InScratch,
    capacity: EventCapacity,
    refused: CounterWriter<Losses>,
}

impl Flusher {
    /// Adapters for `capacity` events, and the count of the events the flush refused.
    pub(crate) fn new(
        capacity: EventCapacity,
    ) -> Result<(Flusher, Counter<Losses>), TryReserveError> {
        let (refused, losses) = tutti_rt_metrics::counter::<Losses>();
        let scratch = InScratch::new(capacity)?;
        Ok((
            Flusher {
                scratch,
                capacity,
                refused,
            },
            losses,
        ))
    }
}

type FlushFn =
    unsafe extern "C" fn(*const clap_plugin, *const clap_input_events, *const clap_output_events);

/// What one flush builds its input in and counts its refusals in.
struct Adapters<'a> {
    scratch: &'a mut InScratch,
    capacity: EventCapacity,
    refused: &'a mut CounterWriter<Losses>,
}

/// One `flush` call: `input` is built into the adapters, the plugin's events go into `output`.
fn flush_with(
    plugin: PluginPtr,
    flush: FlushFn,
    host_state: &HostState,
    adapters: Adapters<'_>,
    input: Events<'_, Event<'_>>,
    output: &mut OutEvents,
) -> Result<(), Error> {
    let Adapters {
        scratch,
        capacity,
        refused,
    } = adapters;
    let frames = u32::try_from(input.frames().get()).map_err(|_| {
        static_error!(
            ErrorKind::InvalidInput,
            "flush the events",
            "the input events' block does not fit u32"
        )
    })?;
    let key = host_state.epochs.cookie_key(host_state.id);
    scratch
        .fill(&input, capacity, key)
        .map_err(|fault| fault_error!("flush the events", fault))?;
    let in_list = InList::new(host_state, scratch);
    let in_c = in_list.as_clap();
    // A flush happens at time 0, also when the input is empty and has no frames.
    output.begin(frames.max(1));
    let out_list = OutList {
        host_state: ptr::from_ref(host_state),
        events: ptr::from_mut(output),
        refused: ptr::from_mut(refused),
        key,
    };
    let out_c = out_list.as_clap();
    host_state.mark_used();
    // SAFETY: the plugin's own `flush`: on the main thread of an inactive plugin, or with the audio-thread
    // role held (the callers). The event lists point at `in_list`, `out_list` and the scratch, which live
    // until it returns, and `output` and `refused` are borrowed exclusively for the call.
    unsafe { flush(plugin.0.as_ptr(), &raw const in_c, &raw const out_c) };
    Ok(())
}

/// `params.flush` on an inactive plugin.
pub(crate) fn flush_inactive(
    plugin: PluginPtr,
    flush: FlushFn,
    host_state: &HostState,
    flusher: &mut Flusher,
    input: Events<'_, Event<'_>>,
    output: &mut OutEvents,
) -> Result<(), Error> {
    flush_with(
        plugin,
        flush,
        host_state,
        Adapters {
            scratch: &mut flusher.scratch,
            capacity: flusher.capacity,
            refused: &mut flusher.refused,
        },
        input,
        output,
    )
}

/// `params.flush` on the audio thread, in the activation's scratch.
#[allow(
    clippy::too_many_arguments,
    reason = "the plugin's call, the activation's two audio-thread facts and the call's own operands, each distinct"
)]
pub(crate) fn flush_audio(
    plugin: PluginPtr,
    flush: FlushFn,
    host_state: &HostState,
    capacity: EventCapacity,
    state: &mut ActivationState,
    input: Events<'_, Event<'_>>,
    output: &mut OutEvents,
) -> Result<(), Error> {
    let _call = host_state.threads.audio_call();
    flush_with(
        plugin,
        flush,
        host_state,
        Adapters {
            scratch: &mut state.scratch.events,
            capacity,
            refused: &mut state.refused,
        },
        input,
        output,
    )
}

use std::fmt;

use tutti_buffers::Float;
use tutti_buffers::MaxBlock;
use tutti_events::{Events, Timed};
use tutti_units::{Frame, Losses, Normalized, SampleRate, Samples};

use crate::audio_buffer::{AudioBufferMut, AudioInput};
use crate::events::codec::{Arena, Payload, PlainEvent};
use crate::events::{Event, EventCapacity, Transport};
use crate::param_changes::{ChangeCapacity, ParamPoint, ParamQueue};

pub use tutti_units::Tail;

/// Whether a plugin runs in time with the clock or as fast as it can (`ProcessModes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ProcessMode {
    /// Blocks arrive as the clock runs. A block may be sent as prefetch (computed ahead of time).
    Realtime,
    /// Faster or slower than realtime, as when exporting a file (`kOffline`).
    ///
    /// Changing to or from it takes a new `setup_processing`.
    Offline,
}

impl fmt::Display for ProcessMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Realtime => "realtime",
            Self::Offline => "offline",
        })
    }
}

/// What a plugin is told before it is activated: the sample rate and the largest block
/// (`ProcessSetup`).
///
/// The sample type (`f32` or `f64`) is given to
/// [`setup_processing`](crate::Plugin::setup_processing) as well.
///
/// # Examples
///
/// Blocks of up to 512 frames at 48 kHz, for exporting a file:
///
/// ```
/// use tutti_vst3::{ProcessMode, ProcessSetup};
/// use tutti_vst3::tutti_buffers::MaxBlock;
/// use tutti_vst3::tutti_units::{SampleRate, Samples};
///
/// let block = MaxBlock::new(Samples::new(512)).ok_or("block")?;
/// let rate = SampleRate::new(48_000.0).ok_or("rate")?;
/// let setup = ProcessSetup::new(block, rate);
/// assert_eq!(setup.mode, ProcessMode::Realtime);
/// assert_eq!(setup.with_mode(ProcessMode::Offline).mode, ProcessMode::Offline);
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProcessSetup {
    /// Realtime or offline.
    pub mode: ProcessMode,
    /// The largest block.
    pub max_block: MaxBlock,
    /// The sample rate.
    pub sample_rate: SampleRate,
}

impl ProcessSetup {
    /// Creates a realtime setup. See [`ProcessSetup`] for an example.
    #[must_use]
    pub const fn new(max_block: MaxBlock, sample_rate: SampleRate) -> Self {
        Self {
            mode: ProcessMode::Realtime,
            max_block,
            sample_rate,
        }
    }

    /// Sets the mode. See [`ProcessSetup`] for an example.
    #[must_use]
    pub const fn with_mode(mut self, mode: ProcessMode) -> Self {
        self.mode = mode;
        self
    }
}

/// One block of audio to process: the buffers, events and parameter changes the plugin is given.
///
/// A *block* is a chunk of audio handled in one call. Build a `Process` on the audio thread from
/// borrowed data, then give it to [`Processing::process`](crate::Processing::process). Building one
/// allocates nothing. Every part is optional.
///
/// # Which buses
///
/// The inputs and outputs are *positional*: one buffer per active audio bus, in the plugin's own
/// order. See [`BusLayout`](crate::BusLayout).
///
/// # What a block contains
///
/// - **Frames** are within `0..=max_block`; `0` is the form that only applies parameter changes.
///   Every buffer contains exactly `frames`.
/// - **Audio**: one buffer for each *active* audio bus, in `getBusInfo` order, each with the bus's
///   channel count. An inactive bus gets no buffer from your app.
/// - **Input events** are [`Events`] over a slice of
///   [`Timed<Event>`](tutti_events::Timed): sorted by offset and by project position, each offset
///   inside the block, at most the activation's [`EventCapacity`].
/// - **Input parameter changes** are one [`ParamQueue`] per parameter id, points
///   sorted by offset, values in `0..=1`, offsets inside the block.
/// - **Output** goes to an [`OutEvents`] and an [`OutChanges`] built before the stream starts.
///   `process` empties them when it starts, so read them between blocks.
/// - **Prefetch** is per block ([`Process::prefetch`]). A setup configured
///   [`ProcessMode::Offline`] always sends offline blocks.
///
/// The block value alone:
///
/// ```
/// use tutti_vst3::Process;
/// use tutti_vst3::tutti_units::Samples;
///
/// let block = Process::<f32>::new(Samples::new(64));
/// assert!(format!("{block:?}").contains("frames"));
/// ```
///
/// # Examples
///
/// The test instrument plays a note from an event, for one block:
///
/// ```
/// use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock, PlanesMut};
/// use tutti_vst3::tutti_events::{Events, Timed};
/// use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_units::{Frame, Normalized, SampleRate, Samples, Velocity};
/// use tutti_vst3::{AudioBufferMut, BlockCapacity, BusChannel, ChangeCapacity, Event};
/// use tutti_vst3::{EventCapacity, NoteOn, OutChanges, OutEvents, ParamPoint, ParamQueue};
/// use tutti_vst3::{Process, ProcessSetup, Transport};
/// # use tutti_vst3::{Host, Module};
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.filter_map(Result::ok)
/// #     .find(|c| c.is_instrument()).ok_or("none")?;
/// # let plugin = factory.create_plugin(&Host::new(main, "docs")?, &class.id)?;
/// # let setup = ProcessSetup::new(
/// #     MaxBlock::new(Samples::new(64)).ok_or("block")?,
/// #     SampleRate::new(48_000.0).ok_or("rate")?,
/// # );
/// # let mut plugin = plugin.setup_processing::<f32>(setup)?;
/// # plugin.activate_default_buses()?;
/// # let (mut plugin, mut processor) =
/// #     plugin.activate(BlockCapacity::default(), BlockCapacity::default())?;
/// # let (mut audio, _active) = plugin.enter_on_main_thread(&mut processor)?;
/// let mut processing = audio.start_processing()?;
///
/// // A4 (note 69) from the first frame of the block.
/// let note = NoteOn::new(
///     BusChannel::new(0),
///     NoteNumber::new(69).ok_or("note")?,
///     Velocity::new(1.0).ok_or("velocity")?,
/// );
/// let notes = [Timed::new(Samples::new(0), Event::from(note))];
/// let points = [ParamPoint::new(Samples::new(0), Normalized::new(0.5).ok_or("value")?)];
/// let queues = [ParamQueue::new(ParamId::new(7), &points)];
/// let transport = Transport::new().with_playing(true);
///
/// // The lists for what the plugin sends back are built once, ahead of time.
/// let mut out_events = OutEvents::with_capacity(EventCapacity::default());
/// let mut out_changes = OutChanges::with_capacity(ChangeCapacity::default());
/// let mut samples = vec![0.0f32; 2 * 64];
/// let mut outputs = [AudioBufferMut::from(PlanesMut::new(&mut samples, ChannelCount::STEREO)?)];
///
/// processing.process(
///     Process::<f32>::new(Samples::new(64))
///         .audio_inputs(&[]) // an instrument has no audio input
///         .audio_outputs(&mut outputs)
///         .in_events(Events::new(&notes, Samples::new(64))?)
///         .out_events(&mut out_events)
///         .in_changes(&queues)
///         .out_changes(&mut out_changes)
///         .transport(&transport)
///         .steady_time(Frame::new(0))
///         .prefetch(false),
/// )?;
///
/// assert!(samples.iter().any(|&sample| sample != 0.0));
/// // The test instrument copies each note to its output.
/// assert_eq!(out_events.len(), 1);
/// # Ok(())
/// # }
/// ```
pub struct Process<'a, 'b, 'c, F: Float> {
    pub(crate) frames: Samples,
    pub(crate) audio_inputs: &'a [AudioInput<'c, F>],
    pub(crate) audio_outputs: Option<&'b mut [AudioBufferMut<'c, F>]>,
    pub(crate) in_events: Option<Events<'a, Event<'a>>>,
    pub(crate) out_events: Option<&'b mut OutEvents>,
    pub(crate) in_changes: &'a [ParamQueue<'a>],
    pub(crate) out_changes: Option<&'b mut OutChanges>,
    pub(crate) transport: Option<&'a Transport>,
    pub(crate) steady_time: Option<Frame>,
    pub(crate) prefetch: bool,
}

impl<'a, 'b, 'c, F: Float> Process<'a, 'b, 'c, F> {
    /// Creates a block of `frames` frames with no buses, no events and no changes.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn new(frames: Samples) -> Self {
        Self {
            frames,
            audio_inputs: &[],
            audio_outputs: None,
            in_events: None,
            out_events: None,
            in_changes: &[],
            out_changes: None,
            transport: None,
            steady_time: None,
            prefetch: false,
        }
    }

    /// Sets the input buses, one per active audio input bus of the plugin, in the plugin's order
    /// (`getBusInfo`).
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn audio_inputs(mut self, inputs: &'a [AudioInput<'c, F>]) -> Self {
        self.audio_inputs = inputs;
        self
    }

    /// Sets the output buses, one per active audio output bus of the plugin, in the plugin's order
    /// (`getBusInfo`).
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn audio_outputs(mut self, outputs: &'b mut [AudioBufferMut<'c, F>]) -> Self {
        self.audio_outputs = Some(outputs);
        self
    }

    /// Sets the events that happen in this block. See [`Process`] for an example.
    #[must_use]
    pub fn in_events(mut self, events: Events<'a, Event<'a>>) -> Self {
        self.in_events = Some(events);
        self
    }

    /// Sets the list that the plugin's output events go into.
    ///
    /// Without one, the events the plugin writes are refused and not counted as lost: the app did not ask
    /// for them. See [`Process`] for an example.
    #[must_use]
    pub fn out_events(mut self, out: &'b mut OutEvents) -> Self {
        self.out_events = Some(out);
        self
    }

    /// Sets the parameter changes that happen in this block. See [`Process`] for an example.
    #[must_use]
    pub fn in_changes(mut self, queues: &'a [ParamQueue<'a>]) -> Self {
        self.in_changes = queues;
        self
    }

    /// Sets the list that the plugin's output parameter changes go into.
    ///
    /// Without one, the changes the plugin writes are refused and not counted as lost: the app did not
    /// ask for them. See [`Process`] for an example.
    #[must_use]
    pub fn out_changes(mut self, out: &'b mut OutChanges) -> Self {
        self.out_changes = Some(out);
        self
    }

    /// Sets the number of samples since the start of the project, not counting loops
    /// (`continousTimeSamples`, marked valid by `kContTimeValid`).
    ///
    /// If unset, the plugin is told it has none. A time past `i64::MAX` refuses the block. See
    /// [`Process`] for an example.
    #[must_use]
    pub fn steady_time(mut self, time: Frame) -> Self {
        self.steady_time = Some(time);
        self
    }

    /// Sets the transport. Without one the plugin gets a stopped transport.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn transport(mut self, transport: &'a Transport) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Sets whether the block is sent as `kPrefetch` (computed ahead of time) instead of
    /// `kRealtime`.
    ///
    /// Under an offline setup a prefetch block is refused. See [`Process`] for an example.
    #[must_use]
    pub fn prefetch(mut self, prefetch: bool) -> Self {
        self.prefetch = prefetch;
        self
    }
}

impl<F: Float> fmt::Debug for Process<'_, '_, '_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Process")
            .field("frames", &self.frames)
            .field("audio_inputs", &self.audio_inputs.len())
            .field("in_changes", &self.in_changes.len())
            .field("prefetch", &self.prefetch)
            .finish_non_exhaustive()
    }
}

/// The events a plugin wrote during a block, such as notes it sends out.
///
/// Build it before the audio thread starts, give it to a block with [`Process::out_events`], and
/// read it between blocks. `process` empties it when the next block starts. Events past its
/// capacity are counted in [`losses`](Self::losses).
///
/// # Examples
///
/// ```
/// use tutti_vst3::{EventCapacity, OutEvents};
///
/// let mut out = OutEvents::with_capacity(EventCapacity::default());
/// assert!(out.is_empty());
/// assert_eq!((out.len(), out.iter().len()), (0, 0));
/// assert_eq!(out.losses(), Default::default());
/// out.clear();
/// ```
///
/// [`Process`] shows one being filled.
// The lists a block fills are `Vec`s whose capacity is reserved when the list is built, and every push is
// checked against it: a push past it is refused and counted, so nothing allocates in a block. They become
// `tutti_rt_capped_vec::CappedVec`s when the crate adopts the split `tutti-rt` crates.
pub struct OutEvents {
    pub(crate) items: Vec<(PlainEvent, Payload)>,
    pub(crate) arena: Arena,
    capacity: usize,
    pub(crate) losses: Losses,
}

impl OutEvents {
    /// Creates a list with room for `capacity` events and their data.
    ///
    /// This allocates. Make the list before the audio thread starts. See [`OutEvents`] for an
    /// example.
    #[must_use]
    pub fn with_capacity(capacity: EventCapacity) -> Self {
        Self {
            items: Vec::with_capacity(capacity.count),
            arena: Arena::new(capacity.raw_bytes),
            capacity: capacity.count,
            losses: Losses::default(),
        }
    }

    /// Returns how many events were written.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` if no event was written.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Empties the list. It keeps its memory.
    #[inline]
    pub fn clear(&mut self) {
        self.items.clear();
        self.arena.clear();
    }

    /// Returns how many events the plugin wrote that the list could not take, in all blocks so far.
    ///
    /// That happens when the list is smaller than the activation's capacity.
    #[must_use]
    pub fn losses(&self) -> Losses {
        self.losses
    }

    /// Returns the events, each at its offset in the block, in offset order.
    ///
    /// The binding stored only events it had checked, so every one is returned.
    #[must_use]
    #[inline]
    pub fn iter(&self) -> OutEventsIter<'_> {
        OutEventsIter { list: self, at: 0 }
    }

    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }
}

impl fmt::Debug for OutEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutEvents")
            .field("len", &self.items.len())
            .finish_non_exhaustive()
    }
}

impl<'a> IntoIterator for &'a OutEvents {
    type Item = Timed<Event<'a>>;
    type IntoIter = OutEventsIter<'a>;

    fn into_iter(self) -> OutEventsIter<'a> {
        self.iter()
    }
}

/// The events of an [`OutEvents`], in offset order.
///
/// It is an [`ExactSizeIterator`]. An event's data and text borrow the list.
#[derive(Clone)]
pub struct OutEventsIter<'a> {
    list: &'a OutEvents,
    at: usize,
}

impl std::fmt::Debug for OutEventsIter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutEventsIter")
            .field("left", &(self.list.items.len() - self.at))
            .finish_non_exhaustive()
    }
}

impl<'a> Iterator for OutEventsIter<'a> {
    type Item = Timed<Event<'a>>;

    #[inline]
    fn next(&mut self) -> Option<Timed<Event<'a>>> {
        let (raw, payload) = self.list.items.get(self.at)?;
        self.at += 1;
        let event = crate::events::codec::view(&raw.0, *payload, &self.list.arena)?;
        // The offset was checked to be inside the block when the plugin wrote the event.
        let offset = usize::try_from(raw.0.sampleOffset).ok()?;
        Some(Timed::new(Samples::new(offset), event))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.list.items.len() - self.at;
        (left, Some(left))
    }
}

impl ExactSizeIterator for OutEventsIter<'_> {}
impl std::iter::FusedIterator for OutEventsIter<'_> {}

/// The parameter changes a plugin wrote during a block.
///
/// A plugin reports values it moves by itself, such as a level meter. Build the list before the
/// audio thread starts and give it to a block with [`Process::out_changes`].
///
/// # Examples
///
/// ```
/// use tutti_vst3::{ChangeCapacity, OutChanges};
///
/// let mut out = OutChanges::with_capacity(ChangeCapacity::new(8, 16));
/// assert!(out.is_empty());
/// assert_eq!((out.len(), out.iter().len()), (0, 0));
/// assert_eq!(out.losses(), Default::default());
/// out.clear();
/// ```
///
/// [`Process`] shows one being given to a block.
pub struct OutChanges {
    pub(crate) queues: Vec<(u32, Vec<ParamPoint>)>,
    pub(crate) used: usize,
    pub(crate) losses: Losses,
}

impl OutChanges {
    /// Creates a list with room for `capacity.queues` parameters of `capacity.points` points each.
    ///
    /// This allocates. Make the list before the audio thread starts. See [`OutChanges`] for an
    /// example.
    #[must_use]
    pub fn with_capacity(capacity: ChangeCapacity) -> Self {
        Self {
            queues: (0..capacity.queues)
                .map(|_| (0, Vec::with_capacity(capacity.points)))
                .collect(),
            used: 0,
            losses: Losses::default(),
        }
    }

    /// Returns how many parameters were written.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.used
    }

    /// Returns `true` if no parameter was written.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    /// Empties the list. It keeps its memory.
    #[inline]
    pub fn clear(&mut self) {
        self.used = 0;
    }

    /// Adds the points of parameter `id`, which is not in the list yet, without allocating: each one there
    /// is no room for is counted.
    pub(crate) fn push(&mut self, id: u32, points: &[(i32, f64)]) {
        let Some(slot) = self.queues.get_mut(self.used) else {
            self.losses += Losses::refused(points.len() as u64);
            return;
        };
        let taken = points.len().min(slot.1.capacity());
        self.losses += Losses::refused((points.len() - taken) as u64);
        slot.0 = id;
        slot.1.clear();
        // The plugin's list took no value outside 0 to 1.
        slot.1
            .extend(points[..taken].iter().filter_map(|&(offset, value)| {
                let value = Normalized::new(value)?;
                Some(ParamPoint::new(Samples::new(offset as usize), value))
            }));
        self.used += 1;
    }

    /// Returns how many points the list had no room for, in all blocks so far: those past the room of
    /// one parameter ([`ChangeCapacity::points`]), and all those of a parameter past
    /// [`ChangeCapacity::queues`].
    #[must_use]
    pub fn losses(&self) -> Losses {
        self.losses
    }

    /// Returns the parameters that were written, each with its points sorted by offset.
    #[must_use]
    #[inline]
    pub fn iter(&self) -> OutChangesIter<'_> {
        OutChangesIter {
            queues: self.queues[..self.used].iter(),
        }
    }
}

impl<'a> IntoIterator for &'a OutChanges {
    type Item = (tutti_param::ParamId, &'a [ParamPoint]);
    type IntoIter = OutChangesIter<'a>;

    fn into_iter(self) -> OutChangesIter<'a> {
        self.iter()
    }
}

/// The parameters of an [`OutChanges`].
///
/// It is an [`ExactSizeIterator`] and fused, and it can be cloned.
#[derive(Clone)]
pub struct OutChangesIter<'a> {
    queues: std::slice::Iter<'a, (u32, Vec<ParamPoint>)>,
}

impl fmt::Debug for OutChangesIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutChangesIter")
            .field("left", &self.queues.len())
            .finish()
    }
}

impl<'a> Iterator for OutChangesIter<'a> {
    type Item = (tutti_param::ParamId, &'a [ParamPoint]);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (id, points) = self.queues.next()?;
        Some((tutti_param::ParamId::new(*id), points.as_slice()))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.queues.size_hint()
    }
}

impl ExactSizeIterator for OutChangesIter<'_> {}
impl std::iter::FusedIterator for OutChangesIter<'_> {}

impl fmt::Debug for OutChanges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutChanges")
            .field("len", &self.used)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod out_changes_tests {
    use super::*;

    /// Room for one parameter of two points: the third point is a loss, and so are all of the next
    /// parameter's.
    #[test]
    fn every_point_without_room_is_counted() {
        let mut out = OutChanges::with_capacity(ChangeCapacity::new(1, 2));
        out.push(7, &[(0, 0.0), (1, 0.5), (2, 1.0)]);
        assert_eq!(out.losses(), Losses::refused(1));
        out.push(8, &[(0, 0.0), (1, 0.5)]);
        out.push(9, &[(0, 0.0), (1, 0.5)]);
        assert_eq!(out.losses(), Losses::refused(5));
        let kept: Vec<_> = out
            .iter()
            .map(|(id, points)| (id.get(), points.len()))
            .collect();
        assert_eq!(kept, [(7, 2)]);
    }
}

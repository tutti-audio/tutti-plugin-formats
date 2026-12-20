//! `IAudioProcessor::process` (`ivstaudioprocessor.h`): one block of audio, events and parameter changes.
//!
//! A block is a [`Process`] value: the frame count, the audio buffers of each bus, the input events and
//! parameter changes, a place for what the plugin writes and the transport.
//! [`AudioThread::process`](crate::plugin::AudioThread::process) checks it against what the plugin declared,
//! calls the plugin and returns `()`: VST3's `process` answers `kResultOk` or an error.
//!
//! - **Frames** are within `0..=max_block`; `0` is the flush form. Every buffer holds exactly `frames`.
//! - **Buses**: a block carries one buffer for each *active* audio bus, in `getBusInfo` order: input slot `i` is
//!   the `i`-th active input bus (see [`BusLayout`](crate::bus::BusLayout)), and each buffer has the bus's channel
//!   count. An inactive bus gets no buffer from the app: the binding gives it a silent one of its own. A count
//!   that differs from the active buses is [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) and the
//!   plugin is not called.
//! - **Input events** are [`Events`] over a slice of
//!   [`Timed<Event>`](tutti_events::Timed): sorted by offset and by project position, each offset inside the
//!   block, at most the activation's [`EventCapacity`].
//! - **Input parameter changes** are one [`ParamQueue`] per parameter id, points sorted by offset, values in
//!   `0..=1`, offsets inside the block.
//! - **Output** goes to an [`OutEvents`] and an [`OutChanges`] built before the stream starts; `process`
//!   empties them when it starts, so read them between blocks.
//! - **Prefetch** is per block ([`Process::prefetch`]); a setup configured [`ProcessMode::Offline`] always
//!   sends offline blocks.
//!
//! # Errors
//!
//! [`process`](crate::plugin::AudioThread::process) refuses a block that does not match what the plugin
//! declared before it calls the plugin, with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) and
//! a reason that starts with "process a block"; the plugin's own
//! refusal is [`ErrorKind::Refused`](crate::ErrorKind::Refused). Both are counted in
//! [`ProcessorCounts::blocks_lost`](crate::plugin::ProcessorCounts::blocks_lost).
//!
//! # Examples
//!
//! A block of 64 frames through a stereo effect with one parameter change, the buffers built from the layout:
//!
//! ```no_run
//! use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
//! use tutti_vst3::param_changes::{ParamPoint, ParamQueue};
//! use tutti_vst3::plugin::AudioThread;
//! use tutti_vst3::process::Process;
//! use tutti_vst3::tutti_buffers::{ChannelCount, Planes, PlanesMut};
//! use tutti_vst3::tutti_units::{Normalized, Samples};
//! use tutti_vst3::tutti_param::ParamId;
//!
//! fn block(audio: &mut AudioThread<'_>, input: &[f32], output: &mut [f32]) -> Result<(), Box<dyn std::error::Error>> {
//!     let inputs = [AudioInput::Buffer(AudioBuffer::from(Planes::new(input, ChannelCount::STEREO)?))];
//!     let mut outputs = [AudioBufferMut::from(PlanesMut::new(output, ChannelCount::STEREO)?)];
//!     // A point at offset 0 sets the parameter for the whole block.
//!     let points = [ParamPoint::new(0, Normalized::new(0.5).expect("in range"))];
//!     let changes = [ParamQueue::new(ParamId::new(7), &points)];
//!     audio.process(
//!         Process::<f32>::new(Samples::new(64))
//!             .audio_inputs(&inputs)
//!             .audio_outputs(&mut outputs)
//!             .in_changes(&changes),
//!     )?;
//!     Ok(())
//! }
//! # let _ = block;
//! ```
//!
//! The block value alone:
//!
//! ```
//! use tutti_vst3::process::Process;
//! use tutti_vst3::tutti_units::Samples;
//!
//! let block = Process::<f32>::new(Samples::new(64));
//! assert!(format!("{block:?}").contains("frames"));
//! ```

use std::fmt;

use tutti_buffers::Float;
use tutti_buffers::MaxBlock;
use tutti_events::Events;
use tutti_units::{Losses, SampleRate, Samples};

use crate::audio_buffer::{AudioBufferMut, AudioInput};
use crate::events::codec::{Arena, Payload, PlainEvent};
use crate::events::{Event, EventCapacity, Transport};
use crate::param_changes::{ChangeCapacity, ParamPoint, ParamQueue};

pub use tutti_units::Tail;

/// How a plugin is used (`ProcessModes`, in a setup).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ProcessMode {
    /// Realtime: blocks arrive as the clock runs; a block may be sent as prefetch.
    Realtime,
    /// Offline: faster or slower than realtime (`kOffline`); changing to or from it is a `configure`.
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

/// What `setupProcessing` is given, beside the sample type (`ProcessSetup`).
///
/// # Examples
///
/// ```
/// use tutti_vst3::process::{ProcessMode, ProcessSetup};
/// use tutti_vst3::tutti_buffers::MaxBlock;
/// use tutti_vst3::tutti_units::{SampleRate, Samples};
///
/// let setup = ProcessSetup::new(MaxBlock::new(Samples::new(512)).unwrap(), SampleRate::new(48_000.0).unwrap())
///     .with_mode(ProcessMode::Offline);
/// assert_eq!(setup.mode, ProcessMode::Offline);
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
    /// A realtime setup.
    #[must_use]
    pub const fn new(max_block: MaxBlock, sample_rate: SampleRate) -> Self {
        Self {
            mode: ProcessMode::Realtime,
            max_block,
            sample_rate,
        }
    }

    /// The setup's mode.
    #[must_use]
    pub const fn with_mode(mut self, mode: ProcessMode) -> Self {
        self.mode = mode;
        self
    }
}

/// One block, built on the audio thread from borrowed data.
pub struct Process<'a, 'b, 'c, F: Float> {
    pub(crate) frames: Samples,
    pub(crate) audio_inputs: &'a [AudioInput<'c, F>],
    pub(crate) audio_outputs: Option<&'b mut [AudioBufferMut<'c, F>]>,
    pub(crate) in_events: Option<Events<'a, Event<'a>>>,
    pub(crate) out_events: Option<&'b mut OutEvents>,
    pub(crate) in_changes: &'a [ParamQueue<'a>],
    pub(crate) out_changes: Option<&'b mut OutChanges>,
    pub(crate) transport: Option<&'a Transport>,
    pub(crate) prefetch: bool,
}

impl<'a, 'b, 'c, F: Float> Process<'a, 'b, 'c, F> {
    /// A block of `frames` frames with no buses, no events and no changes.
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
            prefetch: false,
        }
    }

    /// The input buses, one per audio input bus of the plugin, in `getBusInfo` order.
    #[must_use]
    pub fn audio_inputs(mut self, inputs: &'a [AudioInput<'c, F>]) -> Self {
        self.audio_inputs = inputs;
        self
    }

    /// The output buses, one per audio output bus of the plugin, in `getBusInfo` order.
    #[must_use]
    pub fn audio_outputs(mut self, outputs: &'b mut [AudioBufferMut<'c, F>]) -> Self {
        self.audio_outputs = Some(outputs);
        self
    }

    /// The input events.
    #[must_use]
    pub fn in_events(mut self, events: Events<'a, Event<'a>>) -> Self {
        self.in_events = Some(events);
        self
    }

    /// Where the plugin's output events go.
    #[must_use]
    pub fn out_events(mut self, out: &'b mut OutEvents) -> Self {
        self.out_events = Some(out);
        self
    }

    /// The input parameter changes.
    #[must_use]
    pub fn in_changes(mut self, queues: &'a [ParamQueue<'a>]) -> Self {
        self.in_changes = queues;
        self
    }

    /// Where the plugin's output parameter changes go.
    #[must_use]
    pub fn out_changes(mut self, out: &'b mut OutChanges) -> Self {
        self.out_changes = Some(out);
        self
    }

    /// The transport. Without one the plugin gets a stopped transport.
    #[must_use]
    pub fn transport(mut self, transport: &'a Transport) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Whether the block is sent as `kPrefetch` instead of `kRealtime`; refused under an offline setup.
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

/// The events a plugin wrote in a block: storage built before the stream starts.
///
/// Give it to a block with [`Process::out_events`], read it between blocks (`process` empties it when the next
/// block starts); events past its capacity are counted in [`lost`](Self::lost).
///
/// # Examples
///
/// ```
/// use tutti_vst3::events::EventCapacity;
/// use tutti_vst3::process::OutEvents;
///
/// let out = OutEvents::with_capacity(EventCapacity::default());
/// assert!(out.is_empty());
/// assert_eq!(out.iter().len(), 0);
/// ```
pub struct OutEvents {
    pub(crate) items: Vec<(PlainEvent, Payload)>,
    pub(crate) arena: Arena,
    capacity: usize,
    pub(crate) lost: Losses,
}

impl OutEvents {
    /// A list of up to `capacity` events, and room for their payload.
    #[must_use]
    pub fn with_capacity(capacity: EventCapacity) -> Self {
        Self {
            items: Vec::with_capacity(capacity.count),
            arena: Arena::new(capacity.raw_bytes),
            capacity: capacity.count,
            lost: Losses::default(),
        }
    }

    /// The events written.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether no event was written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Empties the list.
    pub fn clear(&mut self) {
        self.items.clear();
        self.arena.clear();
    }

    /// The events the list could not take after the plugin wrote them (the list was smaller than the
    /// activation's capacity): cumulative.
    #[must_use]
    pub fn lost(&self) -> Losses {
        self.lost
    }

    /// The events, in order. The binding stored only events it had checked, so every one is yielded.
    #[must_use]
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
    type Item = Event<'a>;
    type IntoIter = OutEventsIter<'a>;

    fn into_iter(self) -> OutEventsIter<'a> {
        self.iter()
    }
}

/// The events of an [`OutEvents`], in order: an `ExactSizeIterator`. An event's data and text borrow the list.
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
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        let (raw, payload) = self.list.items.get(self.at)?;
        self.at += 1;
        crate::events::codec::view(&raw.0, *payload, &self.list.arena)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.list.items.len() - self.at;
        (left, Some(left))
    }
}

impl ExactSizeIterator for OutEventsIter<'_> {}
impl std::iter::FusedIterator for OutEventsIter<'_> {}

/// The parameter changes a plugin wrote in a block.
pub struct OutChanges {
    pub(crate) queues: Vec<(u32, Vec<ParamPoint>)>,
    pub(crate) used: usize,
    pub(crate) lost: Losses,
}

impl OutChanges {
    /// A list of up to `capacity.queues` parameters of up to `capacity.points` points each.
    #[must_use]
    pub fn with_capacity(capacity: ChangeCapacity) -> Self {
        Self {
            queues: (0..capacity.queues)
                .map(|_| (0, Vec::with_capacity(capacity.points)))
                .collect(),
            used: 0,
            lost: Losses::default(),
        }
    }

    /// The parameters written.
    #[must_use]
    pub fn len(&self) -> usize {
        self.used
    }

    /// Whether no parameter was written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    /// Empties the list.
    pub fn clear(&mut self) {
        self.used = 0;
    }

    /// The queues the list could not take: cumulative.
    #[must_use]
    pub fn lost(&self) -> Losses {
        self.lost
    }

    /// The written parameters: each id with its points, sorted by offset.
    #[must_use]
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

/// The parameters of an [`OutChanges`]: an `ExactSizeIterator`, fused, that clones.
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

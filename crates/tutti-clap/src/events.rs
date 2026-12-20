//! The events of events.h: what a host sends a plugin in `process`, and what the plugin sends back.
//!
//! A stream of input events is a slice of [`Timed<Event>`](tutti_events::Timed) (an offset in frames from the
//! block's start and an [`Event`]: flags and an [`EventBody`]) that `tutti_events::Events::new(&items, frames)`
//! checks is sorted and inside the block. Pass it with [`Process::in_events`](crate::process::Process::in_events).
//! What the plugin sends back is read with [`OutEvents::iter`](crate::process::OutEvents::iter). Events are
//! typed (`NoteOn`, `ParamValue`, `Midi`, ...); an event of a space the crate does not know is
//! [`RawEvent`]. Ranges CLAP states (a velocity, a pan, a note id) are range-checked types: building one
//! outside its range is not possible.
//!
//! ```
//! use tutti_clap::events::{Event, EventBody, ParamValue};
//! use tutti_clap::tutti_events::{Events, Timed};
//! use tutti_clap::tutti_units::{ParamId, Samples};
//!
//! let items = [Timed::new(
//!     Samples::new(0),
//!     Event::new(EventBody::ParamValue(ParamValue::new(ParamId::new(3), 0.25))),
//! )];
//! let events = Events::new(&items, Samples::new(32))?;
//! assert_eq!(events.len(), 1);
//! # Ok::<(), tutti_clap::tutti_events::EventsError>(())
//! ```
//!
//! An event's header time is the [`Timed`](tutti_events::Timed) offset it travels with, so an
//! [`Event`] holds the flags and the body.
//!
//! # Building a block's events without allocating
//!
//! The audio thread must not allocate, so a block's list is not a `Vec` made per block. Allocate one list
//! with the thread, with room for the most events a block takes (the same number the activation reserved in
//! its [`EventCapacity`]), and reuse it: `clear` keeps the room, and pushing below it allocates nothing. The
//! main thread reaches the audio thread through a bounded queue that was allocated before the first block:
//! any wait-free or lock-free queue that never allocates when it pushes or pops (a bounded
//! `std::sync::mpsc::sync_channel` as below; an SPSC ring such as `rtrb` is the usual choice in production). A
//! full queue refuses the push and gives the change back: the main thread retries or counts it, and never
//! waits.
//!
//! ```
//! use std::sync::mpsc::{self, Receiver};
//! use tutti_clap::events::{Event, EventBody, ParamValue};
//! use tutti_clap::tutti_events::{Events, EventsError, Timed};
//! use tutti_clap::tutti_units::{ParamId, Samples};
//!
//! /// What the main thread sends: a change and the frame of the block it should land on, in time order.
//! struct Change {
//!     frame: usize,
//!     id: ParamId,
//!     value: f64,
//! }
//!
//! /// Fills `items` (allocated once, with its capacity) from the queue, without allocating.
//! fn fill(items: &mut Vec<Timed<Event<'static>>>, queue: &Receiver<Change>, frames: usize) {
//!     items.clear();
//!     while items.len() < items.capacity() {
//!         let Ok(change) = queue.try_recv() else { break };
//!         // Past the block's end the change lands on its last frame; a later change never sorts before it.
//!         let at = Samples::new(change.frame.min(frames - 1));
//!         items.push(Timed::new(
//!             at,
//!             Event::new(EventBody::ParamValue(ParamValue::new(change.id, change.value))),
//!         ));
//!     }
//! }
//!
//! # fn main() -> Result<(), EventsError> {
//! let (to_audio, queue) = mpsc::sync_channel(64); // allocated here, on the main thread
//! let mut items = Vec::with_capacity(16); // allocated with the audio thread
//!
//! // Main thread: `try_send` never waits; a full queue gives the change back.
//! let change = Change { frame: 10, id: ParamId::new(3), value: 0.25 };
//! assert!(to_audio.try_send(change).is_ok());
//!
//! // Audio thread, each block:
//! fill(&mut items, &queue, 64);
//! let events = Events::new(&items, Samples::new(64))?;
//! assert_eq!(events.len(), 1);
//! // ... `Process::<f32>::new(frames).in_events(events)`
//! # Ok(())
//! # }
//! ```
//!
//! [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/realtime_host.rs)
//! runs this beside a real audio thread.

use bitflags::bitflags;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::{Message, MidiChannel};
use tutti_ump::Ump;
use tutti_ump::ump::WordsError;
use tutti_units::{
    Amplitude, Beat, Bpm, Normalized, ParamId, RoundFrom, Seconds, Semitones, Unit, Velocity,
};

use crate::fixedpoint::OutOfFixedRange;
use crate::plugin::InstanceId;

/// The note id of a CLAP note event: `0..=i32::MAX`. CLAP's `-1` wildcard is `None` in a
/// [`NoteAddress`].
///
/// # Examples
///
/// ```
/// use tutti_clap::events::NoteId;
///
/// assert_eq!(NoteId::new(5).map(NoteId::get), Some(5));
/// assert_eq!(NoteId::new(-1), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Unit)]
#[unit(range(min = 0, max = 2147483647))]
#[unit(Serde(feature = "serde"))]
pub struct NoteId(i32);

impl std::fmt::Display for NoteId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

/// The port index of a CLAP note event: `0..=i16::MAX`. CLAP's `-1` wildcard is `None` in a
/// [`NoteAddress`].
///
/// # Examples
///
/// ```
/// use tutti_clap::events::PortIndex;
///
/// assert_eq!(PortIndex::new(2).map(PortIndex::get), Some(2));
/// assert_eq!(PortIndex::new(-1), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Unit)]
#[unit(range(min = 0, max = 32767))]
#[unit(Serde(feature = "serde"))]
pub struct PortIndex(i16);

impl std::fmt::Display for PortIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

/// The pan note expression: `0` left, `0.5` centre, `1` right.
///
/// It converts to and from [`tutti_units::Pan`] (`-1..=1`) with [`RoundFrom`].
///
/// # Examples
///
/// ```
/// use tutti_clap::events::Pan;
/// use tutti_units::RoundFrom;
///
/// assert_eq!(Pan::round_from(tutti_units::Pan::LEFT), Pan::new(0.0).unwrap());
/// assert_eq!(tutti_units::Pan::round_from(Pan::new(0.5).unwrap()), tutti_units::Pan::default());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Unit)]
#[unit(range(min = 0.0, max = 1.0, neutral = 0.5))]
#[unit(Serde(feature = "serde"))]
pub struct Pan(f64);

impl RoundFrom<tutti_units::Pan> for Pan {
    fn round_from(value: tutti_units::Pan) -> Self {
        Pan::clamped((value.get() + 1.0) / 2.0)
    }
}

impl RoundFrom<Pan> for tutti_units::Pan {
    fn round_from(value: Pan) -> Self {
        tutti_units::Pan::clamped(value.get() * 2.0 - 1.0)
    }
}

/// A parameter pointer the plugin issued (`clap_param_info::cookie`), which a host gives back.
///
/// CLAP: "the host will either provide the cookie as issued or nullptr". A `Cookie` remembers the plugin
/// instance and the cookie epoch it was issued in, and the binding passes it only to that instance in that
/// epoch: any other cookie reaches the plugin as null, which CLAP requires a plugin to handle. The binding
/// never dereferences it, and safe code cannot make one.
///
/// The epoch is the plugin's parameter epoch, which `clap_host_params::rescan(CLAP_PARAM_RESCAN_ALL)` bumps
/// ("the cookie is invalidated by a call to ... rescan(ALL)"): a cookie from before such a rescan reaches the
/// plugin as null.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cookie {
    pub(crate) ptr: usize,
    pub(crate) instance: InstanceId,
    pub(crate) kind: CookieKind,
    pub(crate) epoch: u64,
}

/// What a cookie was issued for: each kind has its own epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CookieKind {
    /// A parameter's (`params.rescan(ALL)` ends its epoch).
    Param,
    /// A trigger's (`triggers.rescan(ALL)` ends its epoch).
    #[cfg(feature = "unstable-drafts")]
    Trigger,
}

impl Cookie {
    /// A parameter cookie the plugin issued in `epoch`.
    pub(crate) fn issue(ptr: usize, instance: InstanceId, epoch: u64) -> Self {
        Self {
            ptr,
            instance,
            kind: CookieKind::Param,
            epoch,
        }
    }

    /// A trigger cookie the plugin issued in `epoch`.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn issue_trigger(ptr: usize, instance: InstanceId, epoch: u64) -> Self {
        Self {
            ptr,
            instance,
            kind: CookieKind::Trigger,
            epoch,
        }
    }
}

/// The ids of the draft event spaces the host's `event_registry` answers (`query`), so a draft event is
/// built and read with no lookup.
///
/// Each space is named by its extension's id: `"clap.triggers/1"` and `"clap.tuning/2"`. The host's
/// `event_registry` also answers the name `"clap.core"` for the core space 0: that name is the binding's own,
/// since events.h gives the core space none.
#[cfg(feature = "unstable-drafts")]
pub mod space {
    /// The space of [`TriggerEvent`](crate::ext::triggers::TriggerEvent) (`clap.triggers/1`).
    pub const TRIGGERS: u16 = 1;
    /// The space of [`TuningEvent`](crate::ext::tuning::TuningEvent) (`clap.tuning/2`).
    pub const TUNING: u16 = 2;

    pub(crate) fn is_typed(space_id: u16) -> bool {
        space_id == TRIGGERS || space_id == TUNING
    }
}

/// Why a [`RawEvent`] is not the draft event it was asked to be.
#[cfg(feature = "unstable-drafts")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The event is of another space or type.
    #[error("the event is of another space or type")]
    WrongEvent,
    /// The payload is shorter than the event's struct.
    #[error("the event is shorter than its struct")]
    Truncated,
    /// A field is outside the range CLAP states.
    #[error("an event field is out of range")]
    OutOfRange,
}

bitflags! {
    /// `clap_event_flags`. Bits events.h does not define are kept as the plugin sent them.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct EventFlags: u32 {
        /// The event is live input (a played note), not a replayed one.
        const IS_LIVE = 1;
        /// The event should not be recorded.
        const DONT_RECORD = 2;
    }
}

/// The PCKN tuple (port, channel, key, note id) of a note event; `None` is CLAP's `-1` wildcard
/// (events.h:124-140).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteAddress {
    /// The note id, as the host numbered the note.
    pub note_id: Option<NoteId>,
    /// The note port.
    pub port_index: Option<PortIndex>,
    /// The MIDI channel.
    pub channel: Option<MidiChannel>,
    /// The key.
    pub key: Option<NoteNumber>,
}

impl NoteAddress {
    /// The address with the note id `note_id`.
    #[must_use]
    pub const fn with_note_id(mut self, note_id: NoteId) -> Self {
        self.note_id = Some(note_id);
        self
    }

    /// The address with the note port `port_index`.
    #[must_use]
    pub const fn with_port_index(mut self, port_index: PortIndex) -> Self {
        self.port_index = Some(port_index);
        self
    }

    /// The address with the MIDI channel `channel`.
    #[must_use]
    pub const fn with_channel(mut self, channel: MidiChannel) -> Self {
        self.channel = Some(channel);
        self
    }

    /// The address with the key `key`.
    #[must_use]
    pub const fn with_key(mut self, key: NoteNumber) -> Self {
        self.key = Some(key);
        self
    }
}

/// The address of a note-on: the port, channel and key are always named, since events.h calls a note-on with a
/// `-1` (wildcard) for any of them invalid. Only the note id may be unknown (`None` is `-1`, "not
/// tracked").
///
/// # Examples
///
/// ```
/// use tutti_clap::events::{NoteAddress, NoteOnAddress, PortIndex};
/// use tutti_midi1::MidiChannel;
/// use tutti_midi1::channel_voice::NoteNumber;
///
/// let address = NoteOnAddress::new(
///     PortIndex::new(0).unwrap(),
///     MidiChannel::new(1).unwrap(),
///     NoteNumber::new(60).unwrap(),
/// );
/// let wide = NoteAddress::from(address);
/// assert_eq!(wide.key, Some(address.key));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteOnAddress {
    /// The note id, as the host numbered the note.
    pub note_id: Option<NoteId>,
    /// The note port.
    pub port_index: PortIndex,
    /// The MIDI channel.
    pub channel: MidiChannel,
    /// The key.
    pub key: NoteNumber,
}

impl NoteOnAddress {
    /// The address of the key `key` on `channel` of the note port `port_index`, with no note id.
    #[must_use]
    pub const fn new(port_index: PortIndex, channel: MidiChannel, key: NoteNumber) -> Self {
        Self {
            note_id: None,
            port_index,
            channel,
            key,
        }
    }

    /// The address with the note id `note_id`.
    #[must_use]
    pub const fn with_note_id(mut self, note_id: NoteId) -> Self {
        self.note_id = Some(note_id);
        self
    }
}

impl From<NoteOnAddress> for NoteAddress {
    fn from(a: NoteOnAddress) -> Self {
        NoteAddress {
            note_id: a.note_id,
            port_index: Some(a.port_index),
            channel: Some(a.channel),
            key: Some(a.key),
        }
    }
}

/// A note-on: where, and how hard. Its address has no wildcard, so an invalid note-on cannot be built:
///
/// ```compile_fail,E0308
/// use tutti_clap::events::{NoteOn, NoteOnAddress};
/// use tutti_units::Velocity;
///
/// let _ = NoteOn::new(NoteOnAddress::new(None, None, None), Velocity::new(0.5).unwrap());
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteOn {
    /// The note it names.
    pub address: NoteOnAddress,
    /// The velocity.
    pub velocity: Velocity,
}

impl NoteOn {
    /// A note-on at `address` with `velocity`.
    #[must_use]
    pub const fn new(address: NoteOnAddress, velocity: Velocity) -> Self {
        Self { address, velocity }
    }
}

/// A note-off: where, and how hard.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Note {
    /// The note it names.
    pub address: NoteAddress,
    /// The velocity.
    pub velocity: Velocity,
}

impl Note {
    /// A note-off (or choke, or end) at `address` with `velocity`.
    #[must_use]
    pub const fn new(address: NoteAddress, velocity: Velocity) -> Self {
        Self { address, velocity }
    }
}

/// A note expression's kind and value (events.h:170-203).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Expression {
    /// Linear volume, `0 < x <= 4`.
    Volume(Amplitude),
    /// Pan.
    Pan(Pan),
    /// Tuning in semitones, `-120..=120`.
    Tuning(Semitones),
    /// Vibrato amount.
    Vibrato(Normalized),
    /// Expression amount.
    Expression(Normalized),
    /// Brightness.
    Brightness(Normalized),
    /// Pressure.
    Pressure(Normalized),
}

/// A note expression on a note.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteExpression {
    /// The note it names.
    pub address: NoteAddress,
    /// The expression.
    pub expression: Expression,
}

impl NoteExpression {
    /// `expression` on the notes `address` names.
    #[must_use]
    pub const fn new(address: NoteAddress, expression: Expression) -> Self {
        Self {
            address,
            expression,
        }
    }
}

/// A parameter value (`clap_event_param_value`): the plain value, in the parameter's own range.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ParamValue {
    /// The parameter.
    pub param_id: ParamId,
    /// The parameter's cookie, if the host has one it got from this plugin.
    pub cookie: Option<Cookie>,
    /// The notes it applies to.
    pub address: NoteAddress,
    /// The value.
    pub value: f64,
}

impl ParamValue {
    /// `value` for the parameter `param_id`, for every note and with no cookie.
    #[must_use]
    pub const fn new(param_id: ParamId, value: f64) -> Self {
        Self {
            param_id,
            cookie: None,
            address: NoteAddress {
                note_id: None,
                port_index: None,
                channel: None,
                key: None,
            },
            value,
        }
    }

    /// The event with the parameter's `cookie`, which a [`ParamInfo`](crate::ext::params::ParamInfo) gave, if it gave one.
    #[must_use]
    pub const fn with_cookie(mut self, cookie: Option<Cookie>) -> Self {
        self.cookie = cookie;
        self
    }

    /// The event for the notes `address` names.
    #[must_use]
    pub const fn with_address(mut self, address: NoteAddress) -> Self {
        self.address = address;
        self
    }
}

/// A parameter modulation (`clap_event_param_mod`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ParamMod {
    /// The parameter.
    pub param_id: ParamId,
    /// The parameter's cookie, if the host has one it got from this plugin.
    pub cookie: Option<Cookie>,
    /// The notes it applies to.
    pub address: NoteAddress,
    /// The amount to add.
    pub amount: f64,
}

impl ParamMod {
    /// The modulation `amount` for the parameter `param_id`, for every note and with no cookie.
    #[must_use]
    pub const fn new(param_id: ParamId, amount: f64) -> Self {
        Self {
            param_id,
            cookie: None,
            address: NoteAddress {
                note_id: None,
                port_index: None,
                channel: None,
                key: None,
            },
            amount,
        }
    }

    /// The event with the parameter's `cookie`, which a [`ParamInfo`](crate::ext::params::ParamInfo) gave, if it gave one.
    #[must_use]
    pub const fn with_cookie(mut self, cookie: Option<Cookie>) -> Self {
        self.cookie = cookie;
        self
    }

    /// The event for the notes `address` names.
    #[must_use]
    pub const fn with_address(mut self, address: NoteAddress) -> Self {
        self.address = address;
        self
    }
}

/// One number of a [`TimeSignature`]: a positive `u16` (`tsig_num`, `tsig_denom`), so no value the header
/// cannot carry, and no zero, is writable.
///
/// It is a `u16` because `clap_event_transport` declares both fields `uint16_t`; `tutti_vst3`'s is an `i32`
/// because VST3's `ProcessContext` declares `int32`.
///
/// # Examples
///
/// ```
/// use tutti_clap::events::SignatureNumber;
///
/// assert_eq!(SignatureNumber::new(3).map(SignatureNumber::get), Some(3));
/// assert!(SignatureNumber::new(0).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(min = 1, max = 65535))]
#[unit(Serde(feature = "serde"))]
pub struct SignatureNumber(u16);

impl std::fmt::Display for SignatureNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

/// A time signature: the beats in a bar over the note value of a beat.
///
/// # Examples
///
/// ```
/// use tutti_clap::events::{SignatureNumber, TimeSignature};
///
/// let waltz = TimeSignature::new(SignatureNumber::new(3).unwrap(), SignatureNumber::new(4).unwrap());
/// assert_eq!((waltz.numerator.get(), waltz.denominator.get()), (3, 4));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TimeSignature {
    /// The beats in a bar (`tsig_num`).
    pub numerator: SignatureNumber,
    /// The note value of a beat (`tsig_denom`).
    pub denominator: SignatureNumber,
}

impl TimeSignature {
    /// The signature `numerator`/`denominator`.
    #[must_use]
    pub const fn new(numerator: SignatureNumber, denominator: SignatureNumber) -> Self {
        Self {
            numerator,
            denominator,
        }
    }
}

/// The change of a tempo per sample (`tempo_inc`), in beats per minute: any finite number.
///
/// # Examples
///
/// ```
/// use tutti_clap::events::TempoIncrement;
///
/// assert_eq!(TempoIncrement::new(0.001).map(TempoIncrement::get), Some(0.001));
/// assert!(TempoIncrement::new(f64::NAN).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Unit)]
#[unit(range(what = "finite", valid = |raw| raw.is_finite()))]
#[unit(Serde(feature = "serde"))]
pub struct TempoIncrement(f64);

impl TempoIncrement {
    /// A tempo that does not change.
    pub const ZERO: Self = Self(0.0);
}

/// The tempo of the transport (`HAS_TEMPO`): the tempo and its change per sample until the next transport
/// event.
///
/// # Examples
///
/// ```
/// use tutti_clap::events::{Tempo, TempoIncrement};
/// use tutti_units::Bpm;
///
/// let tempo = Tempo::new(Bpm::new(120.0).unwrap()).with_increment(TempoIncrement::new(0.5).unwrap());
/// assert_eq!((tempo.bpm.get(), tempo.increment.get()), (120.0, 0.5));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Tempo {
    /// The tempo in beats per minute (`tempo`).
    pub bpm: Bpm,
    /// The change of `bpm` per sample (`tempo_inc`).
    pub increment: TempoIncrement,
}

impl Tempo {
    /// A tempo of `bpm` that does not change.
    #[must_use]
    pub const fn new(bpm: Bpm) -> Self {
        Self {
            bpm,
            increment: TempoIncrement::ZERO,
        }
    }

    /// The tempo with `increment` set.
    #[must_use]
    pub const fn with_increment(mut self, increment: TempoIncrement) -> Self {
        self.increment = increment;
        self
    }
}

/// The loop of the transport: its start and its end on a timeline ([`Beat`] or [`Seconds`]), the end not
/// before the start.
///
/// The header (`events.h`) gives no order, but a loop that ends before it starts is no range, so
/// [`new`](Self::new) refuses it; a plugin's transport event that carries one is refused. An empty loop
/// (`start == end`), which hosts send as zeros, is a range: `tutti_vst3`'s `LoopRange` has the same rule
/// (`tutti_units::LoopRange` refuses an empty one, so it is not used).
///
/// # Examples
///
/// ```
/// use tutti_clap::events::LoopRange;
/// use tutti_units::Beat;
///
/// let cycle = LoopRange::new(Beat::new(4.0), Beat::new(12.0)).unwrap();
/// assert_eq!((cycle.start(), cycle.end()), (Beat::new(4.0), Beat::new(12.0)));
/// assert!(LoopRange::new(Beat::new(12.0), Beat::new(4.0)).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopRange<T = Beat> {
    start: T,
    end: T,
}

impl<T: PartialOrd + Copy> LoopRange<T> {
    /// The loop from `start` to `end`; `None` when `end` is before `start` (or either is not a number).
    #[must_use]
    pub fn new(start: T, end: T) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }

    /// Where the loop starts.
    #[must_use]
    pub fn start(self) -> T {
        self.start
    }

    /// Where the loop ends.
    #[must_use]
    pub fn end(self) -> T {
        self.end
    }
}

#[cfg(feature = "serde")]
impl<T: serde::Serialize> serde::Serialize for LoopRange<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (&self.start, &self.end).serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de, T: serde::Deserialize<'de> + PartialOrd + Copy> serde::Deserialize<'de> for LoopRange<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (start, end) = <(T, T)>::deserialize(deserializer)?;
        Self::new(start, end)
            .ok_or_else(|| serde::de::Error::custom("a loop ends before it starts"))
    }
}

/// The beats timeline of the transport (`HAS_BEATS_TIMELINE`): the song position, the start and number of
/// the current bar and the loop.
///
/// A position is a [`Beat`], which is a quarter note whatever the time signature. `events.h` says only
/// "position in beats" (`song_pos_beats`) and "start pos of the current bar" (`bar_start`) and
/// `fixedpoint.h` "beat time", and gives no unit; a beat is read as a quarter note, as VST3's
/// `projectTimeMusic` (`tutti_vst3`'s `QuarterNotes`) and clap-wrapper, which copies one to the other, do.
/// `QuarterNotes` is `tutti_vst3`'s own type, which this crate cannot name, so the same concept is a
/// [`Beat`] here.
///
/// # Examples
///
/// ```
/// use tutti_clap::events::{BeatsTimeline, LoopRange};
/// use tutti_units::Beat;
///
/// let timeline = BeatsTimeline::new(Beat::new(9.5), Beat::new(8.0), 2)
///     .with_loop_range(LoopRange::new(Beat::new(4.0), Beat::new(12.0)).unwrap());
/// assert_eq!(timeline.bar_number, 2);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BeatsTimeline {
    /// The song position (`song_pos_beats`).
    pub position: Beat,
    /// The start of the current bar (`bar_start`).
    pub bar_start: Beat,
    /// The number of the current bar, counted from 0 (`bar_number`). A host that does not know it sends 0.
    pub bar_number: i32,
    /// The loop (`loop_start_beats`, `loop_end_beats`), valid while the transport's `loop_active` is set:
    /// a transport sent with a range and without `loop_active` is refused, and a received one has a range
    /// only while the loop is active.
    pub loop_range: Option<LoopRange<Beat>>,
}

impl BeatsTimeline {
    /// A timeline at `position`, in the bar that starts at `bar_start` and is numbered `bar_number`, with no
    /// loop range.
    #[must_use]
    pub const fn new(position: Beat, bar_start: Beat, bar_number: i32) -> Self {
        Self {
            position,
            bar_start,
            bar_number,
            loop_range: None,
        }
    }

    /// The timeline with `loop_range` set.
    #[must_use]
    pub const fn with_loop_range(mut self, loop_range: LoopRange<Beat>) -> Self {
        self.loop_range = Some(loop_range);
        self
    }
}

/// The seconds timeline of the transport (`HAS_SECONDS_TIMELINE`): the song position and the loop.
///
/// # Examples
///
/// ```
/// use tutti_clap::events::{LoopRange, SecondsTimeline};
/// use tutti_units::Seconds;
///
/// let timeline = SecondsTimeline::new(Seconds::new(2.5))
///     .with_loop_range(LoopRange::new(Seconds::new(1.0), Seconds::new(3.0)).unwrap());
/// assert_eq!(timeline.position, Seconds::new(2.5));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SecondsTimeline {
    /// The song position (`song_pos_seconds`).
    pub position: Seconds,
    /// The loop (`loop_start_seconds`, `loop_end_seconds`), valid while the transport's `loop_active` is
    /// set, as [`BeatsTimeline::loop_range`].
    pub loop_range: Option<LoopRange<Seconds>>,
}

impl SecondsTimeline {
    /// A timeline at `position` with no loop range.
    #[must_use]
    pub const fn new(position: Seconds) -> Self {
        Self {
            position,
            loop_range: None,
        }
    }

    /// The timeline with `loop_range` set.
    #[must_use]
    pub const fn with_loop_range(mut self, loop_range: LoopRange<Seconds>) -> Self {
        self.loop_range = Some(loop_range);
        self
    }
}

/// A transport that cannot be sent as a `clap_event_transport`.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// A position or a loop bound does not fit CLAP's 31-bit fixed point.
    #[error("a transport time: {0}")]
    Time(#[from] OutOfFixedRange),
    /// A loop range is set while `loop_active` is not: a plugin reads the range only while the loop is
    /// active (events.h), so it would be lost.
    #[error("a transport has a loop range while its loop is not active")]
    LoopRangeWhileInactive,
}

/// The transport of a block (`clap_event_transport`): a field that is `None` is not valid, and the plugin is
/// told so by its flag (`HAS_TEMPO`, `HAS_BEATS_TIMELINE`, `HAS_SECONDS_TIMELINE`, `HAS_TIME_SIGNATURE`).
///
/// The playing, recording, loop and pre-roll states are flags of their own. A position is a [`Beat`] or
/// [`Seconds`] and travels as CLAP's 31-bit fixed point ([`BeatTime`](crate::fixedpoint::BeatTime),
/// [`SecTime`](crate::fixedpoint::SecTime)):
///
/// - sending rounds to the nearest `1 / 2^31` (exact for a multiple of it, which a position read from a
///   plugin always is) and refuses, with [`TransportError::Time`], a position that is not finite or does not
///   fit an `i64` count (about 4.29 billion beats or seconds);
/// - receiving is exact for a count of at most 2^53, and a transport event with a count past it is refused
///   (the plugin's `try_push` answers `false`), never rounded. A plugin's event is also refused when a
///   flagged tempo is not a positive finite number, a flagged `tempo_inc` is not finite, a flagged time
///   signature has a zero number or a loop ends before it starts.
///
/// The fields of a flag that is not set are sent as 0 and ignored when received.
///
/// # Examples
///
/// ```
/// use tutti_clap::events::{BeatsTimeline, SignatureNumber, Tempo, TimeSignature, Transport};
/// use tutti_units::{Beat, Bpm};
///
/// let transport = Transport::default()
///     .with_playing(true)
///     .with_tempo(Tempo::new(Bpm::new(120.0).unwrap()))
///     .with_beats(BeatsTimeline::new(Beat::new(9.5), Beat::new(8.0), 2))
///     .with_time_signature(TimeSignature::new(
///         SignatureNumber::new(4).unwrap(),
///         SignatureNumber::new(4).unwrap(),
///     ));
/// assert!(transport.seconds.is_none());
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Transport {
    /// The transport is playing (`IS_PLAYING`).
    pub playing: bool,
    /// The transport is recording (`IS_RECORDING`).
    pub recording: bool,
    /// The loop is active (`IS_LOOP_ACTIVE`).
    pub loop_active: bool,
    /// The transport is within its pre-roll (`IS_WITHIN_PRE_ROLL`).
    pub within_pre_roll: bool,
    /// The tempo.
    pub tempo: Option<Tempo>,
    /// The time signature.
    pub time_signature: Option<TimeSignature>,
    /// The beats timeline.
    pub beats: Option<BeatsTimeline>,
    /// The seconds timeline.
    pub seconds: Option<SecondsTimeline>,
}

impl Transport {
    /// The transport with `playing` set.
    #[must_use]
    pub const fn with_playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    /// The transport with `recording` set.
    #[must_use]
    pub const fn with_recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    /// The transport with `loop_active` set.
    #[must_use]
    pub const fn with_loop_active(mut self, loop_active: bool) -> Self {
        self.loop_active = loop_active;
        self
    }

    /// The transport with `within_pre_roll` set.
    #[must_use]
    pub const fn with_within_pre_roll(mut self, within_pre_roll: bool) -> Self {
        self.within_pre_roll = within_pre_roll;
        self
    }

    /// The transport with `tempo` set.
    #[must_use]
    pub const fn with_tempo(mut self, tempo: Tempo) -> Self {
        self.tempo = Some(tempo);
        self
    }

    /// The transport with `time_signature` set.
    #[must_use]
    pub const fn with_time_signature(mut self, time_signature: TimeSignature) -> Self {
        self.time_signature = Some(time_signature);
        self
    }

    /// The transport with `beats` set.
    #[must_use]
    pub const fn with_beats(mut self, beats: BeatsTimeline) -> Self {
        self.beats = Some(beats);
        self
    }

    /// The transport with `seconds` set.
    #[must_use]
    pub const fn with_seconds(mut self, seconds: SecondsTimeline) -> Self {
        self.seconds = Some(seconds);
        self
    }
}

/// A MIDI 1.0 event (`clap_event_midi`): one whole message, `data[0]` a status byte, the bytes past the
/// message's length 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Midi {
    /// The note port.
    pub port_index: PortIndex,
    /// The message bytes.
    pub data: [u8; 3],
}

impl Midi {
    /// The event for the bytes `data` on the note port `port_index`.
    #[must_use]
    pub const fn new(port_index: PortIndex, data: [u8; 3]) -> Self {
        Self { port_index, data }
    }
}

impl Midi {
    /// The event for a MIDI 1.0 message, padded with zeros, or `None` for a SysEx byte (a whole SysEx is a
    /// [`MidiSysex`]).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::events::{Midi, PortIndex};
    /// use tutti_midi1::data_format::parse_exact;
    ///
    /// let message = parse_exact(&[0xC3, 7]).unwrap();
    /// let event = Midi::from_message(PortIndex::new(1).unwrap(), message).unwrap();
    /// assert_eq!(event.data, [0xC3, 7, 0]);
    /// assert_eq!(event.message(), Some(message));
    /// ```
    #[must_use]
    pub fn from_message(port_index: PortIndex, message: Message) -> Option<Self> {
        let data = match message {
            Message::ChannelVoice(channel, voice) => voice.to_bytes(channel).padded(),
            Message::System(system) => system.to_bytes().padded(),
            Message::SysEx(_) => return None,
        };
        Some(Self { port_index, data })
    }

    /// The message, read by its status byte's length; the bytes past it are ignored. `None` when `data[0]`
    /// is not a status byte that starts a message.
    #[must_use]
    pub fn message(&self) -> Option<Message> {
        tutti_midi1::data_format::parse_exact(&self.data)
    }
}

/// A SysEx event (`clap_event_midi_sysex`): the whole message, `0xF0` first and `0xF7` last, and the bytes
/// borrowed from the caller or from an [`OutEvents`](crate::process::OutEvents).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MidiSysex<'a> {
    /// The note port.
    pub port_index: PortIndex,
    /// The message, `F0 .. F7`.
    pub buffer: &'a [u8],
}

impl<'a> MidiSysex<'a> {
    /// The event for the message `buffer`, `F0 .. F7`, on the note port `port_index`.
    #[must_use]
    pub const fn new(port_index: PortIndex, buffer: &'a [u8]) -> Self {
        Self { port_index, buffer }
    }
}

/// A MIDI 2.0 event (`clap_event_midi2`): one UMP, four words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Midi2 {
    /// The note port.
    pub port_index: PortIndex,
    /// The packet's words, zero past the message type's size.
    pub data: [u32; 4],
}

impl Midi2 {
    /// The event for the packet words `data` on the note port `port_index`.
    #[must_use]
    pub const fn new(port_index: PortIndex, data: [u32; 4]) -> Self {
        Self { port_index, data }
    }
}

impl Midi2 {
    /// The event for a UMP.
    #[must_use]
    pub fn from_ump(port_index: PortIndex, ump: Ump) -> Self {
        Self {
            port_index,
            data: ump.into(),
        }
    }

    /// The UMP.
    ///
    /// # Errors
    ///
    /// Returns the [`WordsError`] when a word past the message type's size is not zero.
    pub fn ump(&self) -> Result<Ump, WordsError> {
        Ump::try_from(self.data)
    }
}

/// The event spaces [`RawEvent::new`] refuses: the draft extensions' typed events own them.
const RESERVED_SPACES: [u16; 2] = [1, 2];

/// An event of another space, or of a type this crate does not decode: its header's ids and its payload,
/// the bytes after the header.
///
/// Core-space (`space_id == 0`) events a host sends are the typed [`EventBody`] variants, never a raw one:
/// [`new`](Self::new) refuses that space, so a raw event cannot carry a pointer the binding does not own
/// (a parameter cookie). Events a plugin sends in the core space that this crate does not decode come back
/// as `RawEvent`s, and cannot be sent again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RawEvent<'a> {
    space_id: u16,
    type_id: u16,
    payload: &'a [u8],
}

impl<'a> RawEvent<'a> {
    /// A raw event of `space_id` and `type_id`, or `None` for the core space (`space_id == 0`) and for spaces
    /// 1 and 2, which the draft extensions own (with or without the `unstable-drafts` feature).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::events::RawEvent;
    ///
    /// assert!(RawEvent::new(7, 99, &[1, 2, 3]).is_some());
    /// assert!(RawEvent::new(0, 5, &[]).is_none());
    /// ```
    #[must_use]
    pub fn new(space_id: u16, type_id: u16, payload: &'a [u8]) -> Option<Self> {
        // The spaces 1 and 2 are the draft extensions' typed events (triggers, tuning): reserved with or
        // without the `unstable-drafts` feature, so cargo's feature unification never changes the answer.
        if RESERVED_SPACES.contains(&space_id) {
            return None;
        }
        (space_id != clap_sys::events::CLAP_CORE_EVENT_SPACE_ID).then_some(Self {
            space_id,
            type_id,
            payload,
        })
    }

    /// A raw event as a plugin sent it, whatever its space.
    pub(crate) fn from_plugin(space_id: u16, type_id: u16, payload: &'a [u8]) -> Self {
        Self {
            space_id,
            type_id,
            payload,
        }
    }

    /// The event space.
    #[must_use]
    pub fn space_id(&self) -> u16 {
        self.space_id
    }

    /// The type within the space.
    #[must_use]
    pub fn type_id(&self) -> u16 {
        self.type_id
    }

    /// The bytes after the event header.
    #[must_use]
    pub fn payload(&self) -> &'a [u8] {
        self.payload
    }
}

/// What an event is.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum EventBody<'a> {
    /// A note starts.
    NoteOn(NoteOn),
    /// A note is released.
    NoteOff(Note),
    /// A note stops at once. It carries no velocity (events.h:157-159).
    NoteChoke(NoteAddress),
    /// A voice ended: the plugin sends it to say the note's voice is free. It carries no velocity.
    NoteEnd(NoteAddress),
    /// A note expression.
    NoteExpression(NoteExpression),
    /// A parameter value.
    ParamValue(ParamValue),
    /// A parameter modulation.
    ParamMod(ParamMod),
    /// The user began changing a parameter.
    ParamGestureBegin(ParamId),
    /// The user stopped changing a parameter.
    ParamGestureEnd(ParamId),
    /// The transport.
    Transport(Transport),
    /// A MIDI 1.0 message.
    Midi(Midi),
    /// A SysEx message.
    MidiSysex(MidiSysex<'a>),
    /// A MIDI 2.0 UMP.
    Midi2(Midi2),
    /// A draft trigger (`clap.triggers/1`), in [`space::TRIGGERS`].
    #[cfg(feature = "unstable-drafts")]
    Trigger(crate::ext::triggers::TriggerEvent),
    /// A draft tuning change (`clap.tuning/2`), in [`space::TUNING`].
    #[cfg(feature = "unstable-drafts")]
    Tuning(crate::ext::tuning::TuningEvent),
    /// Another event space, or a type this crate does not decode.
    Raw(RawEvent<'a>),
}

/// An event: its flags and what it is. The header's time is the offset the event travels with.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Event<'a> {
    /// The event's flags.
    pub flags: EventFlags,
    /// What it is.
    pub body: EventBody<'a>,
}

impl<'a> Event<'a> {
    /// An event with no flags.
    #[must_use]
    pub const fn new(body: EventBody<'a>) -> Self {
        Self {
            flags: EventFlags::empty(),
            body,
        }
    }

    /// The event with `flags`.
    #[must_use]
    pub const fn with_flags(mut self, flags: EventFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// How many events, and how many bytes of raw events, one `process` takes: reserved at
/// [`activate`](crate::plugin::Plugin::activate), so the audio thread allocates nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EventCapacity {
    /// The most input events one `process` takes.
    pub count: usize,
    /// The most payload bytes the raw events of one `process` hold in all.
    pub raw_bytes: usize,
}

impl EventCapacity {
    /// Room for `count` input events and `raw_bytes` bytes of raw event payloads in one `process`.
    #[must_use]
    pub const fn new(count: usize, raw_bytes: usize) -> Self {
        Self { count, raw_bytes }
    }
}

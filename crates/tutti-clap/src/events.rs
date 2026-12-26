use bitflags::bitflags;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::{Message, MidiChannel};
use tutti_param::ParamId;
use tutti_ump::Ump;
use tutti_ump::ump::WordsError;
use tutti_units::{
    Amplitude, Beat, Bpm, Normalized, RoundFrom, Seconds, Semitones, Unit, Velocity,
};

use crate::fixedpoint::OutOfFixedRange;
use crate::plugin::InstanceId;

/// The note id of a CLAP note event: `0..=i32::MAX`. CLAP's `-1` wildcard is `None` in a
/// [`NoteAddress`].
///
/// # Examples
///
/// ```
/// use tutti_clap::NoteId;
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
/// use tutti_clap::PortIndex;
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
/// use tutti_clap::Pan;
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

/// A handle a plugin gave you for one of its parameters, to hand back when you set it.
///
/// It saves the plugin a lookup. You get one from a [`ParamInfo`](crate::ParamInfo) and attach it
/// with [`ParamValue::with_cookie`]. You never need one: sending none is always correct.
///
/// # Specification
///
/// CLAP: "the host will either provide the cookie as issued or nullptr"
/// (`clap_param_info::cookie`). A `Cookie` remembers the plugin instance and the cookie epoch it
/// was issued in. The binding passes it only to that instance in that epoch. Any other cookie
/// reaches the plugin as null, which CLAP requires a plugin to handle. The binding never
/// dereferences it, and safe code cannot make one.
///
/// The epoch is the plugin's parameter epoch. `clap_host_params::rescan(CLAP_PARAM_RESCAN_ALL)`
/// ends it ("the cookie is invalidated by a call to ... rescan(ALL)"), so a cookie from before such
/// a rescan reaches the plugin as null.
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

// The ids of the draft event spaces the host's `event_registry` answers (`query`), so a draft event is
// built and read with no lookup.
//
// Each space is named by its extension's id: `"clap.triggers/1"` and `"clap.tuning/2"`. The host's
// `event_registry` also answers the name `"clap.core"` for the core space 0: that name is the binding's own,
// since events.h gives the core space none.
#[cfg(feature = "unstable-drafts")]
/// The space of [`TriggerEvent`](crate::TriggerEvent) (`clap.triggers/1`).
pub const EVENT_SPACE_TRIGGERS: u16 = 1;
#[cfg(feature = "unstable-drafts")]
/// The space of [`TuningEvent`](crate::TuningEvent) (`clap.tuning/2`).
pub const EVENT_SPACE_TUNING: u16 = 2;

#[cfg(feature = "unstable-drafts")]
pub(crate) fn is_typed(space_id: u16) -> bool {
    space_id == EVENT_SPACE_TRIGGERS || space_id == EVENT_SPACE_TUNING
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

/// Which notes an event is for: any mix of note id, port, channel and key.
///
/// A field left `None` matches every value, as CLAP's `-1` wildcard does (events.h:124-140). The
/// default matches every note. A *note id* is a number you give a note so that you can name it
/// again; a *port* is a note input of the plugin.
///
/// # Examples
///
/// Every note of key 60 on channel 0, and then only note number 7:
///
/// ```
/// use tutti_clap::{NoteAddress, NoteId, PortIndex};
/// use tutti_midi1::MidiChannel;
/// use tutti_midi1::channel_voice::NoteNumber;
///
/// let middle_c = NoteAddress::default()
///     .with_port_index(PortIndex::new(0).unwrap())
///     .with_channel(MidiChannel::new(0).unwrap())
///     .with_key(NoteNumber::new(60).unwrap());
/// assert_eq!(middle_c.note_id, None);
///
/// let one_note = middle_c.with_note_id(NoteId::new(7).unwrap());
/// assert_eq!(one_note.note_id, NoteId::new(7));
/// ```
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
    /// Returns the address with the note id `note_id`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_note_id(mut self, note_id: NoteId) -> Self {
        self.note_id = Some(note_id);
        self
    }

    /// Returns the address with the note port `port_index`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_port_index(mut self, port_index: PortIndex) -> Self {
        self.port_index = Some(port_index);
        self
    }

    /// Returns the address with the MIDI channel `channel`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_channel(mut self, channel: MidiChannel) -> Self {
        self.channel = Some(channel);
        self
    }

    /// Returns the address with the key `key`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_key(mut self, key: NoteNumber) -> Self {
        self.key = Some(key);
        self
    }
}

/// The address of a note that starts: its port, channel and key, and optionally a note id.
///
/// Unlike [`NoteAddress`], port, channel and key are always named, since events.h calls a note-on
/// with a `-1` (wildcard) for any of them invalid. Only the note id may be unknown (`None` is `-1`,
/// "not tracked").
///
/// # Examples
///
/// Middle C on the first port, and the same as a wider address:
///
/// ```
/// use tutti_clap::{NoteAddress, NoteOnAddress, PortIndex};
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
    /// Creates the address of key `key` on `channel` of note port `port_index`, with no note id.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(port_index: PortIndex, channel: MidiChannel, key: NoteNumber) -> Self {
        Self {
            note_id: None,
            port_index,
            channel,
            key,
        }
    }

    /// Returns the address with the note id `note_id`.
    ///
    /// See the [type's example](Self#examples).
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

/// A note starting: which note, and how hard it was played.
///
/// *Velocity* is how hard, from 0 to 1. The address has no wildcard, so an invalid note-on cannot
/// be built.
///
/// # Examples
///
/// Play middle C at half velocity:
///
/// ```
/// use tutti_clap::{Event, EventBody, NoteOn, NoteOnAddress, PortIndex};
/// use tutti_midi1::MidiChannel;
/// use tutti_midi1::channel_voice::NoteNumber;
/// use tutti_units::Velocity;
///
/// let address = NoteOnAddress::new(
///     PortIndex::new(0).unwrap(),
///     MidiChannel::new(0).unwrap(),
///     NoteNumber::new(60).unwrap(),
/// );
/// let event = Event::from(NoteOn::new(address, Velocity::new(0.5).unwrap()));
/// assert!(matches!(event.body, EventBody::NoteOn(_)));
/// ```
///
/// A wildcard does not compile:
///
/// ```compile_fail,E0308
/// use tutti_clap::{NoteOn, NoteOnAddress};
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
    /// Creates a note-on at `address` with `velocity`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(address: NoteOnAddress, velocity: Velocity) -> Self {
        Self { address, velocity }
    }
}

/// A note ending: which notes, and how hard the key was released.
///
/// It is the payload of [`EventBody::NoteOff`].
///
/// # Examples
///
/// Release every note:
///
/// ```
/// use tutti_clap::{Event, EventBody, Note, NoteAddress};
/// use tutti_units::Velocity;
///
/// let off = Note::new(NoteAddress::default(), Velocity::new(0.0).unwrap());
/// let event = Event::new(EventBody::NoteOff(off));
/// assert!(matches!(event.body, EventBody::NoteOff(_)));
/// ```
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
    /// Creates a note-off at `address` with `velocity`.
    ///
    /// See the [type's example](Self#examples).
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

impl Expression {
    /// Returns `true` if the value is in the range `events.h` gives it.
    ///
    /// A volume is above 0 and at most 4; a tuning is at most 120 semitones either way. The other
    /// types carry only values in range. A `process` with one out of range is refused.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::Expression;
    /// use tutti_units::Semitones;
    ///
    /// assert!(Expression::Tuning(Semitones::new(120.0)).is_in_range());
    /// assert!(!Expression::Tuning(Semitones::new(121.0)).is_in_range());
    /// ```
    #[must_use]
    pub fn is_in_range(&self) -> bool {
        match *self {
            Self::Volume(volume) => volume.get() > 0.0 && volume.get() <= 4.0,
            Self::Tuning(tuning) => (-120.0..=120.0).contains(&tuning.get()),
            Self::Pan(_)
            | Self::Vibrato(_)
            | Self::Expression(_)
            | Self::Brightness(_)
            | Self::Pressure(_) => true,
        }
    }
}

/// A change to how one note sounds while it plays, such as its pitch or loudness.
///
/// # Examples
///
/// Bend every note up two semitones:
///
/// ```
/// use tutti_clap::{Expression, NoteAddress, NoteExpression};
/// use tutti_units::Semitones;
///
/// let bend = Expression::Tuning(Semitones::new(2.0));
/// assert!(bend.is_in_range());
/// let event = NoteExpression::new(NoteAddress::default(), bend);
/// assert_eq!(event.expression, bend);
/// ```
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
    /// Creates a change of `expression` on the notes `address` names.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(address: NoteAddress, expression: Expression) -> Self {
        Self {
            address,
            expression,
        }
    }
}

/// A change of one parameter to a new value.
///
/// A *parameter* is one setting of a plugin, such as a filter's cutoff. The value is the plain
/// value, in the parameter's own range (`clap_event_param_value`); a
/// [`ParamInfo`](crate::ParamInfo) says what that range is.
///
/// # Examples
///
/// Set parameter 3 to 0.25, first for every note and then for one key:
///
/// ```
/// use tutti_clap::{NoteAddress, ParamValue};
/// use tutti_midi1::channel_voice::NoteNumber;
/// use tutti_param::ParamId;
///
/// let value = ParamValue::new(ParamId::new(3), 0.25);
/// assert_eq!(value.address, NoteAddress::default());
///
/// let per_key = value
///     .with_address(NoteAddress::default().with_key(NoteNumber::new(60).unwrap()))
///     .with_cookie(None); // or the cookie of the parameter's `ParamInfo`
/// assert_eq!(per_key.value, 0.25);
/// ```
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
    /// Creates a change of parameter `param_id` to `value`, for every note and with no cookie.
    ///
    /// See the [type's example](Self#examples).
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

    /// Returns the event with the parameter's `cookie`, which a [`ParamInfo`](crate::ParamInfo)
    /// gave, if it gave one.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_cookie(mut self, cookie: Option<Cookie>) -> Self {
        self.cookie = cookie;
        self
    }

    /// Returns the event for the notes `address` names.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_address(mut self, address: NoteAddress) -> Self {
        self.address = address;
        self
    }
}

/// A temporary offset added to a parameter (*modulation*), leaving its value as set.
///
/// This is `clap_event_param_mod`.
///
/// # Examples
///
/// Push parameter 3 up by 0.1:
///
/// ```
/// use tutti_clap::{NoteAddress, ParamMod};
/// use tutti_param::ParamId;
///
/// let up = ParamMod::new(ParamId::new(3), 0.1)
///     .with_address(NoteAddress::default())
///     .with_cookie(None);
/// assert_eq!(up.amount, 0.1);
/// ```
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
    /// Creates a modulation of `amount` for parameter `param_id`, for every note and with no
    /// cookie.
    ///
    /// See the [type's example](Self#examples).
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

    /// Returns the event with the parameter's `cookie`, which a [`ParamInfo`](crate::ParamInfo)
    /// gave, if it gave one.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_cookie(mut self, cookie: Option<Cookie>) -> Self {
        self.cookie = cookie;
        self
    }

    /// Returns the event for the notes `address` names.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_address(mut self, address: NoteAddress) -> Self {
        self.address = address;
        self
    }
}

/// One number of a [`TimeSignature`]: a positive `u16` (`tsig_num`, `tsig_denom`), so no value the
/// header cannot carry, and no zero, is writable.
///
/// It is a `u16` because `clap_event_transport` declares both fields `uint16_t`; `tutti_vst3`'s is
/// an `i32` because VST3's `ProcessContext` declares `int32`.
///
/// # Examples
///
/// ```
/// use tutti_clap::SignatureNumber;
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
/// use tutti_clap::{SignatureNumber, TimeSignature};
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
    /// Creates the signature `numerator`/`denominator`.
    ///
    /// See the [type's example](Self#examples).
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
/// use tutti_clap::TempoIncrement;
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

/// The tempo of the transport (`HAS_TEMPO`): the tempo and its change per sample until the next
/// transport event.
///
/// # Examples
///
/// ```
/// use tutti_clap::{Tempo, TempoIncrement};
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
    /// Creates a tempo of `bpm` that does not change.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(bpm: Bpm) -> Self {
        Self {
            bpm,
            increment: TempoIncrement::ZERO,
        }
    }

    /// Returns the tempo with `increment` set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_increment(mut self, increment: TempoIncrement) -> Self {
        self.increment = increment;
        self
    }
}

/// The part of the song that repeats: its start and its end.
///
/// The two are points on a timeline, in [`Beat`]s or [`Seconds`], and the end is not before the
/// start.
///
/// # Examples
///
/// A loop over beats 4 to 12:
///
/// ```
/// use tutti_clap::LoopRange;
/// use tutti_units::Beat;
///
/// let cycle = LoopRange::new(Beat::new(4.0), Beat::new(12.0)).unwrap();
/// assert_eq!((cycle.start(), cycle.end()), (Beat::new(4.0), Beat::new(12.0)));
/// assert!(LoopRange::new(Beat::new(12.0), Beat::new(4.0)).is_none());
/// ```
///
/// # Specification
///
/// `events.h` gives no order, but a loop that ends before it starts is no range, so
/// [`new`](Self::new) refuses it, and a plugin's transport event that carries one is refused. An
/// empty loop (`start == end`), which hosts send as zeros, is a range. `tutti_vst3`'s `LoopRange`
/// has the same rule (`tutti_units::LoopRange` refuses an empty one, so it is not used).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopRange<T = Beat> {
    start: T,
    end: T,
}

impl<T: PartialOrd + Copy> LoopRange<T> {
    /// Creates the loop from `start` to `end`.
    ///
    /// Returns `None` if `end` is before `start`, or either is not a number. See the
    /// [type's example](Self#examples).
    #[must_use]
    pub fn new(start: T, end: T) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }

    /// Returns where the loop starts.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn start(self) -> T {
        self.start
    }

    /// Returns where the loop ends.
    ///
    /// See the [type's example](Self#examples).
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

/// Where the song is, counted in beats.
///
/// It has the song position, the start and number of the current bar, and the loop
/// (`HAS_BEATS_TIMELINE`).
///
/// # Examples
///
/// Beat 9.5, in bar 2 (counted from 0) which starts at beat 8:
///
/// ```
/// use tutti_clap::{BeatsTimeline, LoopRange};
/// use tutti_units::Beat;
///
/// let timeline = BeatsTimeline::new(Beat::new(9.5), Beat::new(8.0), 2)
///     .with_loop_range(LoopRange::new(Beat::new(4.0), Beat::new(12.0)).unwrap());
/// assert_eq!(timeline.bar_number, 2);
/// ```
///
/// # Specification
///
/// A position is a [`Beat`], which is a quarter note whatever the time signature. `events.h` says
/// only "position in beats" (`song_pos_beats`) and "start pos of the current bar" (`bar_start`),
/// and `fixedpoint.h` "beat time", and none gives a unit. A beat is read as a quarter note, as
/// VST3's `projectTimeMusic` (a `Beat` in `tutti_vst3` too) and clap-wrapper, which copies one to
/// the other, do.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BeatsTimeline {
    /// The song position (`song_pos_beats`).
    pub position: Beat,
    /// The start of the current bar (`bar_start`).
    pub bar_start: Beat,
    /// The number of the current bar, counted from 0 (`bar_number`). A host that does not know it
    /// sends 0.
    pub bar_number: i32,
    /// The loop (`loop_start_beats`, `loop_end_beats`), valid while the transport's `loop_active`
    /// is set: a transport sent with a range and without `loop_active` is refused, and a received
    /// one has a range only while the loop is active.
    pub loop_range: Option<LoopRange<Beat>>,
}

impl BeatsTimeline {
    /// Creates a timeline at `position`, in the bar that starts at `bar_start` and is numbered
    /// `bar_number`, with no loop.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(position: Beat, bar_start: Beat, bar_number: i32) -> Self {
        Self {
            position,
            bar_start,
            bar_number,
            loop_range: None,
        }
    }

    /// Returns the timeline with `loop_range` set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_loop_range(mut self, loop_range: LoopRange<Beat>) -> Self {
        self.loop_range = Some(loop_range);
        self
    }
}

/// Where the song is, counted in seconds.
///
/// It has the song position and the loop (`HAS_SECONDS_TIMELINE`).
///
/// # Examples
///
/// 2.5 seconds into the song, looping from second 1 to second 3:
///
/// ```
/// use tutti_clap::{LoopRange, SecondsTimeline};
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
    /// The loop (`loop_start_seconds`, `loop_end_seconds`), valid while the transport's
    /// `loop_active` is set, as [`BeatsTimeline::loop_range`].
    pub loop_range: Option<LoopRange<Seconds>>,
}

impl SecondsTimeline {
    /// Creates a timeline at `position` with no loop.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(position: Seconds) -> Self {
        Self {
            position,
            loop_range: None,
        }
    }

    /// Returns the timeline with `loop_range` set.
    ///
    /// See the [type's example](Self#examples).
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
    /// A loop range is set while `loop_active` is not: a plugin reads the range only while the loop
    /// is active (events.h), so it would be lost.
    #[error("a transport has a loop range while its loop is not active")]
    LoopRangeWhileInactive,
}

/// The play state of the song during a block: playing or not, tempo and position.
///
/// The *transport* is what a sequencer's play, stop and loop buttons control. Give it to
/// [`Process::transport`](crate::Process::transport). A field that is `None` is not valid, and the
/// plugin is told so by its flag (`HAS_TEMPO`, `HAS_BEATS_TIMELINE`, `HAS_SECONDS_TIMELINE`,
/// `HAS_TIME_SIGNATURE`).
///
/// # Examples
///
/// Playing at 120 beats per minute in 4/4, at beat 9.5:
///
/// ```
/// use tutti_clap::{BeatsTimeline, SignatureNumber, Tempo, TimeSignature, Transport};
/// use tutti_units::{Beat, Bpm};
///
/// let four = SignatureNumber::new(4).unwrap();
/// let transport = Transport::default()
///     .with_playing(true)
///     .with_recording(false)
///     .with_loop_active(false)
///     .with_within_pre_roll(false)
///     .with_tempo(Tempo::new(Bpm::new(120.0).unwrap()))
///     .with_time_signature(TimeSignature::new(four, four))
///     .with_beats(BeatsTimeline::new(Beat::new(9.5), Beat::new(8.0), 2));
/// assert!(transport.seconds.is_none());
/// ```
///
/// # Rounding
///
/// A position travels as CLAP's fixed point with 31 bits after the point
/// ([`BeatTime`](crate::BeatTime), [`SecTime`](crate::SecTime)).
///
/// - Sending rounds to the nearest `1 / 2^31` (exact for a multiple of it, which a position read
///   from a plugin always is). A position that is not finite, or does not fit an `i64` count (about
///   4.29 billion beats or seconds), is refused with [`TransportError::Time`].
/// - Receiving is exact for a count of at most 2^53. A transport event with a count past it is
///   refused (the plugin's `try_push` answers `false`), never rounded.
///
/// A plugin's event is also refused when a flagged tempo is not a positive finite number, a flagged
/// `tempo_inc` is not finite, a flagged time signature has a zero number, or a loop ends before it
/// starts. The fields of a flag that is not set are sent as 0 and ignored when received.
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
    /// Returns the transport with `playing` set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    /// Returns the transport with `recording` set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    /// Returns the transport with `loop_active` set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_loop_active(mut self, loop_active: bool) -> Self {
        self.loop_active = loop_active;
        self
    }

    /// Returns the transport with `within_pre_roll` set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_within_pre_roll(mut self, within_pre_roll: bool) -> Self {
        self.within_pre_roll = within_pre_roll;
        self
    }

    /// Returns the transport with the tempo set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_tempo(mut self, tempo: Tempo) -> Self {
        self.tempo = Some(tempo);
        self
    }

    /// Returns the transport with the time signature set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_time_signature(mut self, time_signature: TimeSignature) -> Self {
        self.time_signature = Some(time_signature);
        self
    }

    /// Returns the transport with the beats timeline set.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_beats(mut self, beats: BeatsTimeline) -> Self {
        self.beats = Some(beats);
        self
    }

    /// Returns the transport with the seconds timeline set.
    ///
    /// See [`SecondsTimeline`] for an example.
    #[must_use]
    pub const fn with_seconds(mut self, seconds: SecondsTimeline) -> Self {
        self.seconds = Some(seconds);
        self
    }
}

/// One MIDI 1.0 message, such as a note or a pedal move.
///
/// *MIDI* is the standard way instruments exchange such messages. This is `clap_event_midi`: one
/// whole message, `data[0]` a status byte, and the bytes past the message's length 0.
///
/// # Examples
///
/// A Program Change (switch to sound 7) on port 1:
///
/// ```
/// use tutti_clap::{Midi, PortIndex};
///
/// let port = PortIndex::new(1).unwrap();
/// let event = Midi::new(port, [0xC3, 7, 0]);
/// assert!(event.message().is_some());
/// ```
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
    /// Creates the event for the bytes `data` on note port `port_index`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(port_index: PortIndex, data: [u8; 3]) -> Self {
        Self { port_index, data }
    }
}

impl Midi {
    /// The event for a MIDI 1.0 message, padded with zeros, or `None` for a SysEx byte (a whole
    /// SysEx is a [`MidiSysex`]).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Midi, PortIndex};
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

    /// The message, read by its status byte's length; the bytes past it are ignored. `None` when
    /// `data[0]` is not a status byte that starts a message.
    #[must_use]
    pub fn message(&self) -> Option<Message> {
        tutti_midi1::data_format::parse_exact(&self.data)
    }
}

/// A System Exclusive message: a MIDI message of any length with a maker's own data.
///
/// The bytes are the whole message, `0xF0` first and `0xF7` last, borrowed from the caller or from
/// an [`OutEvents`](crate::OutEvents).
///
/// # Examples
///
/// ```
/// use tutti_clap::{MidiSysex, PortIndex};
///
/// let bytes = [0xF0, 0x7E, 0x7F, 0x06, 0x01, 0xF7]; // identity request
/// let event = MidiSysex::new(PortIndex::new(0).unwrap(), &bytes);
/// assert_eq!(event.buffer.len(), 6);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MidiSysex<'a> {
    /// The note port.
    pub port_index: PortIndex,
    /// The message, `F0 .. F7`.
    pub buffer: &'a [u8],
}

impl<'a> MidiSysex<'a> {
    /// Creates the event for the message `buffer`, `F0 .. F7`, on note port `port_index`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(port_index: PortIndex, buffer: &'a [u8]) -> Self {
        Self { port_index, buffer }
    }
}

/// One MIDI 2.0 message, as a Universal MIDI Packet (UMP) of up to four words.
///
/// This is `clap_event_midi2`.
///
/// # Examples
///
/// A note-on in the MIDI 1.0 form of a UMP (one word), for key 60:
///
/// ```
/// use tutti_clap::{Midi2, PortIndex};
///
/// let port = PortIndex::new(0).unwrap();
/// let event = Midi2::new(port, [0x2090_3C7F, 0, 0, 0]);
/// let ump = event.ump().expect("the words past the packet's size are zero");
/// assert_eq!(Midi2::from_ump(port, ump), event);
/// ```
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
    /// Creates the event for the packet words `data` on note port `port_index`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(port_index: PortIndex, data: [u32; 4]) -> Self {
        Self { port_index, data }
    }
}

impl Midi2 {
    /// Creates the event for a UMP.
    ///
    /// See the [type's example](Self#examples).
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

/// An event this crate has no type for: its ids and its bytes.
///
/// CLAP groups events into *spaces*, so that others can add their own. A raw event is one of
/// another space, or of a type this crate does not decode: its header's ids and the bytes after the
/// header.
///
/// # Specification
///
/// A host sends core-space (`space_id == 0`) events as the typed [`EventBody`] variants, never as
/// raw ones: [`new`](Self::new) refuses that space, so a raw event cannot carry a pointer the
/// binding does not own (a parameter cookie). Core-space events a plugin sends that this crate does
/// not decode come back as `RawEvent`s, and cannot be sent again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RawEvent<'a> {
    space_id: u16,
    type_id: u16,
    payload: &'a [u8],
}

impl<'a> RawEvent<'a> {
    /// Creates a raw event of `space_id` and `type_id`.
    ///
    /// Returns `None` for the core space (`space_id == 0`) and for spaces 1 and 2, which the draft
    /// extensions own (with or without the `unstable-drafts` feature).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::RawEvent;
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

    /// Returns the event space.
    #[must_use]
    pub fn space_id(&self) -> u16 {
        self.space_id
    }

    /// Returns the type within the space.
    #[must_use]
    pub fn type_id(&self) -> u16 {
        self.type_id
    }

    /// Returns the bytes after the event header.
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
    /// A draft trigger (`clap.triggers/1`), in [`EVENT_SPACE_TRIGGERS`].
    #[cfg(feature = "unstable-drafts")]
    Trigger(crate::ext::triggers::TriggerEvent),
    /// A draft tuning change (`clap.tuning/2`), in [`EVENT_SPACE_TUNING`].
    #[cfg(feature = "unstable-drafts")]
    Tuning(crate::ext::tuning::TuningEvent),
    /// Another event space, or a type this crate does not decode.
    Raw(RawEvent<'a>),
}

/// One thing to tell a plugin, or one thing it told you: a note, a parameter change, a MIDI
/// message.
///
/// The *body* says what it is and the flags add detail. An event has no time of its own: it travels
/// as [`Timed<Event>`](tutti_events::Timed), whose offset is its frame within the block.
///
/// # Examples
///
/// A live parameter change at frame 10 of a block:
///
/// ```
/// use tutti_clap::{Event, EventBody, EventFlags, ParamValue};
/// use tutti_clap::tutti_events::Timed;
/// use tutti_clap::tutti_units::Samples;
/// use tutti_clap::tutti_param::ParamId;
///
/// let body = EventBody::ParamValue(ParamValue::new(ParamId::new(3), 0.25));
/// let event = Event::new(body).with_flags(EventFlags::IS_LIVE);
/// let timed = Timed::new(Samples::new(10), event);
/// assert_eq!(timed.value.flags, EventFlags::IS_LIVE);
/// ```
///
/// # A block's events
///
/// The input events of a block are a slice of [`Timed<Event>`](tutti_events::Timed) that
/// `tutti_events::Events::new(&items, frames)` checks is sorted and inside the block. Pass it with
/// [`Process::in_events`](crate::Process::in_events). What the plugin sends back is read with
/// [`OutEvents::iter`](crate::OutEvents::iter). Events are typed (`NoteOn`, `ParamValue`, `Midi`,
/// ...); an event of a space the crate does not know is a [`RawEvent`]. Ranges CLAP states (a
/// velocity, a pan, a note id) are range-checked types: building one outside its range is not
/// possible.
///
/// ```
/// use tutti_clap::{Event, EventBody, ParamValue};
/// use tutti_clap::tutti_events::{Events, Timed};
/// use tutti_clap::tutti_units::Samples;
/// use tutti_clap::tutti_param::ParamId;
///
/// let items = [Timed::new(
///     Samples::new(0),
///     Event::from(ParamValue::new(ParamId::new(3), 0.25)),
/// )];
/// let events = Events::new(&items, Samples::new(32))?;
/// assert_eq!(events.len(), 1);
/// # Ok::<(), tutti_clap::tutti_events::EventsError>(())
/// ```
///
/// An event's header time is the offset of the [`Timed`](tutti_events::Timed) it travels in, so an
/// `Event` is only its flags and its body.
///
/// # Building a block's events without allocating
///
/// The audio thread must not allocate, so a block's list is not a `Vec` made per block. Allocate
/// one list with the thread, with room for the most events a block takes (the same number the
/// activation reserved in its [`EventCapacity`]), and reuse it: `clear` keeps the room, and pushing
/// below it allocates nothing. The main thread reaches the audio thread through a bounded queue
/// that was allocated before the first block: any wait-free or lock-free queue that never allocates
/// when it pushes or pops (a bounded `std::sync::mpsc::sync_channel` as below; an SPSC ring such as
/// `rtrb` is the usual choice in production). A full queue refuses the push and gives the change
/// back: the main thread retries or counts it, and never waits.
///
/// ```
/// use std::sync::mpsc::{self, Receiver};
/// use tutti_clap::{Event, EventBody, ParamValue};
/// use tutti_clap::tutti_events::{Events, EventsError, Timed};
/// use tutti_clap::tutti_units::Samples;
/// use tutti_clap::tutti_param::ParamId;
///
/// /// What the main thread sends: a change and the frame of the block it should land on, in time order.
/// struct Change {
///     frame: usize,
///     id: ParamId,
///     value: f64,
/// }
///
/// /// Fills `items` (allocated once, with its capacity) from the queue, without allocating.
/// fn fill(items: &mut Vec<Timed<Event<'static>>>, queue: &Receiver<Change>, frames: usize) {
///     items.clear();
///     while items.len() < items.capacity() {
///         let Ok(change) = queue.try_recv() else { break };
///         // Past the block's end the change lands on its last frame; a later change never sorts before it.
///         let at = Samples::new(change.frame.min(frames - 1));
///         items.push(Timed::new(
///             at,
///             Event::from(ParamValue::new(change.id, change.value)),
///         ));
///     }
/// }
///
/// # fn main() -> Result<(), EventsError> {
/// let (to_audio, queue) = mpsc::sync_channel(64); // allocated here, on the main thread
/// let mut items = Vec::with_capacity(16); // allocated with the audio thread
///
/// // Main thread: `try_send` never waits; a full queue gives the change back.
/// let change = Change { frame: 10, id: ParamId::new(3), value: 0.25 };
/// assert!(to_audio.try_send(change).is_ok());
///
/// // Audio thread, each block:
/// fill(&mut items, &queue, 64);
/// let events = Events::new(&items, Samples::new(64))?;
/// assert_eq!(events.len(), 1);
/// // ... `Process::<f32>::new(frames).in_events(events)`
/// # Ok(())
/// # }
/// ```
///
/// [`examples/clap_realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/clap_realtime_host.rs)
/// runs this beside a real audio thread.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Event<'a> {
    /// The event's flags.
    pub flags: EventFlags,
    /// What it is.
    pub body: EventBody<'a>,
}

impl<'a> Event<'a> {
    /// Creates an event with no flags.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(body: EventBody<'a>) -> Self {
        Self {
            flags: EventFlags::empty(),
            body,
        }
    }

    /// Returns the event with `flags`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_flags(mut self, flags: EventFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// An event with no flags. A payload that only one kind of event carries converts to that event,
/// as it does to its [`EventBody`].
///
/// ```
/// use tutti_clap::{Event, EventBody, ParamValue};
/// use tutti_param::ParamId;
///
/// let value = ParamValue::new(ParamId::new(1), 0.5);
/// let event = Event::from(value);
/// assert_eq!(event, Event::new(EventBody::ParamValue(value)));
/// ```
impl<'a> From<EventBody<'a>> for Event<'a> {
    fn from(body: EventBody<'a>) -> Self {
        Self::new(body)
    }
}

impl<'a> From<NoteOn> for EventBody<'a> {
    fn from(value: NoteOn) -> Self {
        Self::NoteOn(value)
    }
}

impl<'a> From<NoteOn> for Event<'a> {
    fn from(value: NoteOn) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<NoteExpression> for EventBody<'a> {
    fn from(value: NoteExpression) -> Self {
        Self::NoteExpression(value)
    }
}

impl<'a> From<NoteExpression> for Event<'a> {
    fn from(value: NoteExpression) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<ParamValue> for EventBody<'a> {
    fn from(value: ParamValue) -> Self {
        Self::ParamValue(value)
    }
}

impl<'a> From<ParamValue> for Event<'a> {
    fn from(value: ParamValue) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<ParamMod> for EventBody<'a> {
    fn from(value: ParamMod) -> Self {
        Self::ParamMod(value)
    }
}

impl<'a> From<ParamMod> for Event<'a> {
    fn from(value: ParamMod) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<Transport> for EventBody<'a> {
    fn from(value: Transport) -> Self {
        Self::Transport(value)
    }
}

impl<'a> From<Transport> for Event<'a> {
    fn from(value: Transport) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<Midi> for EventBody<'a> {
    fn from(value: Midi) -> Self {
        Self::Midi(value)
    }
}

impl<'a> From<Midi> for Event<'a> {
    fn from(value: Midi) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<MidiSysex<'a>> for EventBody<'a> {
    fn from(value: MidiSysex<'a>) -> Self {
        Self::MidiSysex(value)
    }
}

impl<'a> From<MidiSysex<'a>> for Event<'a> {
    fn from(value: MidiSysex<'a>) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<Midi2> for EventBody<'a> {
    fn from(value: Midi2) -> Self {
        Self::Midi2(value)
    }
}

impl<'a> From<Midi2> for Event<'a> {
    fn from(value: Midi2) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<RawEvent<'a>> for EventBody<'a> {
    fn from(value: RawEvent<'a>) -> Self {
        Self::Raw(value)
    }
}

impl<'a> From<RawEvent<'a>> for Event<'a> {
    fn from(value: RawEvent<'a>) -> Self {
        Self::new(value.into())
    }
}

#[cfg(feature = "unstable-drafts")]
impl<'a> From<crate::ext::triggers::TriggerEvent> for EventBody<'a> {
    fn from(value: crate::ext::triggers::TriggerEvent) -> Self {
        Self::Trigger(value)
    }
}

#[cfg(feature = "unstable-drafts")]
impl<'a> From<crate::ext::triggers::TriggerEvent> for Event<'a> {
    fn from(value: crate::ext::triggers::TriggerEvent) -> Self {
        Self::new(value.into())
    }
}

#[cfg(feature = "unstable-drafts")]
impl<'a> From<crate::ext::tuning::TuningEvent> for EventBody<'a> {
    fn from(value: crate::ext::tuning::TuningEvent) -> Self {
        Self::Tuning(value)
    }
}

#[cfg(feature = "unstable-drafts")]
impl<'a> From<crate::ext::tuning::TuningEvent> for Event<'a> {
    fn from(value: crate::ext::tuning::TuningEvent) -> Self {
        Self::new(value.into())
    }
}

/// How many events one `process` call may take, fixed when the plugin is activated.
///
/// The memory for them is reserved at [`activate`](crate::Plugin::activate), so that the audio
/// thread allocates nothing.
///
/// # Examples
///
/// Room for 64 events and 4 KiB of raw payloads; the default is 2048 events and 64 KiB:
///
/// ```
/// use tutti_clap::EventCapacity;
///
/// let small = EventCapacity::new(64, 4096);
/// assert_eq!((small.count, small.raw_bytes), (64, 4096));
/// assert_eq!(EventCapacity::default(), EventCapacity::new(2048, 64 * 1024));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EventCapacity {
    /// The most input events one `process` takes.
    pub count: usize,
    /// The most payload bytes the raw events of one `process` hold in all.
    pub raw_bytes: usize,
}

impl EventCapacity {
    /// Creates a capacity of `count` input events and `raw_bytes` bytes of raw event payloads in
    /// one `process`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(count: usize, raw_bytes: usize) -> Self {
        Self { count, raw_bytes }
    }
}

impl Default for EventCapacity {
    /// 2048 events and 64 KiB of raw event payloads.
    fn default() -> Self {
        Self::new(2048, 64 * 1024)
    }
}

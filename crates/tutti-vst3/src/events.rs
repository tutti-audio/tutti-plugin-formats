mod transport;

pub use transport::{
    ChordMask, ContextRequirements, FrameRate, LoopRange, SignatureNumber, Smpte, TimeSignature,
    Transport, TransportChord,
};

use std::fmt;

use crate::param_changes::ChangeCapacity;
use bitflags::bitflags;
use tutti_midi1::channel_voice::{Message, NoteNumber};
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7, U14};
use tutti_units::{
    Amplitude, Beat, Normalized, RoundFrom, Samples, Semitones, TryRoundFrom, Unit, Velocity,
};

/// A channel of an event bus, on which notes are sent.
///
/// An *event* is something that happens at a moment, such as a note starting. An event bus may have
/// more than the 16 channels MIDI has, so the channel is a plain `u16`.
///
/// # Examples
///
/// ```
/// use tutti_vst3::BusChannel;
///
/// let third = BusChannel::new(2);
/// assert_eq!(third.get(), 2);
/// assert_eq!(third.to_string(), "channel 2");
/// assert!(third.midi().is_some());
/// // Channel 16 has no MIDI channel: they are counted from 0 to 15.
/// assert!(BusChannel::new(16).midi().is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct BusChannel(u16);

impl fmt::Display for BusChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "channel {}", self.0)
    }
}

impl BusChannel {
    /// Creates channel `n` of a bus.
    ///
    /// Every `u16` is a channel. Whether the bus has it is checked at
    /// [`process`](crate::Processing::process). See [`BusChannel`] for an example.
    #[must_use]
    pub const fn new(n: u16) -> Self {
        Self(n)
    }

    /// Returns the channel number.
    ///
    /// See [`BusChannel`] for an example.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }

    /// Returns the channel as a MIDI channel, or `None` for a channel of 16 or more.
    ///
    /// See [`BusChannel`] for an example.
    #[must_use]
    pub fn midi(self) -> Option<MidiChannel> {
        u8::try_from(self.0).ok().and_then(MidiChannel::new)
    }
}

/// A note's id, by which a plugin refers to one sounding note (`NoteId`).
///
/// `-1` means no id, and is refused. The range `-10000..=-1000` is the plugin's own: an event the
/// plugin writes may use it, an event the host sends may not.
///
/// # Examples
///
/// ```
/// use tutti_vst3::NoteId;
///
/// assert!(NoteId::new(-1).is_none());
/// assert!(!NoteId::new(7).ok_or("id")?.is_plugin_range());
/// assert!(NoteId::new(-5000).ok_or("id")?.is_plugin_range());
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(what = "any number but -1, which is no id", valid = |raw| raw != -1))]
#[unit(Serde(feature = "serde"))]
pub struct NoteId(i32);

impl fmt::Display for NoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl NoteId {
    /// Returns `true` if the id is in the range the plugin keeps for itself, `-10000..=-1000`.
    ///
    /// See [`NoteId`] for an example.
    #[must_use]
    pub const fn is_plugin_range(self) -> bool {
        self.0 >= -10000 && self.0 <= -1000
    }
}

pub(crate) fn note_id_raw(id: Option<NoteId>) -> i32 {
    id.map_or(-1, NoteId::get)
}

/// Which note expression a value is for (`NoteExpressionTypeID`).
///
/// A *note expression* changes one sounding note, such as its loudness or pitch, without touching
/// the others. `kInvalidTypeID` is not a value of this type.
///
/// # Examples
///
/// ```
/// use tutti_vst3::NoteExpressionTypeId;
///
/// assert!(!NoteExpressionTypeId::VOLUME.is_custom());
/// assert!(NoteExpressionTypeId::new(100_000).ok_or("id")?.is_custom());
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(min = 0, max = 4294967294))]
#[unit(Serde(feature = "serde"))]
pub struct NoteExpressionTypeId(u32);

impl fmt::Display for NoteExpressionTypeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl NoteExpressionTypeId {
    /// Returns `true` if the plugin made the id up, rather than it being one of the SDK's types.
    ///
    /// That is the range `kCustomStart` to `kCustomEnd`, 100000 to 200000. See
    /// [`NoteExpressionTypeId`] for an example.
    #[must_use]
    pub const fn is_custom(self) -> bool {
        self.0 >= 100_000 && self.0 <= 200_000
    }

    /// Volume (`kVolumeTypeID`).
    pub const VOLUME: Self = Self(0);
    /// Pan (`kPanTypeID`).
    pub const PAN: Self = Self(1);
    /// Tuning (`kTuningTypeID`).
    pub const TUNING: Self = Self(2);
    /// Vibrato (`kVibratoTypeID`).
    pub const VIBRATO: Self = Self(3);
    /// Expression (`kExpressionTypeID`).
    pub const EXPRESSION: Self = Self(4);
    /// Brightness (`kBrightnessTypeID`).
    pub const BRIGHTNESS: Self = Self(5);
    /// Text (`kTextTypeID`).
    pub const TEXT: Self = Self(6);
    /// Phoneme (`kPhonemeTypeID`).
    pub const PHONEME: Self = Self(7);
}

bitflags! {
    /// Properties of an event (`Event::flags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct EventFlags: u16 {
        /// The event is live input (`kIsLive`).
        const IS_LIVE = 1;
        /// Reserved for the plugin's own use (`kUserReserved1`).
        const USER_RESERVED_1 = 1 << 14;
        /// Reserved for the plugin's own use (`kUserReserved2`).
        const USER_RESERVED_2 = 1 << 15;
    }
}

/// How far a note is detuned, in cents (hundredths of a semitone).
///
/// `1.0` is one cent up and `-1.0` one cent down. Any finite number a 32-bit float can hold is
/// accepted, since `ivstevents.h` gives no range.
///
/// # Examples
///
/// ```
/// use tutti_vst3::Tuning;
///
/// assert_eq!(Tuning::new(-50.0).ok_or("tuning")?.to_string(), "-50 cents");
/// assert!(Tuning::new(f64::INFINITY).is_none());
/// assert_eq!(Tuning::ZERO.get(), 0.0);
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Unit)]
#[unit(range(what = "finite and within a 32-bit float", valid = |raw| raw.is_finite() && raw.abs() <= f32::MAX as f64))]
#[unit(Serde(feature = "serde"))]
pub struct Tuning(f64);

impl Tuning {
    /// No tuning.
    pub const ZERO: Self = Self(0.0);
}

impl fmt::Display for Tuning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} cents", self.0)
    }
}

/// A note starts (`NoteOnEvent`).
///
/// *Velocity* is how hard the key was struck.
///
/// # Examples
///
/// Middle C starting, then easing, then ending:
///
/// ```
/// use tutti_vst3::{BusChannel, NoteId, NoteOff, NoteOn, PolyPressure, Tuning};
/// use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
/// use tutti_vst3::tutti_units::{Normalized, Samples, Velocity};
///
/// let channel = BusChannel::new(0);
/// let middle_c = NoteNumber::new(60).ok_or("note")?;
/// let id = NoteId::new(1).ok_or("id")?;
/// let cents = Tuning::new(5.0).ok_or("tuning")?;
///
/// let on = NoteOn::new(channel, middle_c, Velocity::new(0.8).ok_or("velocity")?)
///     .with_note_id(id)
///     .with_tuning(cents)
///     .with_length(Samples::new(48_000));
/// assert_eq!(on.note_id, Some(id));
/// assert_eq!(on.length, Samples::new(48_000));
///
/// let pressure = PolyPressure::new(channel, middle_c, Normalized::new(0.5).ok_or("pressure")?)
///     .with_note_id(id);
/// assert_eq!(pressure.note_id, on.note_id);
///
/// let off = NoteOff::new(channel, middle_c, Velocity::new(0.0).ok_or("velocity")?)
///     .with_note_id(id)
///     .with_tuning(cents);
/// assert_eq!(off.tuning, on.tuning);
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteOn {
    /// The channel of the event bus.
    pub channel: BusChannel,
    /// The pitch, as a MIDI note number.
    pub pitch: NoteNumber,
    /// The tuning (`1.0` is one cent up).
    pub tuning: Tuning,
    /// The velocity.
    pub velocity: Velocity,
    /// The note's length in samples, `0` when unknown. A length above `i32::MAX` is refused at
    /// `process`.
    pub length: Samples,
    /// The id the note-off and the expressions name.
    pub note_id: Option<NoteId>,
}

impl NoteOn {
    /// Creates a note start with no tuning, an unknown length and no id.
    ///
    /// See [`NoteOn`] for an example.
    #[must_use]
    pub const fn new(channel: BusChannel, pitch: NoteNumber, velocity: Velocity) -> Self {
        Self {
            channel,
            pitch,
            tuning: Tuning::ZERO,
            velocity,
            length: Samples::ZERO,
            note_id: None,
        }
    }

    /// Sets the note's id. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn with_note_id(mut self, id: NoteId) -> Self {
        self.note_id = Some(id);
        self
    }

    /// Sets the note's tuning. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn with_tuning(mut self, tuning: Tuning) -> Self {
        self.tuning = tuning;
        self
    }

    /// Sets the note's length in samples. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn with_length(mut self, length: Samples) -> Self {
        self.length = length;
        self
    }
}

/// A note ends (`NoteOffEvent`). See [`NoteOn`] for an example.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteOff {
    /// The channel of the event bus.
    pub channel: BusChannel,
    /// The pitch, as a MIDI note number.
    pub pitch: NoteNumber,
    /// The release velocity.
    pub velocity: Velocity,
    /// The id of the note the event ends.
    pub note_id: Option<NoteId>,
    /// The tuning.
    pub tuning: Tuning,
}

impl NoteOff {
    /// Creates a note end at the release velocity `velocity`. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn new(channel: BusChannel, pitch: NoteNumber, velocity: Velocity) -> Self {
        Self {
            channel,
            pitch,
            velocity,
            note_id: None,
            tuning: Tuning::ZERO,
        }
    }

    /// Sets the tuning. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn with_tuning(mut self, tuning: Tuning) -> Self {
        self.tuning = tuning;
        self
    }

    /// Sets the id of the note that ends. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn with_note_id(mut self, id: NoteId) -> Self {
        self.note_id = Some(id);
        self
    }
}

/// How hard one pressed key is pushed (`PolyPressureEvent`). See [`NoteOn`] for an example.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PolyPressure {
    /// The channel of the event bus.
    pub channel: BusChannel,
    /// The pitch, as a MIDI note number.
    pub pitch: NoteNumber,
    /// The pressure.
    pub pressure: Normalized,
    /// The id of the note.
    pub note_id: Option<NoteId>,
}

impl PolyPressure {
    /// Creates a pressure event for a note. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn new(channel: BusChannel, pitch: NoteNumber, pressure: Normalized) -> Self {
        Self {
            channel,
            pitch,
            pressure,
            note_id: None,
        }
    }

    /// Sets the id of the note. See [`NoteOn`] for an example.
    #[must_use]
    pub const fn with_note_id(mut self, id: NoteId) -> Self {
        self.note_id = Some(id);
        self
    }
}

/// What a data event carries (`DataEvent::DataTypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DataKind {
    /// A MIDI system exclusive message (`kMidiSysEx`).
    SysEx,
    /// A kind this binding does not know; the raw number.
    Other(u32),
}

/// A change to one note, such as its loudness or pitch (`NoteExpressionValueEvent`).
///
/// The value is normalized, from 0 to 1. What it means depends on which expression it is. The
/// constructors [`volume`](Self::volume), [`pan`](Self::pan) and [`tuning`](Self::tuning) take a
/// value in the expression's own scale.
///
/// # Examples
///
/// Making one note louder and panning it:
///
/// ```
/// use tutti_vst3::{ExpressionPan, ExpressionTuning, ExpressionVolume};
/// use tutti_vst3::{NoteExpression, NoteExpressionTypeId, NoteId};
/// use tutti_vst3::tutti_units::Normalized;
///
/// let note = NoteId::new(1);
/// let volume = ExpressionVolume::new(0.25).ok_or("volume")?; // 0 dB
/// let pan = ExpressionPan::new(1.0).ok_or("pan")?; // hard right
/// let tuning = ExpressionTuning::new(0.5).ok_or("tuning")?; // no change
///
/// let louder = NoteExpression::volume(note, volume);
/// assert_eq!(louder.type_id, NoteExpressionTypeId::VOLUME);
/// assert_eq!(louder.volume_value(), Some(volume));
/// assert_eq!(louder.pan_value(), None);
/// assert_eq!(NoteExpression::pan(note, pan).pan_value(), Some(pan));
/// assert_eq!(NoteExpression::tuning(note, tuning).tuning_value(), Some(tuning));
///
/// // These three have no scale in the header: the value passes as it is.
/// let half = Normalized::new(0.5).ok_or("value")?;
/// assert_eq!(NoteExpression::vibrato(note, half).value, half);
/// assert_eq!(NoteExpression::expression(note, half).type_id, NoteExpressionTypeId::EXPRESSION);
/// assert_eq!(NoteExpression::brightness(note, half).type_id, NoteExpressionTypeId::BRIGHTNESS);
///
/// let raw = NoteExpression::new(NoteExpressionTypeId::VIBRATO, note, half);
/// assert_eq!(raw, NoteExpression::vibrato(note, half));
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteExpression {
    /// Which expression.
    pub type_id: NoteExpressionTypeId,
    /// The note it applies to.
    pub note: Option<NoteId>,
    /// The value, normalized.
    pub value: Normalized,
}

impl NoteExpression {
    /// Creates a value of expression `type_id` for a note. See [`NoteExpression`] for an example.
    #[must_use]
    pub const fn new(
        type_id: NoteExpressionTypeId,
        note: Option<NoteId>,
        value: Normalized,
    ) -> Self {
        Self {
            type_id,
            note,
            value,
        }
    }

    /// Creates a volume expression for a note. See [`NoteExpression`] for an example.
    #[must_use]
    pub const fn volume(note: Option<NoteId>, value: ExpressionVolume) -> Self {
        Self::new(NoteExpressionTypeId::VOLUME, note, value.normalized())
    }

    /// Creates a pan (left to right) expression for a note. See [`NoteExpression`] for an example.
    #[must_use]
    pub const fn pan(note: Option<NoteId>, value: ExpressionPan) -> Self {
        Self::new(NoteExpressionTypeId::PAN, note, value.normalized())
    }

    /// Creates a tuning expression for a note. See [`NoteExpression`] for an example.
    #[must_use]
    pub const fn tuning(note: Option<NoteId>, value: ExpressionTuning) -> Self {
        Self::new(NoteExpressionTypeId::TUNING, note, value.normalized())
    }

    /// Creates a vibrato expression for a note.
    ///
    /// The header gives it no scale, so the value is passed as it is. See [`NoteExpression`] for an
    /// example.
    #[must_use]
    pub const fn vibrato(note: Option<NoteId>, value: Normalized) -> Self {
        Self::new(NoteExpressionTypeId::VIBRATO, note, value)
    }

    /// Creates an "expression" expression for a note.
    ///
    /// The header gives it no scale, so the value is passed as it is. See [`NoteExpression`] for an
    /// example.
    #[must_use]
    pub const fn expression(note: Option<NoteId>, value: Normalized) -> Self {
        Self::new(NoteExpressionTypeId::EXPRESSION, note, value)
    }

    /// Creates a brightness expression for a note.
    ///
    /// The header gives it no scale, so the value is passed as it is. See [`NoteExpression`] for an
    /// example.
    #[must_use]
    pub const fn brightness(note: Option<NoteId>, value: Normalized) -> Self {
        Self::new(NoteExpressionTypeId::BRIGHTNESS, note, value)
    }

    /// Returns the volume, if this is a volume expression.
    #[must_use]
    pub fn volume_value(&self) -> Option<ExpressionVolume> {
        (self.type_id == NoteExpressionTypeId::VOLUME)
            .then(|| ExpressionVolume::from_normalized(self.value))
    }

    /// Returns the pan, if this is a pan expression.
    #[must_use]
    pub fn pan_value(&self) -> Option<ExpressionPan> {
        (self.type_id == NoteExpressionTypeId::PAN)
            .then(|| ExpressionPan::from_normalized(self.value))
    }

    /// Returns the tuning, if this is a tuning expression.
    #[must_use]
    pub fn tuning_value(&self) -> Option<ExpressionTuning> {
        (self.type_id == NoteExpressionTypeId::TUNING)
            .then(|| ExpressionTuning::from_normalized(self.value))
    }
}

/// A volume note expression as the wire carries it (`kVolumeTypeID`): `0` is silence, `0.25` is 0
/// dB and `1` is +12 dB, `plain = 20 * log10(4 * norm)` (`ivstnoteexpression.h`).
///
/// It converts to and from [`Amplitude`] (`norm = amplitude / 4`); an amplitude above 4 (+12 dB)
/// does not fit and is refused, never clamped.
///
/// # Examples
///
/// ```
/// use tutti_units::{Amplitude, TryRoundFrom};
/// use tutti_vst3::ExpressionVolume;
///
/// let unity = ExpressionVolume::try_round_from(Amplitude::new(1.0).unwrap()).unwrap();
/// assert_eq!(unity.get(), 0.25);
/// assert!(ExpressionVolume::try_round_from(Amplitude::new(4.5).unwrap()).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Unit)]
#[unit(range(min = 0.0, max = 1.0, neutral = 0.25))]
#[unit(Serde(feature = "serde"))]
pub struct ExpressionVolume(f64);

/// A pan note expression as the wire carries it (`kPanTypeID`): `0` left, `0.5` centre, `1` right.
///
/// It converts to and from [`tutti_units::Pan`] (`-1..=1`) with [`RoundFrom`]:
/// `norm = (pan + 1) / 2`.
///
/// # Examples
///
/// ```
/// use tutti_units::{Pan, RoundFrom};
/// use tutti_vst3::ExpressionPan;
///
/// assert_eq!(ExpressionPan::round_from(Pan::LEFT).get(), 0.0);
/// assert_eq!(ExpressionPan::round_from(Pan::default()).get(), 0.5);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Unit)]
#[unit(range(min = 0.0, max = 1.0, neutral = 0.5))]
#[unit(Serde(feature = "serde"))]
pub struct ExpressionPan(f64);

/// A tuning note expression as the wire carries it (`kTuningTypeID`): `0` is 120 semitones down,
/// `0.5` none and `1` is 120 semitones up, `plain = 240 * (norm - 0.5)`.
///
/// It converts to and from [`Semitones`] (`norm = (semitones + 120) / 240`); a value beyond ±120
/// semitones, or NaN, does not fit and is refused, never clamped.
///
/// # Examples
///
/// ```
/// use tutti_units::{Semitones, TryRoundFrom};
/// use tutti_vst3::ExpressionTuning;
///
/// let octave = ExpressionTuning::try_round_from(Semitones::new(12.0)).unwrap();
/// assert_eq!(octave.get(), 0.55);
/// assert!(ExpressionTuning::try_round_from(Semitones::new(121.0)).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Unit)]
#[unit(range(min = 0.0, max = 1.0, neutral = 0.5))]
#[unit(Serde(feature = "serde"))]
pub struct ExpressionTuning(f64);

/// A value that does not fit the note expression it was converted for.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[error("{value} does not fit a {expression} note expression, whose range ends at {limit}")]
pub struct ExpressionOutOfRange {
    /// Which expression.
    pub expression: NoteExpressionTypeId,
    /// The value that was given, in the unit it was given in.
    pub value: f64,
    /// The largest magnitude the expression carries, in that unit.
    pub limit: f64,
}

impl ExpressionVolume {
    const fn normalized(self) -> Normalized {
        match Normalized::new(self.0) {
            Some(n) => n,
            None => unreachable!(),
        }
    }

    fn from_normalized(n: Normalized) -> Self {
        Self::clamped(n.get())
    }
}

impl ExpressionPan {
    const fn normalized(self) -> Normalized {
        match Normalized::new(self.0) {
            Some(n) => n,
            None => unreachable!(),
        }
    }

    fn from_normalized(n: Normalized) -> Self {
        Self::clamped(n.get())
    }
}

impl ExpressionTuning {
    const fn normalized(self) -> Normalized {
        match Normalized::new(self.0) {
            Some(n) => n,
            None => unreachable!(),
        }
    }

    fn from_normalized(n: Normalized) -> Self {
        Self::clamped(n.get())
    }
}

impl TryRoundFrom<Amplitude> for ExpressionVolume {
    type Error = ExpressionOutOfRange;

    fn try_round_from(value: Amplitude) -> Result<Self, ExpressionOutOfRange> {
        Self::new(value.get() / 4.0).ok_or(ExpressionOutOfRange {
            expression: NoteExpressionTypeId::VOLUME,
            value: value.get(),
            limit: 4.0,
        })
    }
}

impl RoundFrom<ExpressionVolume> for Amplitude {
    fn round_from(value: ExpressionVolume) -> Self {
        Amplitude::clamped(value.get() * 4.0)
    }
}

impl RoundFrom<tutti_units::Pan> for ExpressionPan {
    fn round_from(value: tutti_units::Pan) -> Self {
        Self::clamped((value.get() + 1.0) / 2.0)
    }
}

impl RoundFrom<ExpressionPan> for tutti_units::Pan {
    fn round_from(value: ExpressionPan) -> Self {
        tutti_units::Pan::clamped(value.get() * 2.0 - 1.0)
    }
}

impl TryRoundFrom<Semitones> for ExpressionTuning {
    type Error = ExpressionOutOfRange;

    fn try_round_from(value: Semitones) -> Result<Self, ExpressionOutOfRange> {
        Self::new((value.get() + 120.0) / 240.0).ok_or(ExpressionOutOfRange {
            expression: NoteExpressionTypeId::TUNING,
            value: value.get(),
            limit: 120.0,
        })
    }
}

impl RoundFrom<ExpressionTuning> for Semitones {
    fn round_from(value: ExpressionTuning) -> Self {
        Semitones::new(value.get() * 240.0 - 120.0)
    }
}

/// A chord the host is playing (`ChordEvent`).
///
/// This is an event in a block. The transport's chord is [`TransportChord`].
///
/// # Examples
///
/// C major with E in the bass:
///
/// ```
/// use tutti_vst3::ChordEvent;
/// use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
///
/// let (c, e) = (NoteNumber::new(60).ok_or("c")?, NoteNumber::new(52).ok_or("e")?);
/// // Bit 0 is the root; C, E and G are 0, 4 and 7 semitones above it.
/// let chord = ChordEvent::new(c, e, 0b1001_0001, "C/E");
/// assert_eq!(chord.bass, e);
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChordEvent<'a> {
    /// The chord's root note.
    pub root: NoteNumber,
    /// The bass note.
    pub bass: NoteNumber,
    /// The notes of the chord: bit 0 is the root.
    pub mask: u16,
    /// The chord's name.
    pub name: &'a str,
}

impl<'a> ChordEvent<'a> {
    /// Creates a chord. See [`ChordEvent`] for an example.
    #[must_use]
    pub const fn new(root: NoteNumber, bass: NoteNumber, mask: u16, name: &'a str) -> Self {
        Self {
            root,
            bass,
            mask,
            name,
        }
    }
}

/// A scale the host is playing in (`ScaleEvent`).
///
/// # Examples
///
/// The C major scale:
///
/// ```
/// use tutti_vst3::ScaleEvent;
/// use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
///
/// let c = NoteNumber::new(60).ok_or("c")?;
/// // Bit 0 is C, bit 1 is C#, and so on: C D E F G A B.
/// let scale = ScaleEvent::new(c, 0b1010_1011_0101, "C major");
/// assert_eq!(scale.mask.count_ones(), 7);
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScaleEvent<'a> {
    /// The scale's root note.
    pub root: NoteNumber,
    /// The notes of the scale: bit 0 is C, bit 1 C#, and so on.
    pub mask: u16,
    /// The scale's name.
    pub name: &'a str,
}

impl<'a> ScaleEvent<'a> {
    /// Creates a scale. See [`ScaleEvent`] for an example.
    #[must_use]
    pub const fn new(root: NoteNumber, mask: u16, name: &'a str) -> Self {
        Self { root, mask, name }
    }
}

/// A MIDI controller message a plugin sends out (`LegacyMIDICCOutEvent`).
///
/// # Examples
///
/// A plugin's modulation wheel (controller 1) as a MIDI message:
///
/// ```
/// use tutti_vst3::LegacyMidiCcOut;
/// use tutti_vst3::tutti_midi1::{MidiChannel, U7};
///
/// let channel = MidiChannel::new(0).ok_or("channel")?;
/// let (value, unused) = (U7::new(64).ok_or("value")?, U7::new(0).ok_or("value")?);
///
/// let wheel = LegacyMidiCcOut::new(1, channel, value, unused);
/// assert!(wheel.message().is_some());
/// // System messages are not Channel Voice messages.
/// let start = LegacyMidiCcOut::new(LegacyMidiCcOut::CLOCK_START, channel, value, unused);
/// assert!(start.message().is_none());
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LegacyMidiCcOut {
    /// The controller number (`ControllerNumbers`).
    pub control: u8,
    /// The channel of the event bus, `0..=15` (the header's range).
    pub channel: MidiChannel,
    /// The value, `0..=127` (the header's range).
    pub value: U7,
    /// The second value, `0..=127`: the high byte of a song position pointer.
    pub value2: U7,
}

impl LegacyMidiCcOut {
    /// Channel pressure (`kAfterTouch`: `value` only).
    pub const AFTER_TOUCH: u8 = 128;
    /// Pitch bend (`kPitchBend`: `value` is the low seven bits, `value2` the high).
    pub const PITCH_BEND: u8 = 129;
    /// Program change (`kCtrlProgramChange`: "use `value` only"); the numbers from here on are the
    /// "extra for kLegacyMIDICCOutEvent" of `ivstmidicontrollers.h`, which `IMidiMapping` never
    /// carries.
    pub const PROGRAM_CHANGE: u8 = 130;
    /// Polyphonic key pressure (`kCtrlPolyPressure`: `value` is the pitch, `value2` the pressure).
    pub const POLY_PRESSURE: u8 = 131;
    /// MIDI time code quarter frame (`kCtrlQuarterFrame`: `value` only).
    pub const QUARTER_FRAME: u8 = 132;
    /// Song select (`kSystemSongSelect`: `value` only).
    pub const SONG_SELECT: u8 = 133;
    /// Song position pointer (`kSystemSongPointer`: `value` is the LSB, `value2` the MSB).
    pub const SONG_POINTER: u8 = 134;
    /// Cable select (`kSystemCableSelect`: `value` only).
    pub const CABLE_SELECT: u8 = 135;
    /// Tune request (`kSystemTuneRequest`: `value` only).
    pub const TUNE_REQUEST: u8 = 136;
    /// MIDI clock start (`kSystemMidiClockStart`: `value` only).
    pub const CLOCK_START: u8 = 137;
    /// MIDI clock continue (`kSystemMidiClockContinue`: `value` only).
    pub const CLOCK_CONTINUE: u8 = 138;
    /// MIDI clock stop (`kSystemMidiClockStop`: `value` only).
    pub const CLOCK_STOP: u8 = 139;
    /// Active sensing (`kSystemActiveSensing`: `value` only).
    pub const ACTIVE_SENSING: u8 = 140;

    /// Creates a controller output. See [`LegacyMidiCcOut`] for an example.
    #[must_use]
    pub const fn new(control: u8, channel: MidiChannel, value: U7, value2: U7) -> Self {
        Self {
            control,
            channel,
            value,
            value2,
        }
    }

    /// Returns the MIDI Channel Voice message this is, on [`channel`](Self::channel).
    ///
    /// It covers control change (controllers `0..=127`), channel pressure (`kAfterTouch`), pitch
    /// bend (`kPitchBend`, with `value` the low seven bits and `value2` the high), program change
    /// and polyphonic key pressure. Returns `None` for system messages and for a number the header
    /// does not define. See [`LegacyMidiCcOut`] for an example.
    #[must_use]
    pub fn message(&self) -> Option<Message> {
        Some(match self.control {
            Self::AFTER_TOUCH => Message::ChannelPressure(self.value),
            Self::PITCH_BEND => Message::PitchBend(U14::from_msb_lsb(self.value2, self.value)),
            Self::PROGRAM_CHANGE => Message::ProgramChange(self.value),
            Self::POLY_PRESSURE => Message::PolyphonicKeyPressure {
                note: NoteNumber::from(self.value),
                pressure: self.value2,
            },
            control => Message::control_change(ControllerNumber::new(control)?, self.value),
        })
    }
}

/// What happened, in an [`Event`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum EventBody<'a> {
    /// A note starts.
    NoteOn(NoteOn),
    /// A note ends.
    NoteOff(NoteOff),
    /// Bytes: a system exclusive message, or the data of a kind this binding does not name.
    Data {
        /// What the bytes are.
        kind: DataKind,
        /// The bytes.
        bytes: &'a [u8],
    },
    /// Pressure on one note.
    PolyPressure(PolyPressure),
    /// A note expression's value.
    NoteExpression(NoteExpression),
    /// A note expression's text.
    NoteExpressionText {
        /// Which expression.
        type_id: NoteExpressionTypeId,
        /// The note it applies to.
        note: Option<NoteId>,
        /// The text.
        text: &'a str,
    },
    /// A note expression's integer value.
    NoteExpressionInt {
        /// Which expression.
        type_id: NoteExpressionTypeId,
        /// The note it applies to.
        note: Option<NoteId>,
        /// The value; the header does not state its scale.
        value: u64,
    },
    /// A chord.
    Chord(ChordEvent<'a>),
    /// A scale.
    Scale(ScaleEvent<'a>),
    /// A legacy MIDI controller output.
    LegacyMidiCcOut(LegacyMidiCcOut),
}

/// One thing that happens in a block of audio (`Event`).
///
/// A block's events are given as [`Timed<Event>`](tutti_events::Timed), each with the frame it
/// happens at.
///
/// # Notes, ids and positions
///
/// Note pitches are MIDI note numbers (`0..=127`), passed to the plugin as they are. VST 3 names
/// note 69 A3 where MIDI names it A4: the number is the same, only the name differs. A note id of
/// `-1` is none; ids in `-10000..=-1000` are the plugin's own and an input event may not carry one.
///
/// A velocity, a pressure and a tuning are checked value types
/// ([`Velocity`], [`Normalized`], [`Tuning`]): a
/// wrong value is refused where it is built, not at `process`. A project position is a
/// [`Beat`] (a quarter note, VST 3's `TQuarterNotes`), which takes any number: a
/// position that is not finite is refused at `process`, and one a plugin sends is dropped.
///
/// # Input and output
///
/// A block's input events are [`Events`](tutti_events::Events) over `Timed<Event>`: each event's
/// offset is its frame in the block. The binding copies them, with every payload they point to,
/// into the list the plugin sees. [`process`](crate::Processing::process) refuses the block with
/// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput), before the plugin is called, when:
///
/// - the list was made for another block length, has more events than
///   [`EventCapacity::count`](crate::EventCapacity::count), or its payloads (system exclusive data,
///   chord and scale names, text) do not fit
///   [`EventCapacity::raw_bytes`](crate::EventCapacity::raw_bytes);
/// - an event names a bus the plugin does not have, or a note event a channel past its bus's
///   channel count;
/// - a note's length is over `i32::MAX` samples, or an input event carries a note id in the
///   plugin's range.
///
/// The plugin's output events come back in your [`OutEvents`](crate::OutEvents), in offset order. A
/// plugin event that breaks these rules is refused to the plugin and counted
/// ([`ProcessorCounts::events_lost`](crate::ProcessorCounts::events_lost)).
///
/// The headers are `ivstevents.h`, the event half of `ivstnoteexpression.h` and
/// `ivstprocesscontext.h`.
///
/// # Examples
///
/// A note start on the second event bus, at beat 4 of the project:
///
/// ```
/// use tutti_vst3::{BusChannel, Event, EventBody, EventFlags, NoteOn};
/// use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
/// use tutti_vst3::tutti_units::{Beat, Velocity};
///
/// let on = NoteOn::new(
///     BusChannel::new(0),
///     NoteNumber::new(60).ok_or("note")?,
///     Velocity::new(0.8).ok_or("velocity")?,
/// );
/// let event = Event::new(EventBody::NoteOn(on))
///     .with_bus(1)
///     .with_ppq_position(Beat::new(4.0))
///     .with_flags(EventFlags::IS_LIVE);
/// assert_eq!(event.bus, 1);
/// // An event built without a bus is on the first one.
/// assert_eq!(Event::from(on).bus, 0);
/// assert!(event.flags.contains(EventFlags::IS_LIVE));
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Event<'a> {
    /// The index of the event bus.
    pub bus: u32,
    /// The project position in quarter notes. It is advisory, with no ordering rule.
    pub ppq_position: Beat,
    /// The event's flags.
    pub flags: EventFlags,
    /// What the event is.
    pub body: EventBody<'a>,
}

impl<'a> Event<'a> {
    /// Creates an event on bus 0, at project position 0, with no flags.
    ///
    /// See [`Event`] for an example.
    #[must_use]
    pub const fn new(body: EventBody<'a>) -> Self {
        Self {
            bus: 0,
            ppq_position: Beat::new(0.0),
            flags: EventFlags::empty(),
            body,
        }
    }

    /// Sets the event bus. See [`Event`] for an example.
    #[must_use]
    pub const fn with_bus(mut self, bus: u32) -> Self {
        self.bus = bus;
        self
    }

    /// Sets the project position in quarter notes. See [`Event`] for an example.
    #[must_use]
    pub const fn with_ppq_position(mut self, ppq: Beat) -> Self {
        self.ppq_position = ppq;
        self
    }

    /// Sets the flags. See [`Event`] for an example.
    #[must_use]
    pub const fn with_flags(mut self, flags: EventFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// An event with no flags on bus 0, at project position 0. A payload that only one kind of event
/// carries converts to that event, as it does to its [`EventBody`].
///
/// ```
/// use tutti_midi1::channel_voice::NoteNumber;
/// use tutti_units::Velocity;
/// use tutti_vst3::{BusChannel, Event, EventBody, NoteOn};
///
/// let on = NoteOn::new(BusChannel::new(0), NoteNumber::new(60).unwrap(), Velocity::new(0.8).unwrap());
/// let event = Event::from(on);
/// assert_eq!(event, Event::new(EventBody::NoteOn(on)));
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

impl<'a> From<NoteOff> for EventBody<'a> {
    fn from(value: NoteOff) -> Self {
        Self::NoteOff(value)
    }
}

impl<'a> From<NoteOff> for Event<'a> {
    fn from(value: NoteOff) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<PolyPressure> for EventBody<'a> {
    fn from(value: PolyPressure) -> Self {
        Self::PolyPressure(value)
    }
}

impl<'a> From<PolyPressure> for Event<'a> {
    fn from(value: PolyPressure) -> Self {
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

impl<'a> From<ChordEvent<'a>> for EventBody<'a> {
    fn from(value: ChordEvent<'a>) -> Self {
        Self::Chord(value)
    }
}

impl<'a> From<ChordEvent<'a>> for Event<'a> {
    fn from(value: ChordEvent<'a>) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<ScaleEvent<'a>> for EventBody<'a> {
    fn from(value: ScaleEvent<'a>) -> Self {
        Self::Scale(value)
    }
}

impl<'a> From<ScaleEvent<'a>> for Event<'a> {
    fn from(value: ScaleEvent<'a>) -> Self {
        Self::new(value.into())
    }
}

impl<'a> From<LegacyMidiCcOut> for EventBody<'a> {
    fn from(value: LegacyMidiCcOut) -> Self {
        Self::LegacyMidiCcOut(value)
    }
}

impl<'a> From<LegacyMidiCcOut> for Event<'a> {
    fn from(value: LegacyMidiCcOut) -> Self {
        Self::new(value.into())
    }
}

/// How many events, and how much event data, a block's lists can contain.
///
/// The lists are allocated at activation, so that the audio thread allocates nothing. A block of
/// input events over either bound is refused at [`process`](crate::Processing::process). The output
/// lists have the same room.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{BlockCapacity, ChangeCapacity, EventCapacity};
///
/// let events = EventCapacity::new(64, 1024);
/// assert_eq!((events.count, events.raw_bytes), (64, 1024));
///
/// let block = BlockCapacity::new(events, ChangeCapacity::new(8, 16));
/// assert_eq!(block.events, events);
/// // The default allows 2048 events (the hostchecker's limit) and 64 KiB of data.
/// assert_eq!(BlockCapacity::default().events, EventCapacity::new(2048, 64 * 1024));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EventCapacity {
    /// The events one list carries in one block.
    pub count: usize,
    /// The bytes of payload (system exclusive data, chord and scale names, text) one list carries
    /// in one block. An input's data bytes and its UTF-16 text (two bytes a unit, and one unit of
    /// terminator per text) are each this many bytes; an output's data bytes and text, stored as
    /// UTF-8, share this many.
    pub raw_bytes: usize,
}

impl EventCapacity {
    /// Creates a capacity of `count` events and `raw_bytes` bytes of data.
    ///
    /// See [`EventCapacity`] for an example.
    #[must_use]
    pub const fn new(count: usize, raw_bytes: usize) -> Self {
        Self { count, raw_bytes }
    }
}

impl Default for EventCapacity {
    /// 2048 events (the hostchecker's limit) and 64 KiB of payload.
    fn default() -> Self {
        Self::new(2048, 64 * 1024)
    }
}

/// What one direction of a block can carry.
///
/// [`activate`](crate::Plugin::activate) takes one for what the app sends and one for what the
/// plugin writes. See [`EventCapacity`] for an example.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BlockCapacity {
    /// The events and their payload.
    pub events: EventCapacity,
    /// The parameter queues and their points.
    pub changes: ChangeCapacity,
}

impl BlockCapacity {
    /// Creates a capacity of `events` and `changes`. See [`EventCapacity`] for an example.
    #[must_use]
    pub const fn new(events: EventCapacity, changes: ChangeCapacity) -> Self {
        Self { events, changes }
    }
}

#[allow(clippy::unnecessary_cast)]
// the SDK's enum constants are `c_uint` on unix and `c_int` on Windows
pub(crate) mod codec;

#[cfg(test)]
#[allow(clippy::unnecessary_cast)]
// the SDK's enum constants are `c_uint` on unix and `c_int` on Windows
mod tests;

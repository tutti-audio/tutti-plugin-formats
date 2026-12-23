use std::fmt;

use crate::param_changes::ChangeCapacity;
use bitflags::bitflags;
use tutti_midi1::channel_voice::{Message, NoteNumber};
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7, U14};
use tutti_units::{
    Amplitude, Beat, Bpm, Normalized, RoundFrom, Samples, Semitones, TryRoundFrom, Unit, Velocity,
};

/// An event channel: a bus's `channelCount` is not capped at 16, so the channel is a bus channel.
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
    /// The channel `n` of a bus: every `u16` is one (whether the bus has it is checked at `process`).
    #[must_use]
    pub const fn new(n: u16) -> Self {
        Self(n)
    }

    /// The channel number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }

    /// The channel as a MIDI channel, for a channel below 16.
    #[must_use]
    pub fn midi(self) -> Option<MidiChannel> {
        u8::try_from(self.0).ok().and_then(MidiChannel::new)
    }
}

/// A note's id (`NoteId`): the plugin refers to a sounding note by it.
///
/// `-1` is no id. The range `-10000..=-1000` is the plugin's own: an output event may carry one, an input
/// event may not.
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
    /// Whether the id is in the range the plugin keeps for itself.
    #[must_use]
    pub const fn is_plugin_range(self) -> bool {
        self.0 >= -10000 && self.0 <= -1000
    }
}

pub(crate) fn note_id_raw(id: Option<NoteId>) -> i32 {
    id.map_or(-1, NoteId::get)
}

/// The id of a note expression type (`NoteExpressionTypeID`); `kInvalidTypeID` is `None`.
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
    /// Whether the id is one the plugin made up (`kCustomStart` to `kCustomEnd`, 100000 to 200000), not one
    /// of the SDK's types.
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
    /// `Event::flags`.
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

/// A note's tuning in cents (`1.0` is one cent up, `-1.0` one down): any finite number a 32-bit float holds, as
/// `ivstevents.h` gives no range.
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
    /// The note's length in samples, `0` when unknown. A length above `i32::MAX` is refused at `process`.
    pub length: Samples,
    /// The id the note-off and the expressions name.
    pub note_id: Option<NoteId>,
}

impl NoteOn {
    /// A note on at `velocity`, no tuning, unknown length, no id.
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

    /// The note's id.
    #[must_use]
    pub const fn with_note_id(mut self, id: NoteId) -> Self {
        self.note_id = Some(id);
        self
    }

    /// The note's tuning.
    #[must_use]
    pub const fn with_tuning(mut self, tuning: Tuning) -> Self {
        self.tuning = tuning;
        self
    }

    /// The note's length in samples.
    #[must_use]
    pub const fn with_length(mut self, length: Samples) -> Self {
        self.length = length;
        self
    }
}

/// A note ends (`NoteOffEvent`).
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
    /// A note off at `velocity`.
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

    /// The tuning.
    #[must_use]
    pub const fn with_tuning(mut self, tuning: Tuning) -> Self {
        self.tuning = tuning;
        self
    }

    /// The id of the note.
    #[must_use]
    pub const fn with_note_id(mut self, id: NoteId) -> Self {
        self.note_id = Some(id);
        self
    }
}

/// Pressure on one note (`PolyPressureEvent`).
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
    /// Pressure on a note.
    #[must_use]
    pub const fn new(channel: BusChannel, pitch: NoteNumber, pressure: Normalized) -> Self {
        Self {
            channel,
            pitch,
            pressure,
            note_id: None,
        }
    }

    /// The id of the note.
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

/// A note expression's value (`NoteExpressionValueEvent`).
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
    /// An expression value for a note.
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

    /// A volume expression for a note.
    #[must_use]
    pub const fn volume(note: Option<NoteId>, value: ExpressionVolume) -> Self {
        Self::new(NoteExpressionTypeId::VOLUME, note, value.normalized())
    }

    /// A pan expression for a note.
    #[must_use]
    pub const fn pan(note: Option<NoteId>, value: ExpressionPan) -> Self {
        Self::new(NoteExpressionTypeId::PAN, note, value.normalized())
    }

    /// A tuning expression for a note.
    #[must_use]
    pub const fn tuning(note: Option<NoteId>, value: ExpressionTuning) -> Self {
        Self::new(NoteExpressionTypeId::TUNING, note, value.normalized())
    }

    /// A vibrato expression for a note: the header gives it no scale, so the value is the wire's.
    #[must_use]
    pub const fn vibrato(note: Option<NoteId>, value: Normalized) -> Self {
        Self::new(NoteExpressionTypeId::VIBRATO, note, value)
    }

    /// An expression expression for a note: the header gives it no scale, so the value is the wire's.
    #[must_use]
    pub const fn expression(note: Option<NoteId>, value: Normalized) -> Self {
        Self::new(NoteExpressionTypeId::EXPRESSION, note, value)
    }

    /// A brightness expression for a note: the header gives it no scale, so the value is the wire's.
    #[must_use]
    pub const fn brightness(note: Option<NoteId>, value: Normalized) -> Self {
        Self::new(NoteExpressionTypeId::BRIGHTNESS, note, value)
    }

    /// The volume, when this is a volume expression.
    #[must_use]
    pub fn volume_value(&self) -> Option<ExpressionVolume> {
        (self.type_id == NoteExpressionTypeId::VOLUME)
            .then(|| ExpressionVolume::from_normalized(self.value))
    }

    /// The pan, when this is a pan expression.
    #[must_use]
    pub fn pan_value(&self) -> Option<ExpressionPan> {
        (self.type_id == NoteExpressionTypeId::PAN)
            .then(|| ExpressionPan::from_normalized(self.value))
    }

    /// The tuning, when this is a tuning expression.
    #[must_use]
    pub fn tuning_value(&self) -> Option<ExpressionTuning> {
        (self.type_id == NoteExpressionTypeId::TUNING)
            .then(|| ExpressionTuning::from_normalized(self.value))
    }
}

/// A volume note expression as the wire carries it (`kVolumeTypeID`): `0` is silence, `0.25` is 0 dB and `1` is
/// +12 dB, `plain = 20 * log10(4 * norm)` (`ivstnoteexpression.h`).
///
/// It converts to and from [`Amplitude`] (`norm = amplitude / 4`); an amplitude above 4 (+12 dB) does not fit
/// and is refused, never clamped.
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
/// It converts to and from [`tutti_units::Pan`] (`-1..=1`) with [`RoundFrom`]: `norm = (pan + 1) / 2`.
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

/// A tuning note expression as the wire carries it (`kTuningTypeID`): `0` is 120 semitones down, `0.5` none and
/// `1` is 120 semitones up, `plain = 240 * (norm - 0.5)`.
///
/// It converts to and from [`Semitones`] (`norm = (semitones + 120) / 240`); a value beyond ±120 semitones, or
/// NaN, does not fit and is refused, never clamped.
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

/// A chord the host plays (`ChordEvent`); not the transport's chord.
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
    /// A chord.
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

/// A scale the host plays in (`ScaleEvent`).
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
    /// A scale.
    #[must_use]
    pub const fn new(root: NoteNumber, mask: u16, name: &'a str) -> Self {
        Self { root, mask, name }
    }
}

/// An old-style MIDI controller output (`LegacyMIDICCOutEvent`).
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
    /// Program change (`kCtrlProgramChange`: "use `value` only"); the numbers from here on are the "extra for
    /// kLegacyMIDICCOutEvent" of `ivstmidicontrollers.h`, which `IMidiMapping` never carries.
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

    /// A controller output.
    #[must_use]
    pub const fn new(control: u8, channel: MidiChannel, value: U7, value2: U7) -> Self {
        Self {
            control,
            channel,
            value,
            value2,
        }
    }

    /// The Channel Voice message this is, on [`channel`](Self::channel): a control change for the controllers
    /// `0..=127`, channel pressure (`kAfterTouch`), pitch bend (`kPitchBend`, `value` the low seven bits and `value2`
    /// the high), program change and polyphonic key pressure. `None` for the system messages and for a number the
    /// header does not define.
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

/// What an event is.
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

/// One event of a block (`Event`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Event<'a> {
    /// The index of the event bus.
    pub bus: u32,
    /// The project position in quarter notes: advisory, with no ordering rule.
    pub ppq_position: Beat,
    /// The event's flags.
    pub flags: EventFlags,
    /// What the event is.
    pub body: EventBody<'a>,
}

impl<'a> Event<'a> {
    /// An event on bus 0, at project position 0, with no flags.
    #[must_use]
    pub const fn new(body: EventBody<'a>) -> Self {
        Self {
            bus: 0,
            ppq_position: Beat::new(0.0),
            flags: EventFlags::empty(),
            body,
        }
    }

    /// The event's bus.
    #[must_use]
    pub const fn with_bus(mut self, bus: u32) -> Self {
        self.bus = bus;
        self
    }

    /// The event's project position in quarter notes.
    #[must_use]
    pub const fn with_ppq_position(mut self, ppq: Beat) -> Self {
        self.ppq_position = ppq;
        self
    }

    /// The event's flags.
    #[must_use]
    pub const fn with_flags(mut self, flags: EventFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// An event with no flags on bus 0, at project position 0. A payload that only one kind of event carries converts to
/// that event, as it does to its [`EventBody`].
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

/// What a block's event lists can hold, reserved at activation so the audio thread allocates nothing.
///
/// A block of input events over either bound is refused at `process`. The output lists have the same room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EventCapacity {
    /// The events one list carries in one block.
    pub count: usize,
    /// The bytes of payload (system exclusive data, chord and scale names, text) one list carries in one
    /// block. An input's data bytes and its UTF-16 text (two bytes a unit, and one unit of terminator per
    /// text) are each this many bytes; an output's data bytes and text, stored as UTF-8, share this many.
    pub raw_bytes: usize,
}

impl EventCapacity {
    /// A capacity of `count` events and `raw_bytes` bytes of payload.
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

/// What one direction of a block can carry, reserved at activation so the audio thread allocates nothing:
/// [`activate`](crate::Plugin::activate) takes one for what the app sends and one for what the plugin writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BlockCapacity {
    /// The events and their payload.
    pub events: EventCapacity,
    /// The parameter queues and their points.
    pub changes: ChangeCapacity,
}

impl BlockCapacity {
    /// A capacity of `events` and `changes`.
    #[must_use]
    pub const fn new(events: EventCapacity, changes: ChangeCapacity) -> Self {
        Self { events, changes }
    }
}

bitflags! {
    /// What the app tells the plugin about the clock.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ContextRequirements: u32 {
        /// `kNeedSystemTime`.
        const SYSTEM_TIME = 1 << 0;
        /// `kNeedContinousTimeSamples`.
        const CONTINUOUS_TIME_SAMPLES = 1 << 1;
        /// `kNeedProjectTimeMusic`.
        const PROJECT_TIME_MUSIC = 1 << 2;
        /// `kNeedBarPositionMusic`.
        const BAR_POSITION_MUSIC = 1 << 3;
        /// `kNeedCycleMusic`.
        const CYCLE_MUSIC = 1 << 4;
        /// `kNeedSamplesToNextClock`.
        const SAMPLES_TO_NEXT_CLOCK = 1 << 5;
        /// `kNeedTempo`.
        const TEMPO = 1 << 6;
        /// `kNeedTimeSignature`.
        const TIME_SIGNATURE = 1 << 7;
        /// `kNeedChord`.
        const CHORD = 1 << 8;
        /// `kNeedFrameRate`.
        const FRAME_RATE = 1 << 9;
        /// `kNeedTransportState`.
        const TRANSPORT_STATE = 1 << 10;
    }
}

/// The intervals of a transport chord (`kChordMask`): the lower 12 bits, one for each semitone above the root.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ChordMask;
///
/// let major = ChordMask::new(0b1001_0001).unwrap();
/// assert_eq!(major.get(), 0x91);
/// assert!(ChordMask::new(0x1000).is_none());
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Unit)]
#[unit(range(bits = 12))]
#[unit(Serde(feature = "serde"))]
pub struct ChordMask(u16);

/// A chord in the transport (`ProcessContext::Chord`): not the [`ChordEvent`] of an event list.
///
/// Its mask has no bit for the key note, which is always present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TransportChord {
    /// The key note.
    pub key_note: NoteNumber,
    /// The chord's root note.
    pub root_note: NoteNumber,
    /// The chord's intervals.
    pub mask: ChordMask,
}

impl TransportChord {
    /// A chord.
    #[must_use]
    pub const fn new(key_note: NoteNumber, root_note: NoteNumber, mask: ChordMask) -> Self {
        Self {
            key_note,
            root_note,
            mask,
        }
    }
}

/// A SMPTE frame rate (`FrameRate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FrameRate {
    /// Frames per second.
    pub frames_per_second: u32,
    /// The rate is a pull-down rate (`kPullDownRate`).
    pub pull_down: bool,
    /// The rate is a drop rate (`kDropRate`).
    pub drop_frame: bool,
}

impl FrameRate {
    /// A rate of `frames_per_second`, not pull-down, not drop.
    #[must_use]
    pub const fn new(frames_per_second: u32) -> Self {
        Self {
            frames_per_second,
            pull_down: false,
            drop_frame: false,
        }
    }
}

/// One number of a [`TimeSignature`]: a positive `int32` (`timeSigNumerator`, `timeSigDenominator`), so no
/// value the header cannot carry is writable.
///
/// # Examples
///
/// ```
/// use tutti_vst3::SignatureNumber;
///
/// assert_eq!(SignatureNumber::new(3).map(SignatureNumber::get), Some(3));
/// assert!(SignatureNumber::new(0).is_none() && SignatureNumber::new(-4).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(min = 1, max = 2147483647))]
#[unit(Serde(feature = "serde"))]
pub struct SignatureNumber(i32);

/// A time signature: the beats in a bar over the note value of a beat.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{SignatureNumber, TimeSignature};
///
/// let waltz = TimeSignature::new(SignatureNumber::new(3).unwrap(), SignatureNumber::new(4).unwrap());
/// assert_eq!((waltz.numerator.get(), waltz.denominator.get()), (3, 4));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TimeSignature {
    /// The beats in a bar.
    pub numerator: SignatureNumber,
    /// The note value of a beat.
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

/// The cycle (loop) of the transport: its start and its end in quarter notes, the end not before the start.
///
/// The header (`ivstprocesscontext.h`) gives no order, but a cycle that ends before it starts is no range, so
/// [`new`](Self::new) refuses it, and a bound that is not finite. An empty cycle (`start == end`) is a range.
///
/// # Examples
///
/// ```
/// use tutti_units::Beat;
/// use tutti_vst3::LoopRange;
///
/// let q = Beat::new;
/// let cycle = LoopRange::new(q(4.0), q(12.0)).unwrap();
/// assert_eq!((cycle.start().get(), cycle.end().get()), (4.0, 12.0));
/// assert!(LoopRange::new(q(12.0), q(4.0)).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "LoopWire", into = "LoopWire"))]
pub struct LoopRange {
    start: Beat,
    end: Beat,
}

impl LoopRange {
    /// The cycle from `start` to `end`; `None` when `end` is before `start`.
    #[must_use]
    pub fn new(start: Beat, end: Beat) -> Option<Self> {
        (start.get().is_finite() && end.get().is_finite() && start <= end)
            .then_some(Self { start, end })
    }

    /// Where the cycle starts.
    #[must_use]
    pub const fn start(self) -> Beat {
        self.start
    }

    /// Where the cycle ends.
    #[must_use]
    pub const fn end(self) -> Beat {
        self.end
    }
}

/// What a [`LoopRange`] is written as: the two ends.
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
struct LoopWire {
    start: Beat,
    end: Beat,
}

#[cfg(feature = "serde")]
impl From<LoopRange> for LoopWire {
    fn from(range: LoopRange) -> Self {
        Self {
            start: range.start,
            end: range.end,
        }
    }
}

#[cfg(feature = "serde")]
impl TryFrom<LoopWire> for LoopRange {
    type Error = &'static str;

    fn try_from(wire: LoopWire) -> Result<Self, Self::Error> {
        Self::new(wire.start, wire.end).ok_or("a cycle ends before it starts")
    }
}

/// The SMPTE position of the transport: the offset in subframes and the frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Smpte {
    /// The offset in subframes (`smpteOffsetSubframes`).
    pub offset_subframes: i32,
    /// The frame rate.
    pub rate: FrameRate,
}

impl Smpte {
    /// The offset `offset_subframes` at `rate`.
    #[must_use]
    pub const fn new(offset_subframes: i32, rate: FrameRate) -> Self {
        Self {
            offset_subframes,
            rate,
        }
    }
}

/// The transport of a block (`ProcessContext`): every field is `Some` when its validity flag is set.
///
/// The sample rate (the setup's) and the system time (`host::system_time`, strictly increasing from one block
/// to the next) are the binding's: `process` fills them in, so the app cannot write a wrong one. A plugin whose
/// `IProcessContextRequirements` leaves the system time out is sent none.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Transport {
    /// The project time in samples.
    pub project_time_samples: i64,
    /// The transport is playing.
    pub playing: bool,
    /// The cycle (loop) is active.
    pub cycle_active: bool,
    /// The transport is recording.
    pub recording: bool,
    /// The project time in quarter notes.
    pub project_time_music: Option<Beat>,
    /// The position of the last bar start in quarter notes.
    pub bar_position: Option<Beat>,
    /// The cycle's start and end.
    pub cycle: Option<LoopRange>,
    /// The tempo.
    pub tempo: Option<Bpm>,
    /// The time signature.
    pub time_signature: Option<TimeSignature>,
    /// The SMPTE offset and the rate.
    pub smpte: Option<Smpte>,
    /// The samples to the next MIDI clock (24 per quarter note); signed.
    pub clock: Option<i32>,
    /// The chord.
    pub chord: Option<TransportChord>,
}

impl Default for Transport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport {
    /// A stopped transport at project time 0, with every optional field absent.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            project_time_samples: 0,
            playing: false,
            cycle_active: false,
            recording: false,
            project_time_music: None,
            bar_position: None,
            cycle: None,
            tempo: None,
            time_signature: None,
            smpte: None,
            clock: None,
            chord: None,
        }
    }

    /// The transport at `samples` samples of project time.
    #[must_use]
    pub const fn with_project_time_samples(mut self, samples: i64) -> Self {
        self.project_time_samples = samples;
        self
    }

    /// The transport with `playing` set.
    ///
    /// ```
    /// use tutti_units::Bpm;
    /// use tutti_vst3::Transport;
    ///
    /// let tempo = Bpm::new(120.0).unwrap();
    /// let transport = Transport::new().with_playing(true).with_tempo(tempo);
    /// assert_eq!((transport.playing, transport.tempo), (true, Some(tempo)));
    /// ```
    #[must_use]
    pub const fn with_playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    /// The transport with `cycle_active` set.
    #[must_use]
    pub const fn with_cycle_active(mut self, cycle_active: bool) -> Self {
        self.cycle_active = cycle_active;
        self
    }

    /// The transport with `recording` set.
    #[must_use]
    pub const fn with_recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    /// The transport at `beat` quarter notes of project time.
    #[must_use]
    pub const fn with_project_time_music(mut self, beat: Beat) -> Self {
        self.project_time_music = Some(beat);
        self
    }

    /// The transport whose last bar starts at `beat` quarter notes.
    #[must_use]
    pub const fn with_bar_position(mut self, beat: Beat) -> Self {
        self.bar_position = Some(beat);
        self
    }

    /// The transport with the cycle's start and end.
    #[must_use]
    pub const fn with_cycle(mut self, cycle: LoopRange) -> Self {
        self.cycle = Some(cycle);
        self
    }

    /// The transport with `tempo` set.
    #[must_use]
    pub const fn with_tempo(mut self, tempo: Bpm) -> Self {
        self.tempo = Some(tempo);
        self
    }

    /// The transport with `time_signature` set.
    #[must_use]
    pub const fn with_time_signature(mut self, time_signature: TimeSignature) -> Self {
        self.time_signature = Some(time_signature);
        self
    }

    /// The transport with `smpte` set.
    #[must_use]
    pub const fn with_smpte(mut self, smpte: Smpte) -> Self {
        self.smpte = Some(smpte);
        self
    }

    /// The transport `samples` samples before the next MIDI clock (24 per quarter note).
    #[must_use]
    pub const fn with_clock(mut self, samples: i32) -> Self {
        self.clock = Some(samples);
        self
    }

    /// The transport with `chord` set.
    #[must_use]
    pub const fn with_chord(mut self, chord: TransportChord) -> Self {
        self.chord = Some(chord);
        self
    }
}

#[allow(clippy::unnecessary_cast)] // the SDK's enum constants are `c_uint` on unix and `c_int` on Windows
pub(crate) mod codec {
    //! The conversion between [`Event`] and the C `Event`, and `Transport` and `ProcessContext`.

    use tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::{
        kChordEvent, kDataEvent, kLegacyMIDICCOutEvent, kNoteExpressionIntValueEvent,
        kNoteExpressionTextEvent, kNoteExpressionValueEvent, kNoteOffEvent, kNoteOnEvent,
        kPolyPressureEvent, kScaleEvent,
    };
    use tutti_vst3_sys::Steinberg::Vst::ProcessContext_::StatesAndFlags_ as sf;
    use tutti_vst3_sys::Steinberg::Vst::{
        ChordEvent as RawChord, DataEvent, Event as RawEvent, Event__type0,
        FrameRate as RawFrameRate, LegacyMIDICCOutEvent, NoteExpressionIntValueEvent,
        NoteExpressionTextEvent, NoteExpressionValueEvent, NoteOffEvent, NoteOnEvent,
        PolyPressureEvent, ProcessContext, ScaleEvent as RawScale,
    };

    use super::*;

    /// How an event does not fit the plugin-facing C layout, or the bus it names.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Refusal {
        /// A field outside its range (a note length over `i32::MAX`, a note id in the plugin's range).
        Range,
        /// A bus the plugin does not have.
        Bus,
        /// A channel the bus does not have.
        Channel,
        /// The payload does not fit the arena.
        Arena,
    }

    /// The arenas of an event list: bytes and UTF-16 text, both fixed in size and never reallocated.
    pub(crate) struct Arena {
        pub(crate) bytes: Box<[u8]>,
        pub(crate) text: Box<[u16]>,
        bytes_used: usize,
        text_used: usize,
    }

    impl Arena {
        pub(crate) fn new(raw_bytes: usize) -> Self {
            Self {
                bytes: vec![0u8; raw_bytes].into_boxed_slice(),
                text: vec![0u16; raw_bytes / 2].into_boxed_slice(),
                bytes_used: 0,
                text_used: 0,
            }
        }

        pub(crate) fn clear(&mut self) {
            self.bytes_used = 0;
            self.text_used = 0;
        }

        /// Copies what `other` holds into `self`, which has the same capacity or more. `false` when it
        /// does not fit; nothing is allocated.
        pub(crate) fn copy_from(&mut self, other: &Arena) -> bool {
            if other.bytes_used > self.bytes.len() || other.text_used > self.text.len() {
                return false;
            }
            self.bytes[..other.bytes_used].copy_from_slice(&other.bytes[..other.bytes_used]);
            self.text[..other.text_used].copy_from_slice(&other.text[..other.text_used]);
            self.bytes_used = other.bytes_used;
            self.text_used = other.text_used;
            true
        }

        /// Copies `src` into the byte arena; the pointer is stable until `clear`.
        pub(crate) fn push_bytes(&mut self, src: &[u8]) -> Option<(*const u8, usize)> {
            let at = self.bytes_used;
            let end = at.checked_add(src.len())?;
            if end > self.bytes.len() {
                return None;
            }
            self.bytes[at..end].copy_from_slice(src);
            self.bytes_used = end;
            Some((self.bytes[at..].as_ptr(), at))
        }

        /// Validates `units` as UTF-16 and stores them as UTF-8 in the byte arena: the offset and the length in
        /// bytes. Nothing is allocated.
        pub(crate) fn push_utf16_as_utf8(
            &mut self,
            units: &[u16],
        ) -> Result<(usize, usize), Refusal> {
            let mut size = 0usize;
            for c in char::decode_utf16(units.iter().copied()) {
                size += c.map_err(|_| Refusal::Range)?.len_utf8();
            }
            let at = self.bytes_used;
            let end = at.checked_add(size).ok_or(Refusal::Arena)?;
            if end > self.bytes.len() {
                return Err(Refusal::Arena);
            }
            let mut to = at;
            for c in char::decode_utf16(units.iter().copied()).flatten() {
                to += c.encode_utf8(&mut self.bytes[to..end]).len();
            }
            self.bytes_used = end;
            Ok((at, size))
        }

        /// Encodes `text` as UTF-16 into the text arena.
        pub(crate) fn push_text(&mut self, text: &str) -> Option<(*const u16, u32)> {
            let at = self.text_used;
            let mut n = 0usize;
            for unit in text.encode_utf16() {
                let slot = at.checked_add(n)?;
                if slot + 1 >= self.text.len() {
                    return None;
                }
                self.text[slot] = unit;
                n += 1;
            }
            let end = at + n + 1;
            if end > self.text.len() {
                return None;
            }
            self.text[end - 1] = 0;
            self.text_used = end;
            Some((self.text[at..].as_ptr(), u32::try_from(n).ok()?))
        }
    }

    fn pitch(note: NoteNumber) -> i16 {
        i16::from(note.get())
    }

    /// The C event of `event`, its payloads copied into `arena`. `bus_ok` and `channels` say what the plugin has.
    pub(crate) fn encode(
        event: &Event<'_>,
        sample_offset: i32,
        arena: &mut Arena,
        buses: u32,
        channels: &[u32],
    ) -> Result<RawEvent, Refusal> {
        if event.bus >= buses {
            return Err(Refusal::Bus);
        }
        if !event.ppq_position.get().is_finite() {
            return Err(Refusal::Range);
        }
        let channel_count = channels.get(event.bus as usize).copied().unwrap_or(0);
        let channel_ok = |c: BusChannel| u32::from(c.get()) < channel_count;
        let id = |n: Option<NoteId>| match n {
            Some(n) if n.is_plugin_range() => Err(Refusal::Range),
            n => Ok(note_id_raw(n)),
        };
        let mut raw = RawEvent {
            busIndex: i32::try_from(event.bus).map_err(|_| Refusal::Bus)?,
            sampleOffset: sample_offset,
            ppqPosition: event.ppq_position.get(),
            flags: event.flags.bits(),
            r#type: 0,
            // SAFETY: an all-zero union is a valid (if meaningless) `Event__type0`: every member is
            // plain data and a null pointer.
            __field0: unsafe { std::mem::zeroed() },
        };
        match event.body {
            EventBody::NoteOn(n) => {
                if !channel_ok(n.channel) {
                    return Err(Refusal::Channel);
                }
                let length = i32::try_from(n.length.get()).map_err(|_| Refusal::Range)?;
                raw.r#type = kNoteOnEvent as u16;
                raw.__field0 = Event__type0 {
                    noteOn: NoteOnEvent {
                        channel: i16::try_from(n.channel.get()).map_err(|_| Refusal::Channel)?,
                        pitch: pitch(n.pitch),
                        tuning: n.tuning.get() as f32,
                        velocity: n.velocity.get() as f32,
                        length,
                        noteId: id(n.note_id)?,
                    },
                };
            }
            EventBody::NoteOff(n) => {
                if !channel_ok(n.channel) {
                    return Err(Refusal::Channel);
                }
                raw.r#type = kNoteOffEvent as u16;
                raw.__field0 = Event__type0 {
                    noteOff: NoteOffEvent {
                        channel: i16::try_from(n.channel.get()).map_err(|_| Refusal::Channel)?,
                        pitch: pitch(n.pitch),
                        velocity: n.velocity.get() as f32,
                        noteId: id(n.note_id)?,
                        tuning: n.tuning.get() as f32,
                    },
                };
            }
            EventBody::PolyPressure(n) => {
                if !channel_ok(n.channel) {
                    return Err(Refusal::Channel);
                }
                raw.r#type = kPolyPressureEvent as u16;
                raw.__field0 = Event__type0 {
                    polyPressure: PolyPressureEvent {
                        channel: i16::try_from(n.channel.get()).map_err(|_| Refusal::Channel)?,
                        pitch: pitch(n.pitch),
                        pressure: n.pressure.get() as f32,
                        noteId: id(n.note_id)?,
                    },
                };
            }
            EventBody::Data { kind, bytes } => {
                let (ptr, _) = arena.push_bytes(bytes).ok_or(Refusal::Arena)?;
                raw.r#type = kDataEvent as u16;
                raw.__field0 = Event__type0 {
                    data: DataEvent {
                        size: u32::try_from(bytes.len()).map_err(|_| Refusal::Arena)?,
                        r#type: match kind {
                            DataKind::SysEx => 0,
                            DataKind::Other(n) => n,
                        },
                        bytes: ptr,
                    },
                };
            }
            EventBody::NoteExpression(e) => {
                raw.r#type = kNoteExpressionValueEvent as u16;
                raw.__field0 = Event__type0 {
                    noteExpressionValue: NoteExpressionValueEvent {
                        typeId: e.type_id.get(),
                        noteId: id(e.note)?,
                        value: e.value.get(),
                    },
                };
            }
            EventBody::NoteExpressionText {
                type_id,
                note,
                text,
            } => {
                let (ptr, len) = arena.push_text(text).ok_or(Refusal::Arena)?;
                raw.r#type = kNoteExpressionTextEvent as u16;
                raw.__field0 = Event__type0 {
                    noteExpressionText: NoteExpressionTextEvent {
                        typeId: type_id.get(),
                        noteId: id(note)?,
                        textLen: len,
                        text: ptr,
                    },
                };
            }
            EventBody::NoteExpressionInt {
                type_id,
                note,
                value,
            } => {
                raw.r#type = kNoteExpressionIntValueEvent as u16;
                raw.__field0 = Event__type0 {
                    noteExpressionIntValue: NoteExpressionIntValueEvent {
                        typeId: type_id.get(),
                        noteId: id(note)?,
                        value,
                    },
                };
            }
            EventBody::Chord(c) => {
                let (ptr, len) = arena.push_text(c.name).ok_or(Refusal::Arena)?;
                raw.r#type = kChordEvent as u16;
                raw.__field0 = Event__type0 {
                    chord: RawChord {
                        root: pitch(c.root),
                        bassNote: pitch(c.bass),
                        mask: c.mask as i16,
                        textLen: u16::try_from(len).map_err(|_| Refusal::Arena)?,
                        text: ptr,
                    },
                };
            }
            EventBody::Scale(s) => {
                let (ptr, len) = arena.push_text(s.name).ok_or(Refusal::Arena)?;
                raw.r#type = kScaleEvent as u16;
                raw.__field0 = Event__type0 {
                    scale: RawScale {
                        root: pitch(s.root),
                        mask: s.mask as i16,
                        textLen: u16::try_from(len).map_err(|_| Refusal::Arena)?,
                        text: ptr,
                    },
                };
            }
            EventBody::LegacyMidiCcOut(m) => {
                raw.r#type = kLegacyMIDICCOutEvent as u16;
                raw.__field0 = Event__type0 {
                    midiCCOut: LegacyMIDICCOutEvent {
                        controlNumber: m.control,
                        channel: m.channel.get() as i8,
                        value: m.value.get() as i8,
                        value2: m.value2.get() as i8,
                    },
                };
            }
        }
        Ok(raw)
    }

    /// A C event held by value. Its pointer fields are null (a stored output event) or point into the arena of
    /// the object that holds it (an input event): data owned alongside, never another thread's.
    #[derive(Clone, Copy)]
    pub(crate) struct PlainEvent(pub(crate) RawEvent);

    // SAFETY: see above: the pointers are followed only through the owning object, under its gate.
    unsafe impl Send for PlainEvent {}

    /// What a plugin's event owns beyond the C struct: its payload, copied into the arenas.
    #[derive(Clone, Copy, Debug, Default)]
    pub(crate) struct Payload {
        pub(crate) bytes: Option<(usize, usize)>,
        pub(crate) text: Option<(usize, usize)>,
    }

    /// Validates a plugin's event and copies its payload into `arena`: the stored event has its pointers
    /// zeroed and the offsets in `Payload` say where the copies are (text is stored as UTF-8 in the byte
    /// arena).
    ///
    /// Every check [`view`] relies on is made here, so a stored event always views.
    ///
    /// # Safety
    ///
    /// `raw`'s pointer fields are the plugin's: valid for the lengths they state (the length is checked here
    /// against the arena before any read, and the pointer against null).
    pub(crate) unsafe fn decode_into(
        raw: &RawEvent,
        arena: &mut Arena,
        buses: u32,
        channels: &[u32],
    ) -> Result<(RawEvent, Payload), Refusal> {
        if raw.busIndex < 0 || raw.busIndex as u32 >= buses || !raw.ppqPosition.is_finite() {
            return Err(Refusal::Bus);
        }
        let channel_count = channels.get(raw.busIndex as usize).copied().unwrap_or(0);
        let mut out = *raw;
        let mut payload = Payload::default();
        let ty = u32::from(raw.r#type);
        let type_id = |id: u32| {
            NoteExpressionTypeId::new(id)
                .map(|_| ())
                .ok_or(Refusal::Range)
        };
        // SAFETY: every union read below reads the member the event's `type` names.
        unsafe {
            if ty == kNoteOnEvent as u32 {
                let n = raw.__field0.noteOn;
                check_note(n.channel, n.pitch, channel_count)?;
                check_unit(n.velocity)?;
                check_finite(n.tuning)?;
                if n.length < 0 {
                    return Err(Refusal::Range);
                }
            } else if ty == kNoteOffEvent as u32 {
                let n = raw.__field0.noteOff;
                check_note(n.channel, n.pitch, channel_count)?;
                check_unit(n.velocity)?;
                check_finite(n.tuning)?;
            } else if ty == kPolyPressureEvent as u32 {
                let n = raw.__field0.polyPressure;
                check_note(n.channel, n.pitch, channel_count)?;
                check_unit(n.pressure)?;
            } else if ty == kDataEvent as u32 {
                let d = raw.__field0.data;
                let size = d.size as usize;
                if size > arena.bytes.len() {
                    return Err(Refusal::Arena);
                }
                if size > 0 {
                    if d.bytes.is_null() {
                        return Err(Refusal::Range);
                    }
                    let src = std::slice::from_raw_parts(d.bytes, size);
                    let (_, at) = arena.push_bytes(src).ok_or(Refusal::Arena)?;
                    payload.bytes = Some((at, size));
                }
                out.__field0.data.bytes = std::ptr::null();
            } else if ty == kNoteExpressionValueEvent as u32 {
                let e = raw.__field0.noteExpressionValue;
                type_id(e.typeId)?;
                if Normalized::new(e.value).is_none() {
                    return Err(Refusal::Range);
                }
            } else if ty == kNoteExpressionTextEvent as u32 {
                let t = raw.__field0.noteExpressionText;
                type_id(t.typeId)?;
                payload.text = Some(copy_text(arena, t.text, t.textLen as usize)?);
                out.__field0.noteExpressionText.text = std::ptr::null();
            } else if ty == kNoteExpressionIntValueEvent as u32 {
                type_id(raw.__field0.noteExpressionIntValue.typeId)?;
            } else if ty == kChordEvent as u32 {
                let c = raw.__field0.chord;
                check_note_number(c.root)?;
                check_note_number(c.bassNote)?;
                payload.text = Some(copy_text(arena, c.text, usize::from(c.textLen))?);
                out.__field0.chord.text = std::ptr::null();
            } else if ty == kScaleEvent as u32 {
                let s = raw.__field0.scale;
                check_note_number(s.root)?;
                payload.text = Some(copy_text(arena, s.text, usize::from(s.textLen))?);
                out.__field0.scale.text = std::ptr::null();
            } else if ty == kLegacyMIDICCOutEvent as u32 {
                let m = raw.__field0.midiCCOut;
                if legacy_channel(m.channel).is_none()
                    || legacy_data(m.value).is_none()
                    || legacy_data(m.value2).is_none()
                {
                    return Err(Refusal::Range);
                }
            } else {
                return Err(Refusal::Range);
            }
        }
        Ok((out, payload))
    }

    fn legacy_channel(channel: i8) -> Option<MidiChannel> {
        u8::try_from(channel).ok().and_then(MidiChannel::new)
    }

    fn legacy_data(value: i8) -> Option<U7> {
        u8::try_from(value).ok().and_then(U7::new)
    }

    fn check_note_number(note: i16) -> Result<(), Refusal> {
        if (0..=127).contains(&note) {
            Ok(())
        } else {
            Err(Refusal::Range)
        }
    }

    fn check_finite(x: f32) -> Result<(), Refusal> {
        if x.is_finite() {
            Ok(())
        } else {
            Err(Refusal::Range)
        }
    }

    fn check_note(channel: i16, pitch: i16, channels: u32) -> Result<(), Refusal> {
        if channel < 0 || channel as u32 >= channels {
            return Err(Refusal::Channel);
        }
        check_note_number(pitch)
    }

    fn check_unit(x: f32) -> Result<(), Refusal> {
        if x.is_finite() && (0.0..=1.0).contains(&x) {
            Ok(())
        } else {
            Err(Refusal::Range)
        }
    }

    /// Reads `len` UTF-16 units from `text` (never to a terminator), validates them and stores them as UTF-8
    /// in the byte arena: the offset and the length in bytes.
    ///
    /// # Safety
    ///
    /// `text` is null or points to `len` readable units.
    unsafe fn copy_text(
        arena: &mut Arena,
        text: *const u16,
        len: usize,
    ) -> Result<(usize, usize), Refusal> {
        if len == 0 {
            return Ok((0, 0));
        }
        // A text of `len` units has at most `3 * len` UTF-8 bytes; one that cannot fit the arena is refused
        // before a slice of the plugin's memory is formed.
        if len > arena.bytes.len() {
            return Err(Refusal::Arena);
        }
        if text.is_null() {
            return Err(Refusal::Range);
        }
        // SAFETY: the caller's contract; the length is bounded by the arena's.
        let units = unsafe { std::slice::from_raw_parts(text, len) };
        arena.push_utf16_as_utf8(units)
    }

    /// The public event of a stored one, borrowing the byte arena. `None` for an event type `decode_into`
    /// does not store (it refuses those, so this does not happen).
    pub(crate) fn view<'a>(
        raw: &RawEvent,
        payload: Payload,
        arena: &'a Arena,
    ) -> Option<Event<'a>> {
        let ty = u32::from(raw.r#type);
        let note = |id: i32| NoteId::new(id);
        let stored = |p: Option<(usize, usize)>| {
            p.map_or(&arena.bytes[..0], |(at, n)| &arena.bytes[at..at + n])
        };
        let text = |p: Option<(usize, usize)>| std::str::from_utf8(stored(p)).ok();
        // SAFETY: every union read below reads the member the event's `type` names.
        let body = unsafe {
            if ty == kNoteOnEvent as u32 {
                let n = raw.__field0.noteOn;
                EventBody::NoteOn(NoteOn {
                    channel: BusChannel::new(n.channel as u16),
                    pitch: NoteNumber::new(n.pitch as u8)?,
                    tuning: Tuning::new(f64::from(n.tuning))?,
                    velocity: Velocity::new(f64::from(n.velocity))?,
                    length: Samples::new(usize::try_from(n.length).ok()?),
                    note_id: note(n.noteId),
                })
            } else if ty == kNoteOffEvent as u32 {
                let n = raw.__field0.noteOff;
                EventBody::NoteOff(NoteOff {
                    channel: BusChannel::new(n.channel as u16),
                    pitch: NoteNumber::new(n.pitch as u8)?,
                    velocity: Velocity::new(f64::from(n.velocity))?,
                    note_id: note(n.noteId),
                    tuning: Tuning::new(f64::from(n.tuning))?,
                })
            } else if ty == kPolyPressureEvent as u32 {
                let n = raw.__field0.polyPressure;
                EventBody::PolyPressure(PolyPressure {
                    channel: BusChannel::new(n.channel as u16),
                    pitch: NoteNumber::new(n.pitch as u8)?,
                    pressure: Normalized::new(f64::from(n.pressure))?,
                    note_id: note(n.noteId),
                })
            } else if ty == kDataEvent as u32 {
                let d = raw.__field0.data;
                EventBody::Data {
                    kind: if d.r#type == 0 {
                        DataKind::SysEx
                    } else {
                        DataKind::Other(d.r#type)
                    },
                    bytes: stored(payload.bytes),
                }
            } else if ty == kNoteExpressionValueEvent as u32 {
                let e = raw.__field0.noteExpressionValue;
                EventBody::NoteExpression(NoteExpression {
                    type_id: NoteExpressionTypeId::new(e.typeId)?,
                    note: note(e.noteId),
                    value: Normalized::new(e.value)?,
                })
            } else if ty == kNoteExpressionTextEvent as u32 {
                let e = raw.__field0.noteExpressionText;
                EventBody::NoteExpressionText {
                    type_id: NoteExpressionTypeId::new(e.typeId)?,
                    note: note(e.noteId),
                    text: text(payload.text)?,
                }
            } else if ty == kNoteExpressionIntValueEvent as u32 {
                let e = raw.__field0.noteExpressionIntValue;
                EventBody::NoteExpressionInt {
                    type_id: NoteExpressionTypeId::new(e.typeId)?,
                    note: note(e.noteId),
                    value: e.value,
                }
            } else if ty == kChordEvent as u32 {
                let c = raw.__field0.chord;
                EventBody::Chord(ChordEvent {
                    root: NoteNumber::new(c.root as u8)?,
                    bass: NoteNumber::new(c.bassNote as u8)?,
                    mask: c.mask as u16,
                    name: text(payload.text)?,
                })
            } else if ty == kScaleEvent as u32 {
                let s = raw.__field0.scale;
                EventBody::Scale(ScaleEvent {
                    root: NoteNumber::new(s.root as u8)?,
                    mask: s.mask as u16,
                    name: text(payload.text)?,
                })
            } else if ty == kLegacyMIDICCOutEvent as u32 {
                let m = raw.__field0.midiCCOut;
                EventBody::LegacyMidiCcOut(LegacyMidiCcOut {
                    control: m.controlNumber,
                    channel: legacy_channel(m.channel)?,
                    value: legacy_data(m.value)?,
                    value2: legacy_data(m.value2)?,
                })
            } else {
                return None;
            }
        };
        Some(Event {
            bus: raw.busIndex as u32,
            ppq_position: Beat::finite(raw.ppqPosition)?,
            flags: EventFlags::from_bits_retain(raw.flags),
            body,
        })
    }

    /// The `ProcessContext` of `transport`.
    pub(crate) fn context(
        t: &Transport,
        sample_rate: f64,
        system_time: Option<i64>,
        steady_time: Option<i64>,
    ) -> Option<ProcessContext> {
        let finite = |p: Option<Beat>| p.is_none_or(|b| b.get().is_finite());
        if !(finite(t.project_time_music) && finite(t.bar_position)) {
            return None;
        }
        let mut state = 0u32;
        let mut flag = |on: bool, bit: u32| {
            if on {
                state |= bit;
            }
        };
        flag(t.playing, sf::kPlaying as u32);
        flag(t.cycle_active, sf::kCycleActive as u32);
        flag(t.recording, sf::kRecording as u32);
        flag(system_time.is_some(), sf::kSystemTimeValid as u32);
        flag(steady_time.is_some(), sf::kContTimeValid as u32);
        flag(
            t.project_time_music.is_some(),
            sf::kProjectTimeMusicValid as u32,
        );
        flag(t.bar_position.is_some(), sf::kBarPositionValid as u32);
        flag(t.cycle.is_some(), sf::kCycleValid as u32);
        flag(t.tempo.is_some(), sf::kTempoValid as u32);
        flag(t.time_signature.is_some(), sf::kTimeSigValid as u32);
        flag(t.smpte.is_some(), sf::kSmpteValid as u32);
        flag(t.clock.is_some(), sf::kClockValid as u32);
        flag(t.chord.is_some(), sf::kChordValid as u32);
        let (cycle_start, cycle_end) = t
            .cycle
            .map_or((0.0, 0.0), |c| (c.start().get(), c.end().get()));
        let (num, den) = t
            .time_signature
            .map_or((4, 4), |s| (s.numerator.get(), s.denominator.get()));
        let Smpte {
            offset_subframes: subframes,
            rate,
        } = t.smpte.unwrap_or(Smpte::new(0, FrameRate::new(0)));
        let chord = t.chord.map_or(
            tutti_vst3_sys::Steinberg::Vst::Chord {
                keyNote: 0xFF,
                rootNote: 0,
                chordMask: 0,
            },
            |c| tutti_vst3_sys::Steinberg::Vst::Chord {
                keyNote: c.key_note.get(),
                rootNote: c.root_note.get(),
                chordMask: c.mask.get() as i16,
            },
        );
        Some(ProcessContext {
            state,
            sampleRate: sample_rate,
            projectTimeSamples: t.project_time_samples,
            systemTime: system_time.unwrap_or(0),
            continousTimeSamples: steady_time.unwrap_or(0),
            projectTimeMusic: t.project_time_music.map_or(0.0, Beat::get),
            barPositionMusic: t.bar_position.map_or(0.0, Beat::get),
            cycleStartMusic: cycle_start,
            cycleEndMusic: cycle_end,
            tempo: t.tempo.map_or(120.0, Bpm::get),
            timeSigNumerator: num,
            timeSigDenominator: den,
            chord,
            smpteOffsetSubframes: subframes,
            frameRate: RawFrameRate {
                framesPerSecond: rate.frames_per_second,
                flags: u32::from(rate.pull_down) | (u32::from(rate.drop_frame) << 1),
            },
            samplesToNextClock: t.clock.unwrap_or(0),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unnecessary_cast)] // the SDK's enum constants are `c_uint` on unix and `c_int` on Windows
mod tests {
    //! The conversion between the public events and the C ones, and the transport and its context.

    use tutti_vst3_sys::Steinberg::Vst::ProcessContext_::StatesAndFlags_ as sf;

    use super::codec::{Arena, context, decode_into, encode, view};
    use super::*;

    fn note(n: u8) -> NoteNumber {
        NoteNumber::new(n).unwrap()
    }

    fn round_trip(body: EventBody<'_>) {
        let event = Event::new(body)
            .with_bus(1)
            .with_ppq_position(Beat::new(2.5))
            .with_flags(EventFlags::IS_LIVE);
        let channels = [4, 4];
        let mut input = Arena::new(256);
        let raw = encode(&event, 7, &mut input, 2, &channels).expect("the event encodes");
        assert_eq!(raw.sampleOffset, 7);
        let mut stored = Arena::new(256);
        // SAFETY: `raw`'s pointers point into `input`, which is alive and holds what it states.
        let (kept, payload) =
            unsafe { decode_into(&raw, &mut stored, 2, &channels) }.expect("the event decodes");
        assert_eq!(
            view(&kept, payload, &stored),
            Some(event),
            "{:?} comes back as it went",
            event.body
        );
    }

    #[test]
    fn every_kind_of_event_goes_out_and_comes_back_whole() {
        let id = NoteId::new(9);
        let ch = BusChannel::new(3);
        round_trip(EventBody::NoteOn(
            NoteOn::new(ch, note(60), Velocity::new(0.5).unwrap())
                .with_tuning(Tuning::new(-12.5).unwrap())
                .with_length(Samples::new(48))
                .with_note_id(id.unwrap()),
        ));
        round_trip(EventBody::NoteOff(
            NoteOff::new(ch, note(61), Velocity::new(0.25).unwrap())
                .with_tuning(Tuning::new(3.0).unwrap())
                .with_note_id(id.unwrap()),
        ));
        round_trip(EventBody::PolyPressure(
            PolyPressure::new(ch, note(62), Normalized::new(0.75).unwrap())
                .with_note_id(id.unwrap()),
        ));
        round_trip(EventBody::NoteExpression(NoteExpression::new(
            NoteExpressionTypeId::new(3).unwrap(),
            id,
            Normalized::new(0.125).unwrap(),
        )));
        round_trip(EventBody::NoteExpressionInt {
            type_id: NoteExpressionTypeId::new(4).unwrap(),
            note: id,
            value: 1 << 40,
        });
        round_trip(EventBody::NoteExpressionText {
            type_id: NoteExpressionTypeId::new(5).unwrap(),
            note: None,
            text: "vibrato \u{e9}\u{1d11e}",
        });
        round_trip(EventBody::Data {
            kind: DataKind::SysEx,
            bytes: &[0xF0, 0x7E, 0x00, 0xF7],
        });
        round_trip(EventBody::Chord(ChordEvent::new(
            note(60),
            note(48),
            0b1001_0001,
            "C maj",
        )));
        round_trip(EventBody::Scale(ScaleEvent::new(
            note(2),
            0xAB5,
            "D dorian",
        )));
        round_trip(EventBody::LegacyMidiCcOut(LegacyMidiCcOut::new(
            7,
            MidiChannel::new(2).unwrap(),
            U7::new(3).unwrap(),
            U7::new(4).unwrap(),
        )));
    }

    #[test]
    fn a_plugin_event_with_a_wrong_field_is_refused_whole_and_one_that_is_fine_after_it_is_kept() {
        let mut arena = Arena::new(64);
        let mut stored = Arena::new(64);
        let channels = [4];
        let good = Event::new(EventBody::NoteOn(NoteOn::new(
            BusChannel::new(0),
            note(60),
            Velocity::new(0.5).unwrap(),
        )));
        let raw = encode(&good, 0, &mut arena, 1, &channels).unwrap();
        // A chord root above 127.
        let mut chord = raw;
        chord.r#type = tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kChordEvent as u16;
        chord.__field0.chord = tutti_vst3_sys::Steinberg::Vst::ChordEvent {
            root: 200,
            bassNote: 0,
            mask: 0,
            textLen: 0,
            text: std::ptr::null(),
        };
        // SAFETY: no pointer is followed: the text length is 0.
        assert!(unsafe { decode_into(&chord, &mut stored, 1, &channels) }.is_err());
        // A note-expression value with the invalid type id.
        let mut expression = raw;
        expression.r#type =
            tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kNoteExpressionValueEvent as u16;
        expression.__field0.noteExpressionValue =
            tutti_vst3_sys::Steinberg::Vst::NoteExpressionValueEvent {
                typeId: u32::MAX,
                noteId: -1,
                value: 0.5,
            };
        // SAFETY: as above.
        assert!(unsafe { decode_into(&expression, &mut stored, 1, &channels) }.is_err());
        // A NaN tuning.
        let mut nan = raw;
        nan.__field0.noteOn.tuning = f32::NAN;
        // SAFETY: as above.
        assert!(unsafe { decode_into(&nan, &mut stored, 1, &channels) }.is_err());
        // A legacy controller output with a channel above 15, or a value above 127 (a negative `int8`).
        let mut cc = raw;
        cc.r#type =
            tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kLegacyMIDICCOutEvent as u16;
        for (channel, value, value2, ok) in [
            (15, 127, 0, true),
            (16, 0, 0, false),
            (-1, 0, 0, false),
            (0, -1, 0, false),
            (0, 0, -128, false),
        ] {
            cc.__field0.midiCCOut = tutti_vst3_sys::Steinberg::Vst::LegacyMIDICCOutEvent {
                controlNumber: 130,
                channel,
                value,
                value2,
            };
            // SAFETY: as above.
            let decoded = unsafe { decode_into(&cc, &mut stored, 1, &channels) };
            assert_eq!(
                decoded.is_ok(),
                ok,
                "channel {channel}, value {value}, value2 {value2}"
            );
        }
        // The good one is kept.
        // SAFETY: as above.
        assert!(unsafe { decode_into(&raw, &mut stored, 1, &channels) }.is_ok());
    }

    #[test]
    fn a_data_event_that_states_more_bytes_than_the_arena_holds_is_refused_before_it_is_read() {
        let mut stored = Arena::new(8);
        // SAFETY: `Event` is plain integers, floats and pointers: all-zero is a valid value.
        let mut raw: tutti_vst3_sys::Steinberg::Vst::Event = unsafe { std::mem::zeroed() };
        raw.r#type = tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kDataEvent as u16;
        // A size far past the arena, over a pointer that is not readable: the size is checked first.
        raw.__field0.data = tutti_vst3_sys::Steinberg::Vst::DataEvent {
            size: u32::MAX,
            r#type: 0,
            bytes: std::ptr::dangling(),
        };
        // SAFETY: the pointer is never followed: the size is refused first.
        let refusal = unsafe { decode_into(&raw, &mut stored, 1, &[1]) };
        assert!(refusal.is_err());
    }

    #[test]
    fn the_context_carries_every_field_of_the_transport_with_its_validity_flag() {
        let mut t = Transport::new();
        t.playing = true;
        t.cycle_active = true;
        t.recording = true;
        t.project_time_samples = 12_345;
        t.project_time_music = Some(Beat::new(8.5));
        t.bar_position = Some(Beat::new(8.0));
        t.cycle = Some(LoopRange::new(Beat::new(4.0), Beat::new(12.0)).unwrap());
        t.tempo = Some(Bpm::new(133.0).unwrap());
        t.time_signature = Some(TimeSignature::new(
            SignatureNumber::new(7).unwrap(),
            SignatureNumber::new(8).unwrap(),
        ));
        t.smpte = Some(Smpte::new(90, FrameRate::new(29)));
        t.clock = Some(-17);
        t.chord = Some(TransportChord::new(
            note(60),
            note(62),
            ChordMask::new(0x0FFF).unwrap(),
        ));
        let c = context(&t, 44_100.0, Some(99), Some(54_321)).unwrap();
        for flag in [
            sf::kPlaying,
            sf::kCycleActive,
            sf::kRecording,
            sf::kSystemTimeValid,
            sf::kContTimeValid,
            sf::kProjectTimeMusicValid,
            sf::kBarPositionValid,
            sf::kCycleValid,
            sf::kTempoValid,
            sf::kTimeSigValid,
            sf::kSmpteValid,
            sf::kClockValid,
            sf::kChordValid,
        ] {
            assert_ne!(c.state & flag as u32, 0, "flag {}", flag as u32);
        }
        assert_eq!(c.sampleRate, 44_100.0);
        assert_eq!(c.projectTimeSamples, 12_345);
        assert_eq!(c.systemTime, 99);
        assert_eq!(c.continousTimeSamples, 54_321);
        assert_eq!(c.projectTimeMusic, 8.5);
        assert_eq!(c.barPositionMusic, 8.0);
        assert_eq!((c.cycleStartMusic, c.cycleEndMusic), (4.0, 12.0));
        assert_eq!(c.tempo, 133.0);
        assert_eq!((c.timeSigNumerator, c.timeSigDenominator), (7, 8));
        assert_eq!(c.smpteOffsetSubframes, 90);
        assert_eq!(c.frameRate.framesPerSecond, 29);
        assert_eq!(c.samplesToNextClock, -17);
        assert_eq!(
            (c.chord.keyNote, c.chord.rootNote, c.chord.chordMask),
            (60, 62, 0x0FFF),
            "the chord mask is its 12 bits"
        );
    }

    #[test]
    fn a_position_that_is_not_finite_is_refused_where_it_is_sent() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut t = Transport::new();
            t.project_time_music = Some(Beat::new(bad));
            assert!(
                context(&t, 48_000.0, Some(1), None).is_none(),
                "project time {bad}"
            );
            let mut t = Transport::new();
            t.bar_position = Some(Beat::new(bad));
            assert!(
                context(&t, 48_000.0, Some(1), None).is_none(),
                "bar position {bad}"
            );
            assert!(LoopRange::new(Beat::new(bad), Beat::new(1.0)).is_none());
            assert!(LoopRange::new(Beat::new(0.0), Beat::new(bad)).is_none());
            let event = Event::new(EventBody::NoteOff(NoteOff::new(
                BusChannel::new(0),
                NoteNumber::new(60).unwrap(),
                Velocity::new(0.0).unwrap(),
            )))
            .with_ppq_position(Beat::new(bad));
            let mut arena = Arena::new(64);
            assert!(encode(&event, 0, &mut arena, 1, &[4]).is_err(), "ppq {bad}");
        }
        assert!(
            LoopRange::new(Beat::new(2.0), Beat::new(2.0)).is_some(),
            "an empty cycle is a range"
        );
    }

    #[test]
    fn a_time_signature_reaches_the_context_whole_and_an_absent_one_is_four_four_without_its_flag()
    {
        let big = SignatureNumber::new(i32::MAX).unwrap();
        let mut t = Transport::new();
        t.time_signature = Some(TimeSignature::new(big, SignatureNumber::new(1).unwrap()));
        let c = context(&t, 48_000.0, Some(1), Some(54_321)).unwrap();
        assert_eq!((c.timeSigNumerator, c.timeSigDenominator), (i32::MAX, 1));
        let c = context(&Transport::new(), 48_000.0, Some(1), None).unwrap();
        assert_eq!((c.timeSigNumerator, c.timeSigDenominator), (4, 4));
        assert_eq!(c.state & sf::kTimeSigValid as u32, 0);
    }

    #[test]
    fn a_frame_rate_sends_its_pull_down_and_drop_flags_and_an_absent_field_sets_no_flag() {
        for (pull_down, drop_frame, flags) in [
            (false, false, 0),
            (true, false, 1),
            (false, true, 2),
            (true, true, 3),
        ] {
            let mut t = Transport::new();
            let mut rate = FrameRate::new(30);
            rate.pull_down = pull_down;
            rate.drop_frame = drop_frame;
            t.smpte = Some(Smpte::new(0, rate));
            assert_eq!(
                context(&t, 48_000.0, Some(1), None)
                    .unwrap()
                    .frameRate
                    .flags,
                flags
            );
        }
        let c = context(&Transport::new(), 48_000.0, Some(1), None).unwrap();
        assert_ne!(c.state & sf::kSystemTimeValid as u32, 0, "the binding's");
        let valid = [
            sf::kContTimeValid,
            sf::kProjectTimeMusicValid,
            sf::kBarPositionValid,
            sf::kCycleValid,
            sf::kTempoValid,
            sf::kTimeSigValid,
            sf::kSmpteValid,
            sf::kClockValid,
            sf::kChordValid,
        ];
        assert!(valid.iter().all(|&f| c.state & f as u32 == 0));
    }
}

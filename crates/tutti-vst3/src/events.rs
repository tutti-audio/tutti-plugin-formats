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

#[allow(clippy::unnecessary_cast)]
// the SDK's enum constants are `c_uint` on unix and `c_int` on Windows
pub(crate) mod codec;

#[cfg(test)]
#[allow(clippy::unnecessary_cast)]
// the SDK's enum constants are `c_uint` on unix and `c_int` on Windows
mod tests;

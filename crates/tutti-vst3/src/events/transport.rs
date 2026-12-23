//! The clock a block tells the plugin: [`Transport`], and what a plugin asks of it.

use bitflags::bitflags;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{Beat, Bpm, Unit};

// Named by the docs.
#[cfg(doc)]
use super::ChordEvent;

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

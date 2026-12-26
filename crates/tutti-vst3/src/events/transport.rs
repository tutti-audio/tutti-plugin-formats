//! The clock a block tells the plugin: [`Transport`], and what a plugin asks of it.

use bitflags::bitflags;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{Beat, Bpm, Unit};

bitflags! {
    /// Which parts of the transport a plugin says it needs (`IProcessContextRequirements`).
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

/// Which notes a transport chord contains: one bit per semitone above the root (`kChordMask`).
///
/// Only the lower 12 bits are used.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ChordMask;
///
/// let major = ChordMask::new(0b1001_0001).ok_or("mask")?;
/// assert_eq!(major.get(), 0x91);
/// assert!(ChordMask::new(0x1000).is_none());
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Unit)]
#[unit(range(bits = 12))]
#[unit(Serde(feature = "serde"))]
pub struct ChordMask(u16);

/// The chord the song is on at this point (`ProcessContext::Chord`).
///
/// It is part of the [`Transport`], and is not the [`ChordEvent`] of an event list. Its mask has no
/// bit for the key note, which is always present.
///
/// [`ChordEvent`]: super::ChordEvent
///
/// # Examples
///
/// ```
/// use tutti_vst3::{ChordMask, TransportChord};
/// use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
///
/// let c = NoteNumber::new(60).ok_or("note")?;
/// let chord = TransportChord::new(c, c, ChordMask::new(0b1001_0001).ok_or("mask")?);
/// assert_eq!(chord.root_note, c);
/// # Ok::<(), &str>(())
/// ```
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
    /// Creates a chord. See [`TransportChord`] for an example.
    #[must_use]
    pub const fn new(key_note: NoteNumber, root_note: NoteNumber, mask: ChordMask) -> Self {
        Self {
            key_note,
            root_note,
            mask,
        }
    }
}

/// A video frame rate, for syncing to picture (SMPTE; `FrameRate`).
///
/// # Examples
///
/// NTSC's 29.97 frames per second is 30, slowed by the "pull-down" factor:
///
/// ```
/// use tutti_vst3::{FrameRate, Smpte};
///
/// let mut rate = FrameRate::new(30);
/// rate.pull_down = true;
/// assert!(!rate.drop_frame);
///
/// let smpte = Smpte::new(80, rate); // one frame (80 subframes) in
/// assert_eq!(smpte.offset_subframes, 80);
/// ```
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
    /// Creates a rate of `frames_per_second`, with neither pull-down nor drop-frame.
    ///
    /// See [`FrameRate`] for an example.
    #[must_use]
    pub const fn new(frames_per_second: u32) -> Self {
        Self {
            frames_per_second,
            pull_down: false,
            drop_frame: false,
        }
    }
}

/// One number of a [`TimeSignature`]: a whole number greater than 0.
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

/// A time signature: how many beats are in a bar, and which note value is a beat.
///
/// # Examples
///
/// A waltz, three quarter notes to the bar:
///
/// ```
/// use tutti_vst3::{SignatureNumber, TimeSignature};
///
/// let three = SignatureNumber::new(3).ok_or("3")?;
/// let four = SignatureNumber::new(4).ok_or("4")?;
/// let waltz = TimeSignature::new(three, four);
/// assert_eq!((waltz.numerator.get(), waltz.denominator.get()), (3, 4));
/// # Ok::<(), &str>(())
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
    /// Creates the signature `numerator`/`denominator`. See [`TimeSignature`] for an example.
    #[must_use]
    pub const fn new(numerator: SignatureNumber, denominator: SignatureNumber) -> Self {
        Self {
            numerator,
            denominator,
        }
    }
}

/// The loop the transport is cycling over, from a start to an end in quarter notes.
///
/// The header (`ivstprocesscontext.h`) gives no order, but a loop that ends before it starts is no
/// range, so [`new`](Self::new) refuses it, as it does a bound that is not finite. An empty loop
/// (`start == end`) is a range.
///
/// # Examples
///
/// A loop over bars 2 and 3 of 4/4:
///
/// ```
/// use tutti_vst3::LoopRange;
/// use tutti_vst3::tutti_units::Beat;
///
/// let cycle = LoopRange::new(Beat::new(4.0), Beat::new(12.0)).ok_or("range")?;
/// assert_eq!((cycle.start().get(), cycle.end().get()), (4.0, 12.0));
/// assert!(LoopRange::new(Beat::new(12.0), Beat::new(4.0)).is_none());
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "LoopWire", into = "LoopWire"))]
pub struct LoopRange {
    start: Beat,
    end: Beat,
}

impl LoopRange {
    /// Creates the loop from `start` to `end`, or `None` if `end` is before `start` or a bound is
    /// not finite.
    ///
    /// See [`LoopRange`] for an example.
    #[must_use]
    pub fn new(start: Beat, end: Beat) -> Option<Self> {
        (start.get().is_finite() && end.get().is_finite() && start <= end)
            .then_some(Self { start, end })
    }

    /// Returns where the loop starts. See [`LoopRange`] for an example.
    #[must_use]
    pub const fn start(self) -> Beat {
        self.start
    }

    /// Returns where the loop ends. See [`LoopRange`] for an example.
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

/// A position in video time (SMPTE): an offset in subframes and a frame rate.
///
/// See [`FrameRate`] for an example.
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
    /// Creates the position `offset_subframes` at `rate`. See [`FrameRate`] for an example.
    #[must_use]
    pub const fn new(offset_subframes: i32, rate: FrameRate) -> Self {
        Self {
            offset_subframes,
            rate,
        }
    }
}

/// Where the song is: tempo, position, whether it is playing (`ProcessContext`).
///
/// The *transport* is the part of an audio program that plays, stops and keeps time. You give one
/// with each block ([`Process::transport`](crate::Process::transport)). Each optional field is sent
/// to the plugin only when it is `Some`, with its validity flag set.
///
/// The sample rate (the setup's) and the system time (strictly increasing from one block to the
/// next) are filled in by `process`, so the app cannot write a wrong one. A plugin whose
/// `IProcessContextRequirements` leaves the system time out is sent none.
///
/// # Examples
///
/// A song playing at 120 beats per minute, one second (48000 frames) in:
///
/// ```
/// use tutti_vst3::{SignatureNumber, Smpte, FrameRate, TimeSignature, Transport};
/// use tutti_vst3::{ChordMask, LoopRange, TransportChord};
/// use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
/// use tutti_vst3::tutti_units::{Beat, Bpm};
///
/// let four = SignatureNumber::new(4).ok_or("4")?;
/// let c = NoteNumber::new(60).ok_or("note")?;
/// let transport = Transport::new()
///     .with_playing(true)
///     .with_project_time_samples(48_000)
///     .with_project_time_music(Beat::new(2.0)) // two beats per second
///     .with_bar_position(Beat::new(0.0))
///     .with_tempo(Bpm::new(120.0).ok_or("tempo")?)
///     .with_time_signature(TimeSignature::new(four, four))
///     .with_cycle(LoopRange::new(Beat::new(0.0), Beat::new(8.0)).ok_or("loop")?)
///     .with_cycle_active(true)
///     .with_recording(false)
///     .with_smpte(Smpte::new(0, FrameRate::new(25)))
///     .with_clock(0)
///     .with_chord(TransportChord::new(c, c, ChordMask::new(0b1001_0001).ok_or("mask")?));
///
/// assert!(transport.playing && transport.cycle_active && !transport.recording);
/// assert_eq!(transport.project_time_samples, 48_000);
/// // A new transport is stopped and has no optional fields.
/// assert!(!Transport::new().playing);
/// assert_eq!(Transport::new().tempo, None);
/// # Ok::<(), &str>(())
/// ```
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
    /// Creates a stopped transport at project time 0, with every optional field absent.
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

    /// Sets the project time in samples (frames from the start). See [`Transport`] for an example.
    #[must_use]
    pub const fn with_project_time_samples(mut self, samples: i64) -> Self {
        self.project_time_samples = samples;
        self
    }

    /// Sets whether the transport is playing. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    /// Sets whether the loop is on. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_cycle_active(mut self, cycle_active: bool) -> Self {
        self.cycle_active = cycle_active;
        self
    }

    /// Sets whether the transport is recording. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    /// Sets the project time in quarter notes. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_project_time_music(mut self, beat: Beat) -> Self {
        self.project_time_music = Some(beat);
        self
    }

    /// Sets where the current bar starts, in quarter notes. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_bar_position(mut self, beat: Beat) -> Self {
        self.bar_position = Some(beat);
        self
    }

    /// Sets the loop's start and end. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_cycle(mut self, cycle: LoopRange) -> Self {
        self.cycle = Some(cycle);
        self
    }

    /// Sets the tempo. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_tempo(mut self, tempo: Bpm) -> Self {
        self.tempo = Some(tempo);
        self
    }

    /// Sets the time signature. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_time_signature(mut self, time_signature: TimeSignature) -> Self {
        self.time_signature = Some(time_signature);
        self
    }

    /// Sets the video position. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_smpte(mut self, smpte: Smpte) -> Self {
        self.smpte = Some(smpte);
        self
    }

    /// Sets how many samples remain before the next MIDI clock (24 per quarter note). Signed.
    ///
    /// See [`Transport`] for an example.
    #[must_use]
    pub const fn with_clock(mut self, samples: i32) -> Self {
        self.clock = Some(samples);
        self
    }

    /// Sets the current chord. See [`Transport`] for an example.
    #[must_use]
    pub const fn with_chord(mut self, chord: TransportChord) -> Self {
        self.chord = Some(chord);
        self
    }
}

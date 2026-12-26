use bitflags::bitflags;
use tutti_music::TimeSignature;
use tutti_units::{Beat, Bpm, LoopRange, Samples};

/// Where the music is at the first frame of a block (`AUHostMusicalContextBlock`).
///
/// A unit with tempo-synced effects reads this. A beat here is a quarter note.
///
/// # Examples
///
/// The start of a song at 120 beats per minute in 4/4, rendered at 48 kHz:
///
/// ```
/// use tutti_au::MusicalContext;
/// use tutti_au::tutti_music::TimeSignature;
/// use tutti_au::tutti_units::{Beat, Bpm, Samples};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
///
/// let start = MusicalContext {
///     tempo: Bpm::new(120.0).ok_or("a tempo")?,
///     time_signature: TimeSignature::from_numbers(4, 4).ok_or("a signature")?,
///     beat_position: Beat::new(0.0),
///     samples_to_next_beat: Samples::ZERO, // the block starts on a beat
///     measure_downbeat: Beat::new(0.0),
/// };
/// # let _ = start;
/// # Ok(())
/// # }
/// ```
///
/// Give it to [`Process::musical_context`](crate::Process::musical_context).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MusicalContext {
    /// The tempo.
    pub tempo: Bpm,
    /// The time signature.
    pub time_signature: TimeSignature,
    /// The position of the block's first frame.
    pub beat_position: Beat,
    /// How far after the block's first frame the next beat falls; zero when it falls on it.
    pub samples_to_next_beat: Samples,
    /// Where the current measure began.
    pub measure_downbeat: Beat,
}

bitflags! {
    /// What the host's transport (play, stop, record, loop) is doing (`AUHostTransportStateFlags`).
    ///
    /// # Examples
    ///
    /// A transport that has just started playing:
    ///
    /// ```
    /// use tutti_au::TransportFlags;
    ///
    /// let flags = TransportFlags::CHANGED | TransportFlags::MOVING;
    /// assert!(flags.contains(TransportFlags::MOVING));
    /// assert!(!flags.contains(TransportFlags::RECORDING));
    /// ```
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct TransportFlags: usize {
        /// The transport started, stopped or jumped since the block before.
        ///
        /// A unit that does not ask in this block is told when it next does.
        const CHANGED = 1;
        /// The transport is moving.
        const MOVING = 2;
        /// The host is recording, or is ready to.
        const RECORDING = 4;
        /// The host is cycling.
        const CYCLING = 8;
    }
}

/// The host's transport at the first frame of a block (`AUHostTransportStateBlock`).
///
/// # Examples
///
/// Playing from the start, with no cycle:
///
/// ```
/// use tutti_au::{TransportFlags, TransportState};
///
/// let playing = TransportState {
///     flags: TransportFlags::MOVING,
///     sample_position: 0,
///     cycle: None,
/// };
/// # let _ = playing;
/// ```
///
/// Give it to [`Process::transport_state`](crate::Process::transport_state).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TransportState {
    /// What it is doing.
    pub flags: TransportFlags,
    /// The position on the host's timeline, in samples.
    pub sample_position: i64,
    /// Where the cycle (the loop) starts and ends; a unit reads zeros for `None`.
    pub cycle: Option<LoopRange>,
}

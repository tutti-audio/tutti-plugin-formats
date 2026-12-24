use bitflags::bitflags;
use tutti_music::TimeSignature;
use tutti_units::{Beat, Bpm, LoopRange, Samples};

/// Tempo, time signature and position in the music at the first frame of a block (`AUHostMusicalContextBlock`).
///
/// A beat here is a quarter note.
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
    /// What the host's transport is doing (`AUHostTransportStateFlags`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct TransportFlags: usize {
        /// The transport started, stopped or jumped since the block before. A unit that does not ask in this block is
        /// told when it next does.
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
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TransportState {
    /// What it is doing.
    pub flags: TransportFlags,
    /// The position on the host's timeline, in samples.
    pub sample_position: i64,
    /// The cycle's start and end; a unit reads zeros for `None`.
    pub cycle: Option<LoopRange>,
}

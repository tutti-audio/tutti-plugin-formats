use tutti_param::ParamId;
use tutti_units::{Normalized, Samples};

/// One point of a parameter's change: its value at a frame of the block.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParamPoint {
    /// The frame in the block, `0..frames` (a block of no frames takes offset 0).
    pub offset: Samples,
    /// The value, normalized.
    pub value: Normalized,
}

impl ParamPoint {
    /// A point at `offset` frames into the block.
    #[must_use]
    pub const fn new(offset: Samples, value: Normalized) -> Self {
        Self { offset, value }
    }
}

/// One parameter's changes in a block (`IParamValueQueue`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ParamQueue<'a> {
    /// The parameter.
    pub id: ParamId,
    /// The points, sorted by offset (two points may share one: a jump).
    pub points: &'a [ParamPoint],
}

impl<'a> ParamQueue<'a> {
    /// A queue of `points` for the parameter `id`.
    #[must_use]
    pub const fn new(id: ParamId, points: &'a [ParamPoint]) -> Self {
        Self { id, points }
    }
}

/// What a block's parameter change lists can hold, reserved at activation so the audio thread allocates nothing.
/// One bounds the app's input queues, or the plugin's output queues (see
/// [`BlockCapacity`](crate::BlockCapacity); [`OutChanges::with_capacity`](crate::OutChanges::with_capacity)
/// takes one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChangeCapacity {
    /// The parameters that change in one block.
    pub queues: usize,
    /// The points of one parameter in one block.
    pub points: usize,
}

impl ChangeCapacity {
    /// A capacity of `queues` parameters of `points` points each.
    #[must_use]
    pub const fn new(queues: usize, points: usize) -> Self {
        Self { queues, points }
    }
}

impl Default for ChangeCapacity {
    /// 128 parameters of 64 points.
    fn default() -> Self {
        Self::new(128, 64)
    }
}

//! `ivstparameterchanges.h`: the parameter values that change during a block.
//!
//! A [`ParamQueue`] is one parameter's changes in a block: points sorted by offset, one queue per id. The
//! points are VST 3's: a point at offset 0 may be left out, a constant slope sends only the last sample's value,
//! and a jump is two points. The binding copies the app's queues into the objects the plugin sees, so the queues
//! are borrowed for the call only. [`OutChanges`](crate::process::OutChanges) reads the queues the plugin wrote.
//!
//! # Using it
//!
//! A block's [`in_changes`](crate::process::Process::in_changes) is a slice of queues. `process` refuses the
//! block with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput), before the plugin is called, when
//!
//! - more queues than [`ChangeCapacity::queues`] are given, or a queue has more points than
//!   [`ChangeCapacity::points`] (the capacity reserved at activation);
//! - a queue names an id the plugin does not export, or two queues name one id;
//! - a queue's points are not sorted by offset (equal offsets are allowed), or a point's offset is not inside the
//!   block.
//!
//! The values are [`Normalized`]: `0..=1` by construction.
//!
//! ```
//! use tutti_vst3::param_changes::{ParamPoint, ParamQueue};
//! use tutti_vst3::tutti_units::Normalized;
//! use tutti_vst3::tutti_param::ParamId;
//!
//! let points = [ParamPoint::new(0, Normalized::new(0.25).unwrap())];
//! let queue = ParamQueue::new(ParamId::new(7), &points);
//! assert_eq!(queue.points.len(), 1);
//! ```

use tutti_param::ParamId;
use tutti_units::Normalized;

/// One point of a parameter's change: its value at a frame of the block.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParamPoint {
    /// The frame in the block, `0..frames` (a block of no frames takes offset 0).
    pub offset: u32,
    /// The value, normalized.
    pub value: Normalized,
}

impl ParamPoint {
    /// A point at `offset` frames into the block.
    #[must_use]
    pub const fn new(offset: u32, value: Normalized) -> Self {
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
/// It bounds the app's input queues and the plugin's output queues alike
/// ([`OutChanges::with_capacity`](crate::process::OutChanges::with_capacity) takes one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChangeCapacity {
    /// The parameters that change in one block, in each direction.
    pub queues: usize,
    /// The points of one parameter in one block, in each direction.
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

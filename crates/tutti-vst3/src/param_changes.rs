use tutti_param::ParamId;
use tutti_units::{Normalized, Samples};

/// A parameter's value at one moment within a block.
///
/// A *parameter* is a setting of the plugin, such as a gain knob. A *block* is the chunk of audio
/// processed in one call, and a *frame* is one sample per channel. The value is *normalized*: from
/// 0 to 1 across the parameter's whole range.
///
/// # Examples
///
/// A knob that moves from a quarter to three quarters over a 64-frame block:
///
/// ```
/// use tutti_vst3::{ParamPoint, ParamQueue};
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_units::{Normalized, Samples};
///
/// let points = [
///     ParamPoint::new(Samples::new(0), Normalized::new(0.25).ok_or("value")?),
///     ParamPoint::new(Samples::new(63), Normalized::new(0.75).ok_or("value")?),
/// ];
/// let queue = ParamQueue::new(ParamId::new(7), &points);
/// assert_eq!(queue.points.len(), 2);
/// assert_eq!(queue.points[1].offset, Samples::new(63));
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParamPoint {
    /// The frame in the block, from 0 to one less than the block's length (0 for a block of no
    /// frames).
    pub offset: Samples,
    /// The value, normalized.
    pub value: Normalized,
}

impl ParamPoint {
    /// Creates a point at `offset` frames into the block. See [`ParamPoint`] for an example.
    #[must_use]
    pub const fn new(offset: Samples, value: Normalized) -> Self {
        Self { offset, value }
    }
}

/// The changes of one parameter within a block (`IParamValueQueue`).
///
/// A block takes a slice of these as [`Process::in_changes`](crate::Process::in_changes). See
/// [`ParamPoint`] for an example.
///
/// One queue per id, its points sorted by offset. The points are VST 3's: a point at offset 0 may
/// be left out, a constant slope sends only the last sample's value, and a jump is two points. The
/// binding copies your queues into the objects the plugin sees, so they are borrowed for the call
/// only. [`OutChanges`](crate::OutChanges) reads the queues the plugin wrote.
///
/// [`process`](crate::Processing::process) refuses the block with
/// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput), before the plugin is called, when:
///
/// - more queues than [`ChangeCapacity::queues`] are given, or a queue has more points than
///   [`ChangeCapacity::points`] (the capacity reserved at activation);
/// - a queue names an id the plugin does not export, or two queues name one id;
/// - a queue's points are not sorted by offset (equal offsets are allowed), or a point's offset is
///   not inside the block.
///
/// The header is `ivstparameterchanges.h`.
///
/// # Examples
///
/// One queue for parameter 7, with one point:
///
/// ```
/// use tutti_vst3::{ParamPoint, ParamQueue};
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_units::{Normalized, Samples};
///
/// let points = [ParamPoint::new(Samples::new(0), Normalized::new(0.25).ok_or("value")?)];
/// let queue = ParamQueue::new(ParamId::new(7), &points);
/// assert_eq!(queue.points.len(), 1);
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ParamQueue<'a> {
    /// The parameter.
    pub id: ParamId,
    /// The points, sorted by offset. Two may share an offset, which is a jump.
    pub points: &'a [ParamPoint],
}

impl<'a> ParamQueue<'a> {
    /// Creates the changes of the parameter `id`. See [`ParamPoint`] for an example.
    #[must_use]
    pub const fn new(id: ParamId, points: &'a [ParamPoint]) -> Self {
        Self { id, points }
    }
}

/// How many parameter changes a block's lists can contain.
///
/// The lists are allocated at activation, so that the audio thread allocates nothing. One value
/// bounds the app's input lists and one the plugin's output lists (see
/// [`BlockCapacity`](crate::BlockCapacity)).
/// [`OutChanges::with_capacity`](crate::OutChanges::with_capacity) takes one.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ChangeCapacity;
///
/// let small = ChangeCapacity::new(8, 16);
/// assert_eq!((small.queues, small.points), (8, 16));
/// // The default is room for 128 parameters of 64 points each.
/// assert_eq!(ChangeCapacity::default(), ChangeCapacity::new(128, 64));
/// ```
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
    /// Creates a capacity of `queues` parameters with `points` points each.
    ///
    /// See [`ChangeCapacity`] for an example.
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

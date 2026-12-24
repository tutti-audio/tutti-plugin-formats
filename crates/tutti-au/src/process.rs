use std::cell::Cell;
use std::fmt;
use std::mem::{offset_of, size_of};
use std::ptr::{self, NonNull};
use std::sync::Arc;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2_audio_toolbox::{
    AUAudioUnit, AUAudioUnitStatus, AudioUnitRenderActionFlags, kAudioUnitErr_InvalidElement,
    kAudioUnitErr_TooManyFramesToProcess,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioTimeStamp, AudioTimeStampFlags, SMPTETime, SMPTETimeFlags,
    SMPTETimeType,
};
use tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_rt_lock::Mutex;
use tutti_rt_scope::{ControlDrop, RealtimeScope};
use tutti_units::{Frame, Samples};

use crate::error::{Error, ErrorKind};
use crate::plugin::{Inactive, Plugin};

type PullInput = dyn Fn(
    NonNull<AudioUnitRenderActionFlags>,
    NonNull<AudioTimeStamp>,
    u32,
    isize,
    NonNull<AudioBufferList>,
) -> AUAudioUnitStatus;

type Render = dyn Fn(
    NonNull<AudioUnitRenderActionFlags>,
    NonNull<AudioTimeStamp>,
    u32,
    isize,
    NonNull<AudioBufferList>,
    *mut DynBlock<PullInput>,
) -> AUAudioUnitStatus;

/// One output of a block: the channels to fill, and whether the unit left them silent.
#[derive(Debug)]
#[non_exhaustive]
pub struct AudioBufferMut<'a> {
    /// The channels, as many as the bus has, or none for a bus that is not rendered.
    pub planes: PlanesMut<'a, f32>,
    /// Set by [`Processor::process`]: the unit said that this output is silent
    /// (`kAudioUnitRenderAction_OutputIsSilence`). Its samples are then zero.
    pub silent: bool,
}

impl<'a> From<PlanesMut<'a, f32>> for AudioBufferMut<'a> {
    fn from(planes: PlanesMut<'a, f32>) -> Self {
        Self {
            planes,
            silent: false,
        }
    }
}

/// One block for [`Processor::process`].
///
/// The inputs and outputs are listed by bus, one entry for each bus of the plugin. An input with no channels has
/// nothing connected, and the unit reads silence from it; an output with no channels is not rendered.
#[derive(Debug)]
pub struct Process<'a, 'b, 'c> {
    frames: Samples,
    sample_time: Frame,
    host_time: Option<u64>,
    inputs: &'a [Planes<'c, f32>],
    outputs: Option<&'b mut [AudioBufferMut<'c>]>,
}

impl<'a, 'b, 'c> Process<'a, 'b, 'c> {
    /// A block of `frames` that starts at `sample_time`, with no audio.
    ///
    /// A unit takes the sample time for a running count: the next block starts `frames` later.
    #[must_use]
    pub fn new(frames: Samples, sample_time: Frame) -> Self {
        Self {
            frames,
            sample_time,
            host_time: None,
            inputs: &[],
            outputs: None,
        }
    }

    /// When the block's first frame reaches the audio device, in the ticks of `mach_absolute_time`.
    #[must_use]
    pub fn host_time(mut self, ticks: u64) -> Self {
        self.host_time = Some(ticks);
        self
    }

    /// The audio of each input bus.
    #[must_use]
    pub fn audio_inputs(mut self, inputs: &'a [Planes<'c, f32>]) -> Self {
        self.inputs = inputs;
        self
    }

    /// Where the audio of each output bus goes.
    #[must_use]
    pub fn audio_outputs(mut self, outputs: &'b mut [AudioBufferMut<'c>]) -> Self {
        self.outputs = Some(outputs);
        self
    }

    fn time_stamp(&self) -> AudioTimeStamp {
        let mut flags = AudioTimeStampFlags::SampleTimeValid;
        if self.host_time.is_some() {
            flags |= AudioTimeStampFlags::HostTimeValid;
        }
        AudioTimeStamp {
            mSampleTime: self.sample_time.get() as f64,
            mHostTime: self.host_time.unwrap_or(0),
            mRateScalar: 0.0,
            mWordClockTime: 0,
            mSMPTETime: SMPTETime {
                mSubframes: 0,
                mSubframeDivisor: 0,
                mCounter: 0,
                mType: SMPTETimeType(0),
                mFlags: SMPTETimeFlags(0),
                mHours: 0,
                mMinutes: 0,
                mSeconds: 0,
                mFrames: 0,
            },
            mFlags: flags,
            mReserved: 0,
        }
    }
}

/// An `AudioBufferList` of one buffer per channel, in memory of its own.
struct BufferList {
    /// Whole lists, for the alignment; the buffers after the first use the memory of the later elements.
    memory: Box<[AudioBufferList]>,
    channels: usize,
}

impl BufferList {
    fn new(channels: ChannelCount) -> Self {
        let channels = channels.count();
        let bytes = offset_of!(AudioBufferList, mBuffers) + channels * size_of::<AudioBuffer>();
        let empty = AudioBufferList {
            mNumberBuffers: 0,
            mBuffers: [AudioBuffer {
                mNumberChannels: 0,
                mDataByteSize: 0,
                mData: ptr::null_mut(),
            }],
        };
        let len = bytes.div_ceil(size_of::<AudioBufferList>()).max(1);
        Self {
            memory: vec![empty; len].into_boxed_slice(),
            channels,
        }
    }

    /// Points the list at one plane of `frames` samples per channel.
    fn fill(
        &mut self,
        planes: impl Iterator<Item = *mut f32>,
        frames: u32,
    ) -> NonNull<AudioBufferList> {
        let list = NonNull::from(&mut *self.memory).cast::<AudioBufferList>();
        // SAFETY: the memory has room for the header and `channels` buffers, and `list` points to the whole of it.
        unsafe {
            (*list.as_ptr()).mNumberBuffers = self.channels as u32;
            let first = buffers(list);
            for (index, plane) in planes.take(self.channels).enumerate() {
                first.add(index).write(AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: frames * size_of::<f32>() as u32,
                    mData: plane.cast(),
                });
            }
        }
        list
    }
}

/// The first buffer of a list; the others follow it.
fn buffers(list: NonNull<AudioBufferList>) -> *mut AudioBuffer {
    list.as_ptr()
        .wrapping_byte_add(offset_of!(AudioBufferList, mBuffers))
        .cast()
}

/// The inputs of the block being rendered, for the block the unit pulls them with.
#[derive(Clone, Copy)]
struct Inputs {
    /// One per input bus.
    planes: *const [Planes<'static, f32>],
    frames: u32,
}

/// What the pull block reads.
struct Feed {
    /// The current block's inputs, and `None` outside [`Rendering::render`].
    current: Cell<Option<Inputs>>,
    /// For each bus, a plane per channel of the most frames a block has: what the unit gets when it brings no
    /// buffers of its own. It may write there, so the caller's inputs are never handed out.
    scratch: Box<[Box<[Cell<f32>]>]>,
    max_frames: usize,
}

impl Feed {
    /// Answers a pull of `frames` from input `bus`.
    ///
    /// # Safety
    ///
    /// `list` is a buffer list whose non-null buffers hold their byte size, and the call is made during
    /// [`Rendering::render`], on its thread.
    unsafe fn pull(
        &self,
        flags: NonNull<AudioUnitRenderActionFlags>,
        frames: u32,
        bus: isize,
        list: NonNull<AudioBufferList>,
    ) -> AUAudioUnitStatus {
        let Some((bus, scratch)) = usize::try_from(bus)
            .ok()
            .and_then(|bus| Some((bus, self.scratch.get(bus)?)))
        else {
            return kAudioUnitErr_InvalidElement;
        };
        let count = frames as usize;
        if count > self.max_frames {
            return kAudioUnitErr_TooManyFramesToProcess;
        }
        let planes = self.current.get().and_then(|inputs| {
            // SAFETY: `render` set the inputs for the length of its call, which this one is inside.
            let planes = unsafe { &*inputs.planes }.get(bus)?;
            (planes.channels() != ChannelCount::EMPTY && frames <= inputs.frames).then_some(*planes)
        });
        // SAFETY: the caller's: the list counts its buffers.
        let channels = unsafe { (*list.as_ptr()).mNumberBuffers } as usize;
        for channel in 0..channels {
            // SAFETY: `channel` is below the list's count.
            let buffer = unsafe { &mut *buffers(list).add(channel) };
            let len = count * size_of::<f32>();
            if buffer.mData.is_null() {
                let Some(own) = scratch.chunks_exact(self.max_frames).nth(channel) else {
                    return kAudioUnitErr_InvalidElement;
                };
                buffer.mData = own.as_ptr().cast_mut().cast();
            } else if (buffer.mDataByteSize as usize) < len {
                return kAudioUnitErr_TooManyFramesToProcess;
            }
            buffer.mNumberChannels = 1;
            buffer.mDataByteSize = len as u32;
            let to = buffer.mData.cast::<f32>();
            match planes.and_then(|planes| planes.get_plane(channel)) {
                // SAFETY: `to` has room for `count` samples (checked above, or a scratch plane of `max_frames`),
                // and the plane holds the block's frames, no fewer than `count`. `copy` allows a unit that
                // pulls into the caller's own output, which may be the memory of the input.
                Some(plane) => unsafe { ptr::copy(plane.as_ptr(), to, count) },
                // SAFETY: as above; all zero bits are 0.0.
                None => unsafe { ptr::write_bytes(to, 0, count) },
            }
        }
        if planes.is_none() {
            // SAFETY: the unit passes its flags, live for the call.
            unsafe {
                *flags.as_ptr() |= AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence
            };
        }
        0
    }
}

/// What a render call needs, made on the main thread by an activation and dropped there when it ends.
pub(crate) struct Rendering {
    unit: Retained<AUAudioUnit>,
    render: RcBlock<Render>,
    pull: RcBlock<PullInput>,
    feed: Arc<Feed>,
    /// For each output bus, the list its channels go in.
    outputs: Box<[BufferList]>,
    input_channels: Box<[ChannelCount]>,
    max_frames: u32,
    offline: bool,
}

// SAFETY: only one thread uses it at a time, the one that holds the slot's lock. What it refers to may move: the
// unit's blocks are made to be called on a render thread, and `Feed` is reached through this value alone (its
// other reference is in `pull`, which only the render block calls, inside `render`).
unsafe impl Send for Rendering {}

impl Rendering {
    pub(crate) fn new(
        plugin: &Plugin<Inactive>,
        unit: &Retained<AUAudioUnit>,
        max_frames: MaxBlock,
    ) -> Result<Self, Error> {
        // SAFETY: a property read on the main thread; the block is retained before anything can release it.
        let render = unsafe { RcBlock::copy(unit.renderBlock()) }.ok_or(Error::new(
            ErrorKind::Malformed,
            "activate: the unit has no render block",
        ))?;
        let input_channels: Box<[_]> = plugin.input_buses().iter().map(|b| b.channels()).collect();
        #[expect(
            clippy::arc_with_non_send_sync,
            reason = "a unit may release the pull block on any thread, so the count is atomic"
        )]
        let feed = Arc::new(Feed {
            current: Cell::new(None),
            scratch: input_channels
                .iter()
                .map(|channels| {
                    vec![Cell::new(0.0); channels.interleaved_len(max_frames.samples())]
                        .into_boxed_slice()
                })
                .collect(),
            max_frames: max_frames.get(),
        });
        let pull = RcBlock::new({
            let feed = Arc::clone(&feed);
            move |flags, _time, frames, bus, list| {
                // SAFETY: the unit calls this inside the render call it was given to, with its own flags and list.
                unsafe { feed.pull(flags, frames, bus, list) }
            }
        });
        Ok(Self {
            unit: Retained::clone(unit),
            render,
            pull,
            feed,
            outputs: plugin
                .output_buses()
                .iter()
                .map(|bus| BufferList::new(bus.channels()))
                .collect(),
            input_channels,
            max_frames: max_frames.get_u32(),
            offline: plugin.is_rendering_offline(),
        })
    }

    /// Checks the block against the activation and gives its number of frames.
    fn check(&self, process: &Process<'_, '_, '_>) -> Result<u32, Error> {
        let invalid = |reason| Err(Error::new(ErrorKind::InvalidInput, reason));
        let frames = match u32::try_from(process.frames.get()) {
            Ok(frames) if (1..=self.max_frames).contains(&frames) => frames,
            _ => {
                return invalid(
                    "process: the block has no frames, or more than the activation allows",
                );
            }
        };
        let outputs = process.outputs.as_deref().unwrap_or_default();
        if process.inputs.len() != self.input_channels.len() || outputs.len() != self.outputs.len()
        {
            return invalid("process: the block has another number of buses than the plugin");
        }
        let fits = |channels: ChannelCount, given: Samples, bus: ChannelCount| {
            channels == ChannelCount::EMPTY || (channels == bus && given == process.frames)
        };
        let inputs_fit = process
            .inputs
            .iter()
            .zip(&self.input_channels)
            .all(|(planes, &bus)| fits(planes.channels(), planes.frames(), bus));
        let outputs_fit = outputs.iter().zip(&self.outputs).all(|(output, list)| {
            let bus = ChannelCount::clamped(list.channels);
            fits(output.planes.channels(), output.planes.frames(), bus)
        });
        if !inputs_fit || !outputs_fit {
            return invalid(
                "process: a buffer has another number of channels or frames than its bus and block",
            );
        }
        Ok(frames)
    }

    fn render(&mut self, process: Process<'_, '_, '_>) -> Result<(), Error> {
        let frames = self.check(&process)?;
        let time = process.time_stamp();
        let _realtime = (!self.offline).then(RealtimeScope::enter);
        #[expect(clippy::unnecessary_cast, reason = "the cast changes the lifetime")]
        self.feed.current.set(Some(Inputs {
            planes: ptr::from_ref(process.inputs) as *const [Planes<'static, f32>],
            frames,
        }));
        // Every output bus is rendered with the same time stamp: that is how a unit knows one block's calls.
        let result = process
            .outputs
            .unwrap_or_default()
            .iter_mut()
            .enumerate()
            .filter(|(_, output)| output.planes.channels() != ChannelCount::EMPTY)
            .try_for_each(|(bus, output)| self.render_bus(bus, output, time, frames));
        self.feed.current.set(None);
        result
    }

    fn render_bus(
        &mut self,
        bus: usize,
        output: &mut AudioBufferMut<'_>,
        mut time: AudioTimeStamp,
        frames: u32,
    ) -> Result<(), Error> {
        let mut flags = AudioUnitRenderActionFlags(0);
        let list = self.outputs[bus].fill(
            output.planes.iter_mut().map(|plane| plane.as_mut_ptr()),
            frames,
        );
        // SAFETY: the resources are allocated, as `Rendering` is taken out of its slot before they are freed. The
        // pointers live for the call, and the list's planes hold `frames` samples each, borrowed mutably.
        let status = self.render.call((
            NonNull::from(&mut flags),
            NonNull::from(&mut time),
            frames,
            bus as isize,
            list,
            RcBlock::as_ptr(&self.pull),
        ));
        if status != 0 {
            return Err(Error::from_code("process: the unit did not render", status));
        }
        output.silent =
            flags.contains(AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence);
        if output.silent {
            output.planes.silence();
            return Ok(());
        }
        for (channel, plane) in output.planes.iter_mut().enumerate() {
            // SAFETY: `channel` is below the number of buffers `fill` wrote.
            let from = unsafe { (*buffers(list).add(channel)).mData }.cast::<f32>();
            // A unit may answer with memory of its own in place of the buffer it was given.
            if !from.is_null() && !ptr::eq(from, plane.as_ptr()) {
                // SAFETY: the unit keeps `frames` samples there until its next render call. They may overlap the
                // plane when the unit swapped the buffers it was given.
                unsafe { ptr::copy(from, plane.as_mut_ptr(), frames as usize) };
            }
        }
        Ok(())
    }
}

/// The place an activation's [`Rendering`] is in, shared by the plugin and its processor. The plugin empties it.
pub(crate) struct Slot(Mutex<Option<Rendering>>);

impl Slot {
    pub(crate) fn new(rendering: Rendering) -> Self {
        Self(Mutex::new_initialized(Some(rendering)))
    }

    /// Ends the activation, waiting for a block in flight. The caller drops what it gets on the main thread.
    pub(crate) fn take(&self) -> Option<Rendering> {
        self.0.lock().take()
    }
}

/// The part of an active plugin that renders, for the audio thread.
///
/// It is `Send`: move it to the thread that renders. Nothing it does allocates, frees or waits. When the plugin is
/// deactivated or dropped it answers [`ErrorKind::Gone`].
pub struct Processor {
    slot: Arc<Slot>,
    _control: ControlDrop<Processor>,
}

impl fmt::Debug for Processor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processor").finish_non_exhaustive()
    }
}

impl Processor {
    pub(crate) fn new(slot: Arc<Slot>) -> Self {
        Self {
            slot,
            _control: ControlDrop::new(),
        }
    }

    fn with<R>(
        &mut self,
        call: impl FnOnce(&mut Rendering) -> Result<R, Error>,
    ) -> Result<R, Error> {
        // Only the deactivating thread ever competes for the lock.
        let mut slot = self.slot.0.try_lock().ok_or(Error::new(
            ErrorKind::Busy,
            "process: the plugin is being deactivated",
        ))?;
        let rendering = slot.as_mut().ok_or(Error::new(
            ErrorKind::Gone,
            "process: the plugin was deactivated",
        ))?;
        call(rendering)
    }

    /// Renders one block: every output bus that has channels, in order.
    ///
    /// Unless the unit [renders offline](Plugin::set_rendering_offline), it runs inside a
    /// [`RealtimeScope`].
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`] for a block that does not fit the plugin's buses or the activation; the unit
    ///   is not called.
    /// - [`ErrorKind::Refused`] with the unit's status when it did not render. What the outputs then hold is not
    ///   stated.
    /// - [`ErrorKind::Invalidated`] when the unit's own process ended.
    /// - [`ErrorKind::Busy`] and [`ErrorKind::Gone`] when the plugin is being or was deactivated.
    pub fn process(&mut self, process: Process<'_, '_, '_>) -> Result<(), Error> {
        self.with(|rendering| rendering.render(process))
    }

    /// Clears what the unit remembers of the audio before: delay lines, filters, ringing notes. Call it where the
    /// input jumps, as when the transport is moved.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Busy`] and [`ErrorKind::Gone`], as for [`process`](Self::process).
    pub fn reset(&mut self) -> Result<(), Error> {
        self.with(|rendering| {
            let _realtime = (!rendering.offline).then(RealtimeScope::enter);
            // SAFETY: the unit is active and does not render: this thread holds the slot.
            unsafe { rendering.unit.reset() };
            Ok(())
        })
    }
}

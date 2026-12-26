use std::fmt;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use block2::{DynBlock, RcBlock};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2_audio_toolbox::{AUAudioUnit, AUAudioUnitStatus, AudioUnitRenderActionFlags};
use objc2_core_audio_types::{
    AudioBufferList, AudioTimeStamp, AudioTimeStampFlags, SMPTETime, SMPTETimeFlags, SMPTETimeType,
};
use tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_events::Events;
use tutti_rt_lock::Mutex;
use tutti_rt_scope::{ControlDrop, RealtimeScope};
use tutti_units::{Frame, Losses, Samples};

use crate::buffer_list::{BufferList, buffers};
use crate::error::{Error, ErrorKind};
use crate::events::{Event, OutEvents};
use crate::host_blocks::{Current, HostBlocks, MidiEventListBlock, PullInput, event_list};
use crate::notices::{Notices, Record};
use crate::plugin::{Inactive, Plugin};
use crate::transport::{MusicalContext, TransportState};

/// `AUScheduleParameterBlock`: sample time, ramp, address, value.
type ScheduleParameter = dyn Fn(i64, u32, u64, f32);

type Render = dyn Fn(
    NonNull<AudioUnitRenderActionFlags>,
    NonNull<AudioTimeStamp>,
    u32,
    isize,
    NonNull<AudioBufferList>,
    *mut DynBlock<PullInput>,
) -> AUAudioUnitStatus;

/// One output bus of a block: the channels to fill, and whether the unit left them silent.
///
/// Make one from a [`PlanesMut`], a view of samples with one slice (*plane*) for each channel:
///
/// ```
/// use tutti_au::AudioBufferMut;
/// use tutti_au::tutti_buffers::{ChannelCount, PlanesMut};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
///
/// let mut samples = vec![0.0; 2 * 512]; // left, then right
/// let output = AudioBufferMut::from(PlanesMut::new(&mut samples, ChannelCount::STEREO)?);
/// assert!(!output.silent); // nothing has rendered into it yet
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct AudioBufferMut<'a> {
    /// The channels: as many as the bus has, or none for a bus that is not rendered.
    pub planes: PlanesMut<'a, f32>,
    /// Set by [`Processor::process`]: the unit said that this output is silent
    /// (`kAudioUnitRenderAction_OutputIsSilence`). Its samples are then zero.
    ///
    /// A host can skip the effects after a silent output.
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

/// Everything [`Processor::process`] takes for one block: audio in and out, events and time.
///
/// The inputs and outputs are listed by bus, one entry for each bus of the plugin. An input with no
/// channels has nothing connected, and the unit reads silence from it. An output with no channels
/// is not rendered.
///
/// # Examples
///
/// An effect with one stereo input and one stereo output:
///
/// ```no_run
/// use tutti_au::tutti_buffers::{ChannelCount, Planes, PlanesMut};
/// use tutti_au::tutti_units::{Frame, Samples};
/// use tutti_au::{AudioBufferMut, Process, Processor};
///
/// fn render(
///     processor: &mut Processor,
///     position: Frame,
///     input: &[f32],
///     output: &mut [f32],
/// ) -> Result<(), Box<dyn std::error::Error>> {
///     let frames = Samples::new(input.len() / 2);
///     let inputs = [Planes::new(input, ChannelCount::STEREO)?];
///     let mut outputs = [AudioBufferMut::from(PlanesMut::new(output, ChannelCount::STEREO)?)];
///     let block = Process::new(frames, position)
///         .audio_inputs(&inputs)
///         .audio_outputs(&mut outputs);
///     processor.process(block)?;
///     Ok(())
/// }
/// ```
///
/// A unit that syncs to the song is also told where it is. `context` and `state` come from your
/// transport:
///
/// ```no_run
/// use tutti_au::tutti_units::{Frame, Samples};
/// use tutti_au::{MusicalContext, Process, TransportState};
///
/// fn timed(context: MusicalContext, state: TransportState, ticks: u64) {
///     let block = Process::new(Samples::new(512), Frame::new(0))
///         .musical_context(context)
///         .transport_state(state)
///         .host_time(ticks); // `mach_absolute_time` when the block is heard
///     # let _ = block;
/// }
/// ```
#[derive(Debug)]
pub struct Process<'a, 'b, 'c> {
    frames: Samples,
    sample_time: Frame,
    host_time: Option<u64>,
    inputs: &'a [Planes<'a, f32>],
    outputs: Option<&'b mut [AudioBufferMut<'c>]>,
    musical_context: Option<MusicalContext>,
    transport_state: Option<TransportState>,
    in_events: Option<Events<'a, Event>>,
    out_events: Option<&'b mut OutEvents>,
}

impl<'a, 'b, 'c> Process<'a, 'b, 'c> {
    /// Creates a block of `frames` that starts at `sample_time`, with no audio and no events.
    ///
    /// A unit takes the sample time for a running count: the next block starts `frames` later.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn new(frames: Samples, sample_time: Frame) -> Self {
        Self {
            frames,
            sample_time,
            host_time: None,
            inputs: &[],
            outputs: None,
            musical_context: None,
            transport_state: None,
            in_events: None,
            out_events: None,
        }
    }

    /// Sets when the block's first frame reaches the audio device, in the ticks of
    /// `mach_absolute_time`.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn host_time(mut self, ticks: u64) -> Self {
        self.host_time = Some(ticks);
        self
    }

    /// Sets the audio of each input bus.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn audio_inputs(mut self, inputs: &'a [Planes<'a, f32>]) -> Self {
        self.inputs = inputs;
        self
    }

    /// Sets where the audio of each output bus goes.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn audio_outputs(mut self, outputs: &'b mut [AudioBufferMut<'c>]) -> Self {
        self.outputs = Some(outputs);
        self
    }

    /// Sets the tempo and the position in the music, for a unit that asks.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn musical_context(mut self, context: MusicalContext) -> Self {
        self.musical_context = Some(context);
        self
    }

    /// Sets the state of the host's transport, for a unit that asks.
    ///
    /// See [`Process`] for an example.
    #[must_use]
    pub fn transport_state(mut self, state: TransportState) -> Self {
        self.transport_state = Some(state);
        self
    }

    /// Sets what happens during the block: parameter changes and MIDI.
    ///
    /// An [`Event::Midi`] is an error for a unit that takes no MIDI.
    ///
    /// See [the crate page](crate#examples) for an example.
    #[must_use]
    pub fn in_events(mut self, events: Events<'a, Event>) -> Self {
        self.in_events = Some(events);
        self
    }

    /// Sets where the MIDI the unit sends goes. Without it, that MIDI is dropped.
    ///
    /// See [the crate page](crate#examples) for an example.
    #[must_use]
    pub fn out_events(mut self, events: &'b mut OutEvents) -> Self {
        self.out_events = Some(events);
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

/// What a render call needs, made on the main thread by an activation and dropped there when it
/// ends.
pub(crate) struct Rendering {
    unit: Retained<AUAudioUnit>,
    render: RcBlock<Render>,
    schedule_parameter: Option<RcBlock<ScheduleParameter>>,
    /// `None` for a unit that takes no MIDI.
    schedule_midi: Option<RcBlock<MidiEventListBlock>>,
    pull: RcBlock<PullInput>,
    host: Arc<HostBlocks>,
    /// For each output bus, the list its channels go in.
    outputs: Box<[BufferList]>,
    input_channels: Box<[ChannelCount]>,
    max_frames: u32,
    offline: bool,
    /// The MIDI messages the unit did not take.
    midi_lost: Losses,
    /// Told when a render finds the unit's process ended.
    record: Arc<Record>,
}

// SAFETY: only one thread uses it at a time, the one that holds the slot's lock, and the unit's blocks are made to be
// called on a render thread.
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
        // SAFETY: as above; the toolbox crate leaves the second block out.
        let (schedule_parameter, schedule_midi) = unsafe {
            let midi: *mut DynBlock<MidiEventListBlock> =
                msg_send![&**unit, scheduleMIDIEventListBlock];
            (
                RcBlock::copy(unit.scheduleParameterBlock()),
                RcBlock::copy(midi),
            )
        };
        let input_channels: Box<[_]> = plugin.input_buses().iter().map(|b| b.channels()).collect();
        let host = Arc::new(HostBlocks::new(&input_channels, max_frames));
        host.install(unit);
        Ok(Self {
            unit: Retained::clone(unit),
            render,
            schedule_parameter,
            schedule_midi,
            pull: host.pull_block(),
            host,
            outputs: plugin
                .output_buses()
                .iter()
                .map(|bus| BufferList::new(bus.channels()))
                .collect(),
            input_channels,
            max_frames: max_frames.get_u32(),
            offline: plugin.is_rendering_offline(),
            midi_lost: Losses::ZERO,
            record: Arc::clone(plugin.observation().record()),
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
            let planes = &output.planes;
            fits(planes.channels(), planes.frames(), list.channels())
        });
        if !inputs_fit || !outputs_fit {
            return invalid(
                "process: a buffer has another number of channels or frames than its bus and block",
            );
        }
        if process
            .in_events
            .is_some_and(|events| events.frames() != process.frames)
        {
            return invalid("process: the events are for another length of block");
        }
        let has_midi = |events: Events<'_, Event>| {
            events
                .iter()
                .any(|event| matches!(event.value, Event::Midi(_)))
        };
        if self.schedule_midi.is_none() && process.in_events.is_some_and(has_midi) {
            return invalid("process: the unit takes no MIDI");
        }
        Ok(frames)
    }

    fn render(&mut self, process: Process<'_, '_, '_>) -> Result<(), Error> {
        let frames = self.check(&process)?;
        let sample_time = process.sample_time.get() as i64;
        let _realtime = (!self.offline).then(RealtimeScope::enter);
        if let Some(events) = process.in_events {
            self.schedule(events, sample_time);
        }
        let time = process.time_stamp();
        let current = Current {
            #[expect(clippy::unnecessary_cast, reason = "the cast changes the lifetime")]
            inputs: ptr::from_ref(process.inputs) as *const [Planes<'static, f32>],
            frames,
            sample_time,
            musical_context: process.musical_context,
            transport_state: process.transport_state,
            out_events: process.out_events.map_or(ptr::null_mut(), ptr::from_mut),
        };
        let outputs = process.outputs.unwrap_or_default();
        let host = Arc::clone(&self.host);
        // SAFETY: the inputs and the event list are borrowed for this whole function, and `&mut self` keeps every
        // other thread out.
        let rendered = unsafe { host.during(current, || self.render_buses(outputs, time, frames)) };
        // The system tells of the end later, and only once the main thread calls the unit.
        if let Err(error) = &rendered
            && error.kind() == ErrorKind::Invalidated
        {
            self.record.notice(Notices::INVALIDATED);
        }
        rendered
    }

    /// Hands the unit the block's events, each at its sample time. A message the unit does not take
    /// is counted; it still gets the others.
    fn schedule(&mut self, events: Events<'_, Event>, start: i64) {
        for event in events {
            let time = start.saturating_add_unsigned(event.offset.get() as u64);
            match event.value {
                Event::Parameter(change) => {
                    if let Some(schedule) = &self.schedule_parameter {
                        let ramp = u32::try_from(change.ramp.get()).unwrap_or(u32::MAX);
                        schedule.call((time, ramp, change.address.get(), change.value));
                    }
                }
                Event::Midi(midi) => {
                    if let Some(schedule) = &self.schedule_midi {
                        let list = event_list(midi.packet);
                        let status = schedule.call((time, midi.cable, NonNull::from(&list)));
                        if status != 0 {
                            self.midi_lost += Losses::refused(1);
                        }
                    }
                }
            }
        }
    }

    fn render_buses(
        &mut self,
        outputs: &mut [AudioBufferMut<'_>],
        time: AudioTimeStamp,
        frames: u32,
    ) -> Result<(), Error> {
        let is_empty =
            |output: &AudioBufferMut<'_>| output.planes.channels() == ChannelCount::EMPTY;
        if outputs.iter().all(is_empty) {
            // A unit whose audio nobody takes, or that has none, still gets its events and its time. It brings the
            // buffers itself.
            let mut nothing = BufferList::EMPTY;
            let list = self
                .outputs
                .first_mut()
                .map_or(NonNull::from(&mut nothing), |list| {
                    list.fill(std::iter::repeat(ptr::null_mut()), frames)
                });
            return self.call(0, list, time, frames).map(drop);
        }
        // Every output bus is rendered with the same time stamp: that is how a unit knows one block's calls.
        outputs
            .iter_mut()
            .enumerate()
            .filter(|(_, output)| !is_empty(output))
            .try_for_each(|(bus, output)| self.render_bus(bus, output, time, frames))
    }

    /// Calls the unit's render block for one bus and gives the flags it set.
    fn call(
        &self,
        bus: usize,
        list: NonNull<AudioBufferList>,
        mut time: AudioTimeStamp,
        frames: u32,
    ) -> Result<AudioUnitRenderActionFlags, Error> {
        let mut flags = AudioUnitRenderActionFlags(0);
        // The resources are allocated, as `Rendering` is taken out of its slot before they are freed.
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
        Ok(flags)
    }

    fn render_bus(
        &mut self,
        bus: usize,
        output: &mut AudioBufferMut<'_>,
        time: AudioTimeStamp,
        frames: u32,
    ) -> Result<(), Error> {
        let list = self.outputs[bus].fill(
            output.planes.iter_mut().map(|plane| plane.as_mut_ptr()),
            frames,
        );
        let flags = self.call(bus, list, time, frames)?;
        output.silent =
            flags.contains(AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence);
        if output.silent {
            output.planes.silence();
            return Ok(());
        }
        for (channel, plane) in output.planes.iter_mut().enumerate() {
            // SAFETY: `channel` is below the number of buffers `fill` wrote.
            let buffer = unsafe { *buffers(list).add(channel) };
            let from = buffer.mData.cast::<f32>();
            // A unit may answer with memory of its own in place of the buffer it was given.
            if !ptr::eq(from, plane.as_ptr()) {
                let bytes = frames as usize * size_of::<f32>();
                if from.is_null() || (buffer.mDataByteSize as usize) < bytes {
                    return Err(Error::new(
                        ErrorKind::Malformed,
                        "process: the unit answered with a buffer shorter than the block",
                    ));
                }
                // SAFETY: the unit says it has `frames` samples there, and keeps them until its next render call. They
                // may overlap the plane, as the unit was given it.
                unsafe { ptr::copy(from, plane.as_mut_ptr(), frames as usize) };
            }
        }
        Ok(())
    }
}

/// The place an activation's [`Rendering`] is in, shared by the plugin and its processor. The
/// plugin empties it.
pub(crate) struct Slot(Mutex<Option<Rendering>>);

impl Slot {
    pub(crate) fn new(rendering: Rendering) -> Self {
        Self(Mutex::new_initialized(Some(rendering)))
    }

    /// Ends the activation, waiting for a block in flight. The caller drops what it gets on the
    /// main thread.
    pub(crate) fn take(&self) -> Option<Rendering> {
        self.0.lock().take()
    }
}

/// The part of an active plugin that renders audio, for the audio thread.
///
/// [`Plugin::activate`] returns it. It is `Send`: move it to the thread that renders.
/// [`process`](Self::process) neither allocates, frees nor waits, beyond what the unit does itself.
/// When the plugin is deactivated or dropped it answers [`ErrorKind::Gone`].
///
/// # Examples
///
/// Rendering a block, and playing silence when the plugin is gone:
///
/// ```no_run
/// use tutti_au::{ErrorKind, Process, Processor};
///
/// fn callback(processor: &mut Processor, block: Process<'_, '_, '_>) -> bool {
///     match processor.process(block) {
///         Ok(()) => true,
///         // The main thread is deactivating the plugin: not a failure.
///         Err(error) if matches!(error.kind(), ErrorKind::Busy | ErrorKind::Gone) => false,
///         Err(_) => false, // count it, and tell the main thread; do not log here
///     }
/// }
/// ```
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
    /// A block without any output still gives the unit its events and its time. Unless the unit
    /// [renders offline](Plugin::set_rendering_offline), it runs inside a [`RealtimeScope`] (the
    /// mark that says this thread is in real-time code).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`] for a block that does not fit the plugin's buses or the
    ///   activation; the unit is not called.
    /// - [`ErrorKind::Refused`] with the unit's status when it did not render.
    /// - [`ErrorKind::Malformed`] when the unit answered with a buffer shorter than the block.
    /// - [`ErrorKind::Invalidated`] when the unit's own process ended. The plugin then has
    ///   [`Notices::INVALIDATED`], and the host's [`with_notify`](crate::Host::with_notify) call
    ///   runs.
    /// - [`ErrorKind::Busy`] and [`ErrorKind::Gone`] when the plugin is being or was deactivated.
    ///
    /// What the outputs contain after an error is not stated.
    ///
    /// See [`Processor`] for an example.
    pub fn process(&mut self, mut process: Process<'_, '_, '_>) -> Result<(), Error> {
        // First of all, so that a block that fails leaves no events of the one before.
        if let Some(out) = &mut process.out_events {
            out.begin(process.frames);
        }
        self.with(|rendering| rendering.render(process))
    }

    /// Returns how many MIDI messages the unit did not take in this activation.
    ///
    /// The rest of their blocks was done. Returns none once the activation ended.
    #[must_use]
    pub fn midi_lost(&self) -> Losses {
        let slot = self.slot.0.try_lock();
        slot.and_then(|slot| slot.as_ref().map(|rendering| rendering.midi_lost))
            .unwrap_or(Losses::ZERO)
    }

    /// Clears what the unit remembers of the audio before: echoes, filters and ringing notes.
    ///
    /// Call it where the input jumps, as when the transport is moved.
    ///
    /// Apple does not say what a unit may do here, and one in a process of its own is asked across
    /// processes: it may take longer than a block.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Busy`] or [`ErrorKind::Gone`], as [`process`](Self::process) does.
    ///
    /// # Examples
    ///
    /// After the playhead jumps:
    ///
    /// ```no_run
    /// use tutti_au::Processor;
    ///
    /// fn jumped(processor: &mut Processor) -> Result<(), tutti_au::Error> {
    ///     processor.reset()?; // no echo of the old position
    ///     println!("messages refused so far: {:?}", processor.midi_lost());
    ///     Ok(())
    /// }
    /// ```
    pub fn reset(&mut self) -> Result<(), Error> {
        self.with(|rendering| {
            let _realtime = (!rendering.offline).then(RealtimeScope::enter);
            // SAFETY: the unit is active and does not render: this thread holds the slot.
            unsafe { rendering.unit.reset() };
            Ok(())
        })
    }
}

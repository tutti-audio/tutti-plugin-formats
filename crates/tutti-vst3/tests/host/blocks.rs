//! Blocks of audio for the gain effect and the instrument, and the analytic figures they are checked against.

use tutti_buffers::{ChannelCount, Float, FloatWidth, Planes, PlanesMut};
use tutti_events::{Events, Timed};
use tutti_units::{Normalized, ParamId, Samples};
use tutti_vst3::Error;
use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput, SilenceFlags};
use tutti_vst3::events::{Event, Transport};
use tutti_vst3::param_changes::{ParamPoint, ParamQueue};
use tutti_vst3::plugin::AudioThread;
use tutti_vst3::process::{OutChanges, OutEvents, Process};

/// The gain parameter of the test plugin: plain gain is twice its normalized value.
pub(crate) const GAIN: u32 = 7;
/// The meter parameter: the block's peak, written at offset 0.
pub(crate) const METER: u32 = 9;

/// The main input's sample `i` of channel `c`: dyadic, so every product below is exact.
pub(crate) fn main_in(c: usize, i: usize) -> f64 {
    if c == 0 {
        0.0625 * (i % 8) as f64
    } else {
        -0.0625 * (i % 4) as f64
    }
}

/// The aux input's sample `i`.
pub(crate) fn aux_in(i: usize) -> f64 {
    ((i % 4) + 1) as f64 / 64.0
}

/// `v` as the width `F` stores it.
pub(crate) fn stored<F: Float>(v: f64) -> f64 {
    match F::WIDTH {
        FloatWidth::F32 => f64::from(v as f32),
        FloatWidth::F64 => v,
    }
}

/// `v` as a sample of `F`: every figure of these tests is a dyadic that `f32` holds exactly.
pub(crate) fn sample<F: Float>(v: f64) -> F {
    F::from_f32(v as f32)
}

/// The planar buffers of one gain-effect block: main in (stereo), aux in (mono), main out (stereo).
pub(crate) struct Io<F: Float> {
    pub(crate) frames: usize,
    pub(crate) main: Vec<F>,
    pub(crate) aux: Vec<F>,
    pub(crate) out: Vec<F>,
}

impl<F: Float> Io<F> {
    pub(crate) fn new(frames: usize) -> Self {
        let mut main = Vec::with_capacity(2 * frames);
        for c in 0..2 {
            main.extend((0..frames).map(|i| sample::<F>(main_in(c, i))));
        }
        Self {
            frames,
            main,
            aux: (0..frames).map(|i| sample::<F>(aux_in(i))).collect(),
            out: vec![F::default(); 2 * frames],
        }
    }

    /// Output sample `i` of channel `c`, as an `f64`.
    pub(crate) fn out(&self, c: usize, i: usize) -> f64 {
        self.out[c * self.frames + i].into()
    }
}

/// What a gain-effect block adds to the plain "main in, main out" block.
pub(crate) struct Opts<'a> {
    pub(crate) changes: &'a [ParamQueue<'a>],
    pub(crate) out_changes: Option<&'a mut OutChanges>,
    pub(crate) transport: Option<&'a Transport>,
    pub(crate) prefetch: bool,
    pub(crate) main_silence: SilenceFlags,
    pub(crate) aux_silence: SilenceFlags,
    pub(crate) in_place: bool,
    /// Also pass the aux input bus's buffer: the block carries a buffer for each active bus, and the aux bus
    /// is active only when the test activated it.
    pub(crate) aux: bool,
    /// Give the aux input bus as in place (it has no output bus of its index): refused.
    pub(crate) aux_in_place: bool,
}

impl Default for Opts<'_> {
    fn default() -> Self {
        Self {
            changes: &[],
            out_changes: None,
            transport: None,
            prefetch: false,
            main_silence: SilenceFlags::NONE,
            aux_silence: SilenceFlags::NONE,
            in_place: false,
            aux: false,
            aux_in_place: false,
        }
    }
}

/// One gain-effect block over `io`; the output buffer's silence flags after it.
pub(crate) fn gain<F: Float, P>(
    audio: &mut AudioThread<'_, P>,
    io: &mut Io<F>,
    opts: Opts<'_>,
) -> Result<Silence, Error> {
    let main = AudioBuffer::from(Planes::new(&io.main, ChannelCount::STEREO).unwrap())
        .with_silence(opts.main_silence);
    let aux = AudioBuffer::from(Planes::new(&io.aux, ChannelCount::MONO).unwrap())
        .with_silence(opts.aux_silence);
    let both = [
        if opts.in_place {
            AudioInput::InPlace
        } else {
            AudioInput::Buffer(main)
        },
        if opts.aux_in_place {
            AudioInput::InPlace
        } else {
            AudioInput::Buffer(aux)
        },
    ];
    let inputs = &both[..if opts.aux { 2 } else { 1 }];
    let mut outs = [AudioBufferMut::from(
        PlanesMut::new(&mut io.out, ChannelCount::STEREO).unwrap(),
    )];
    let mut block = Process::<F>::new(Samples::new(io.frames))
        .audio_inputs(inputs)
        .audio_outputs(&mut outs)
        .in_changes(opts.changes)
        .prefetch(opts.prefetch);
    if let Some(out_changes) = opts.out_changes {
        block = block.out_changes(out_changes);
    }
    if let Some(transport) = opts.transport {
        block = block.transport(transport);
    }
    audio.process(block)?;
    Ok(outs[0].silence)
}

/// The output buffer's silence flags after a block.
pub(crate) type Silence = SilenceFlags;

/// A gain block with no extras.
pub(crate) fn plain<F: Float, P>(
    audio: &mut AudioThread<'_, P>,
    io: &mut Io<F>,
) -> Result<(), Error> {
    gain(audio, io, Opts::default()).map(|_| ())
}

pub(crate) fn point(offset: u32, value: f64) -> ParamPoint {
    ParamPoint::new(offset, Normalized::new(value).unwrap())
}

pub(crate) fn queue(id: u32, points: &[ParamPoint]) -> ParamQueue<'_> {
    ParamQueue::new(ParamId::new(id), points)
}

pub(crate) fn at<'a>(offset: usize, event: Event<'a>) -> Timed<Event<'a>> {
    Timed::new(Samples::new(offset), event)
}

/// One instrument block of `frames` frames into `out` (stereo, planar).
pub(crate) struct Synth<'a, 'b, F: Float> {
    pub(crate) frames: usize,
    pub(crate) events: &'a [Timed<Event<'b>>],
    pub(crate) events_frames: Option<usize>,
    pub(crate) out_events: Option<&'a mut OutEvents>,
    pub(crate) out_changes: Option<&'a mut OutChanges>,
    pub(crate) out: &'a mut Vec<F>,
}

impl<F: Float> Synth<'_, '_, F> {
    /// Runs the block; the output buffer's silence flags after it.
    pub(crate) fn run<P>(self, audio: &mut AudioThread<'_, P>) -> Result<SilenceFlags, Error> {
        let frames = Samples::new(self.frames);
        self.out.resize(2 * self.frames, F::default());
        let events = Events::new(
            self.events,
            Samples::new(self.events_frames.unwrap_or(self.frames)),
        )
        .expect("events inside the block");
        let mut outs = [AudioBufferMut::from(
            PlanesMut::new(self.out, ChannelCount::STEREO).unwrap(),
        )];
        let mut block = Process::<F>::new(frames)
            .in_events(events)
            .audio_outputs(&mut outs);
        if let Some(e) = self.out_events {
            block = block.out_events(e);
        }
        if let Some(c) = self.out_changes {
            block = block.out_changes(c);
        }
        audio.process(block)?;
        Ok(outs[0].silence)
    }
}

/// A synth block with the events and nothing else.
pub(crate) fn synth<F: Float, P>(
    audio: &mut AudioThread<'_, P>,
    frames: usize,
    events: &[Timed<Event<'_>>],
    out: &mut Vec<F>,
) -> Result<SilenceFlags, Error> {
    Synth {
        frames,
        events,
        events_frames: None,
        out_events: None,
        out_changes: None,
        out,
    }
    .run(audio)
}

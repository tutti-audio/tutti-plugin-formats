//! `process`: what the plugin saw is exactly what the host passed, and every refusal comes before the call.

use tutti_buffers::{ChannelCount, Float, Planes, PlanesMut};
use tutti_clap::{
    Active, AudioBuffer, AudioBufferMut, AudioInput, AudioThread, BEATTIME_FACTOR, BeatsTimeline,
    ConstantMask, ErrorKind, LoopRange, Plugin, Process, ProcessStatus, Processor, SECTIME_FACTOR,
    SecondsTimeline, SignatureNumber, Tempo, TimeSignature, Transport,
};
use tutti_clap_test_plugin::{fault, kind};
use tutti_units::Samples;
use tutti_units::{Beat, Bpm, Frame, Seconds};

use crate::fixture::{EFFECT, FRAMES, INSTRUMENT, Lib, activate, activate_for, make};

/// A plugin, activated, with the library's records.
pub(crate) struct Rig {
    pub(crate) lib: Lib,
    pub(crate) plugin: Plugin<Active>,
    pub(crate) processor: Processor,
}

pub(crate) fn rig(id: &str) -> Rig {
    rig_for::<f32>(id)
}

/// As [`rig`], activated for blocks of `F`.
pub(crate) fn rig_for<F: Float>(id: &str) -> Rig {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (plugin, processor) = activate_for::<F>(make(&entry, id));
    Rig {
        lib,
        plugin,
        processor,
    }
}

/// Takes the role on the audio thread (a thread that is not the plugin's main thread) and starts processing
/// if the plugin is not already; the records so far are dropped.
pub(crate) fn start<'a>(processor: &'a mut Processor, lib: &Lib) -> AudioThread<'a> {
    let mut audio = processor.enter().unwrap();
    if !audio.is_processing() {
        audio.start_processing().unwrap();
    }
    let _ = lib.records();
    audio
}

/// As [`start`], on the plugin's own thread: the `AudioThread` keeps the plugin borrowed.
pub(crate) fn start_here<'a>(
    plugin: &'a mut Plugin<Active>,
    processor: &'a mut Processor,
    lib: &Lib,
) -> AudioThread<'a> {
    let mut audio = plugin.enter_on_main_thread(processor).unwrap().0;
    if !audio.is_processing() {
        audio.start_processing().unwrap();
    }
    let _ = lib.records();
    audio
}

fn frames() -> Samples {
    Samples::new(FRAMES)
}

fn stereo() -> ChannelCount {
    ChannelCount::STEREO
}

/// Runs one block of the instrument into a scratch buffer.
pub(crate) fn run_silent_block(audio: &mut AudioThread<'_>) {
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(Process::<f32>::new(frames()).audio_outputs(&mut out))
        .unwrap();
}

fn no_process_call(lib: &Lib) {
    assert!(
        lib.of_kind(kind::PROCESS).is_empty(),
        "the plugin must not be called for an input the binding refuses"
    );
}

#[test]
fn the_instrument_sees_the_block_it_was_given_and_its_pointers() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let mut data = [0f32; 2 * FRAMES];
    let base = data.as_ptr() as i64;
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    let status = audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(frames())
                .steady_time(Frame::new(1000))
                .audio_outputs(&mut out),
        )
        .unwrap();
    assert_eq!(status, ProcessStatus::Continue);
    assert_eq!(
        out[0].constant_mask,
        ConstantMask::first_n(2),
        "the plugin's constant mask comes back"
    );
    let records = rig.lib.records();
    let process = records.iter().find(|r| r.kind == kind::PROCESS).unwrap();
    assert_eq!(process.i[0], FRAMES as i64);
    assert_eq!(process.i[1], 1000);
    assert_eq!(
        (process.i[2], process.i[3]),
        (0, 1),
        "no inputs, one output"
    );
    assert_eq!(process.i[4], 0, "no transport is null");
    assert_eq!(
        (process.i[5], process.i[6]),
        (1, 1),
        "offline, the main thread holds the audio role: both answer yes"
    );
    assert_eq!(process.i[8], 1, "the out-events list is never null");
    let buffer = records.iter().find(|r| r.kind == kind::BUFFER).unwrap();
    assert_eq!(buffer.i[2], 2, "two channels");
    assert_ne!(buffer.i[5], 0, "f32 data");
    assert_eq!(buffer.i[6], 0, "no f64 data");
    let channels: Vec<_> = records.iter().filter(|r| r.kind == kind::CHANNEL).collect();
    assert_eq!(channels.len(), 2);
    for (c, record) in channels.iter().enumerate() {
        assert_eq!(
            record.i[3],
            base + (c * FRAMES * size_of::<f32>()) as i64,
            "channel {c} is plane {c} of the caller's buffer"
        );
    }
    drop(audio);
    for c in 0..2 {
        assert!(
            data[c * FRAMES..(c + 1) * FRAMES]
                .iter()
                .all(|v| *v == 0.25 * (c + 1) as f32)
        );
    }
}

#[test]
fn f64_blocks_fill_data64_only() {
    let mut rig = rig_for::<f64>(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let mut data = [0f64; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(Process::<f64>::new(frames()).audio_outputs(&mut out))
        .unwrap();
    let buffer = rig.lib.of_kind(kind::BUFFER);
    assert_eq!(buffer[0].i[5], 0);
    assert_ne!(buffer[0].i[6], 0);
    assert_eq!(data[FRAMES], 0.5, "channel 1 holds 0.25 * 2");
}

#[test]
fn the_effect_reads_a_separate_input_and_writes_a_separate_output() {
    let mut rig = rig(EFFECT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let input_data: Vec<f32> = (0..2 * FRAMES).map(|i| i as f32).collect();
    let mut buffer = AudioBuffer::from(Planes::new(&input_data, stereo()).unwrap());
    buffer.latency = Samples::new(7);
    buffer.constant_mask = ConstantMask::NONE.with_constant(0);
    let inputs = [AudioInput::Buffer(buffer)];
    let mut output_data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut output_data, stereo()).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(frames())
                .audio_inputs(&inputs)
                .audio_outputs(&mut out),
        )
        .unwrap();
    let records = rig.lib.records();
    let input = records
        .iter()
        .find(|r| r.kind == kind::BUFFER && r.i[0] == 1)
        .unwrap();
    assert_eq!(
        (input.i[3], input.i[4]),
        (7, 0b01),
        "latency and constant mask reach the plugin"
    );
    let first = records
        .iter()
        .find(|r| r.kind == kind::CHANNEL && r.i[0] == 1 && r.i[2] == 1)
        .unwrap();
    assert_eq!(
        first.f,
        [FRAMES as f64, (2 * FRAMES - 1) as f64],
        "the input's channel 1 was seen as given"
    );
    for (i, v) in output_data.iter().enumerate() {
        assert_eq!(*v, 2.0 * i as f32, "frame {i}");
    }
}

#[test]
fn an_in_place_input_shares_the_outputs_pointers() {
    let mut rig = rig(EFFECT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let mut data: Vec<f32> = (0..2 * FRAMES).map(|i| i as f32).collect();
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(frames())
                .audio_inputs(&[AudioInput::InPlace])
                .audio_outputs(&mut out),
        )
        .unwrap();
    let channels = rig.lib.of_kind(kind::CHANNEL);
    for c in 0..2 {
        let input = channels
            .iter()
            .find(|r| r.i[0] == 1 && r.i[2] == c)
            .unwrap();
        let output = channels
            .iter()
            .find(|r| r.i[0] == 0 && r.i[2] == c)
            .unwrap();
        assert_eq!(input.i[3], output.i[3], "channel {c}: one address");
    }
    for (i, v) in data.iter().enumerate() {
        assert_eq!(
            *v,
            2.0 * i as f32,
            "frame {i}: the plugin doubled it in place"
        );
    }
}

#[test]
fn every_refusal_comes_before_the_plugin_is_called() {
    let mut rig = rig(EFFECT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let input_data = [1f32; 2 * FRAMES];
    let inputs = [AudioInput::Buffer(AudioBuffer::from(
        Planes::new(&input_data, stereo()).unwrap(),
    ))];
    let mut data = [0f32; 2 * FRAMES];
    let mut short = [0f32; 2 * (FRAMES - 1)];
    let mut mono = [0f32; FRAMES];
    let run = |audio: &mut AudioThread<'_>, process: Process<'_, '_, '_, f32>| {
        audio
            .start_processing()
            .unwrap()
            .process(process)
            .unwrap_err()
            .kind()
    };

    // The frame count is outside the activation's range.
    for n in [0, FRAMES + 1] {
        let mut out = [AudioBufferMut::from(
            PlanesMut::new(&mut data, stereo()).unwrap(),
        )];
        let process = Process::<f32>::new(Samples::new(n))
            .audio_inputs(&inputs)
            .audio_outputs(&mut out);
        assert_eq!(
            run(&mut audio, process),
            ErrorKind::InvalidInput,
            "frames {n}"
        );
    }
    // The port counts differ from the declared ones.
    let process = Process::<f32>::new(frames()).audio_inputs(&inputs);
    assert_eq!(
        run(&mut audio, process),
        ErrorKind::InvalidInput,
        "no output given"
    );
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    let process = Process::<f32>::new(frames()).audio_outputs(&mut out);
    assert_eq!(
        run(&mut audio, process),
        ErrorKind::InvalidInput,
        "no input given"
    );
    // A channel count or a frame count differs from the declaration.
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut mono, ChannelCount::MONO).unwrap(),
    )];
    let process = Process::<f32>::new(frames())
        .audio_inputs(&inputs)
        .audio_outputs(&mut out);
    assert_eq!(
        run(&mut audio, process),
        ErrorKind::InvalidInput,
        "a mono output for a stereo port"
    );
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut short, stereo()).unwrap(),
    )];
    let process = Process::<f32>::new(frames())
        .audio_inputs(&inputs)
        .audio_outputs(&mut out);
    assert_eq!(
        run(&mut audio, process),
        ErrorKind::InvalidInput,
        "an output of fewer frames"
    );
    // The activation is for 32-bit audio.
    let inputs64 = [AudioInput::Buffer(AudioBuffer::from(
        Planes::new(&[1f64; 2 * FRAMES], stereo()).unwrap(),
    ))];
    let mut data64 = [0f64; 2 * FRAMES];
    let mut out64 = [AudioBufferMut::from(
        PlanesMut::new(&mut data64, stereo()).unwrap(),
    )];
    let error = audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f64>::new(frames())
                .audio_inputs(&inputs64)
                .audio_outputs(&mut out64),
        )
        .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidInput,
        "f64 in an activation for 32-bit audio"
    );
    drop(audio);
    no_process_call(&rig.lib);
}

#[test]
fn an_in_place_input_with_no_pair_is_refused_before_the_plugin_is_called() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    // The instrument declares no input port at all, so a slot for one is a count mismatch.
    let error = audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(frames())
                .audio_inputs(&[AudioInput::InPlace])
                .audio_outputs(&mut out),
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    drop(audio);
    no_process_call(&rig.lib);
}

fn steady(audio: &mut AudioThread<'_>, time: Option<u64>) -> Result<(), ErrorKind> {
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    let process = Process::<f32>::new(frames()).audio_outputs(&mut out);
    let process = match time {
        Some(t) => process.steady_time(Frame::new(t)),
        None => process,
    };
    audio
        .start_processing()
        .unwrap()
        .process(process)
        .map(|_| ())
        .map_err(|e| e.kind())
}

#[test]
fn steady_time_never_goes_backward_except_after_reset_or_at_a_new_activation() {
    let Rig {
        lib,
        mut plugin,
        mut processor,
    } = rig(INSTRUMENT);
    let frames = FRAMES as u64;
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    steady(&mut audio, Some(0)).unwrap();
    steady(&mut audio, Some(frames)).unwrap();
    assert_eq!(
        steady(&mut audio, Some(frames + 1)),
        Err(ErrorKind::InvalidInput),
        "inside the last block"
    );
    assert_eq!(
        steady(&mut audio, Some(0)),
        Err(ErrorKind::InvalidInput),
        "back to the start"
    );
    assert_eq!(
        lib.of_kind(kind::PROCESS).len(),
        2,
        "the refused blocks never reached the plugin"
    );
    // A time that is not set is always accepted, and leaves the last set time as it was.
    steady(&mut audio, None).unwrap();
    assert_eq!(lib.of_kind(kind::PROCESS).last().map(|r| r.i[1]), Some(-1));
    assert_eq!(
        steady(&mut audio, Some(0)),
        Err(ErrorKind::InvalidInput),
        "unset left the last time"
    );
    // Stopping and starting again is not a reset.
    audio.stop_processing();
    audio.start_processing().unwrap();
    assert_eq!(
        steady(&mut audio, Some(0)),
        Err(ErrorKind::InvalidInput),
        "start_processing does not allow it"
    );
    // A reset does.
    audio.reset();
    steady(&mut audio, Some(0)).unwrap();
    drop(audio);
    // A new activation starts fresh.
    let (mut plugin, mut second) = activate(plugin.deactivate().unwrap());
    let mut audio = start_here(&mut plugin, &mut second, &lib);
    steady(&mut audio, Some(0)).unwrap();
}

#[test]
fn the_transport_reaches_the_plugin_field_for_field() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let signature = |n| SignatureNumber::new(n).unwrap();
    let transport = Transport::default()
        .with_playing(true)
        .with_loop_active(true)
        .with_tempo(Tempo::new(Bpm::new(120.0).unwrap()))
        .with_time_signature(TimeSignature::new(signature(3), signature(4)))
        .with_beats(
            BeatsTimeline::new(Beat::new(3.0), Beat::new(2.0), 2)
                .with_loop_range(LoopRange::new(Beat::new(1.0), Beat::new(5.0)).unwrap()),
        )
        .with_seconds(SecondsTimeline::new(Seconds::new(1.5)));
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(frames())
                .transport(&transport)
                .audio_outputs(&mut out),
        )
        .unwrap();
    let records = rig.lib.records();
    let process = records.iter().find(|r| r.kind == kind::PROCESS).unwrap();
    assert_eq!(process.i[4], 1, "the transport is not null");
    let t = records.iter().find(|r| r.kind == kind::TRANSPORT).unwrap();
    // CLAP_TRANSPORT_HAS_TEMPO (1) | HAS_BEATS_TIMELINE (2) | HAS_SECONDS_TIMELINE (4) | HAS_TIME_SIGNATURE (8)
    // | IS_PLAYING (16) | IS_LOOP_ACTIVE (64).
    assert_eq!(t.i[0], 1 | 2 | 4 | 8 | 16 | 64);
    assert_eq!(t.f[0], 120.0);
    assert_eq!(t.i[1], 3 * BEATTIME_FACTOR);
    assert_eq!(t.i[2], 3 * SECTIME_FACTOR / 2);
    assert_eq!(t.i[3], BEATTIME_FACTOR);
    assert_eq!(t.i[4], 2 * BEATTIME_FACTOR);
    assert_eq!(t.i[5], 2);
    assert_eq!(t.i[6], 3 << 16 | 4);
}

#[test]
fn a_transport_that_cannot_be_sent_is_refused_before_the_plugin_is_called() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let range = LoopRange::new(Beat::new(1.0), Beat::new(5.0)).unwrap();
    let transports = [
        // A loop range while the loop is not active (TransportError::LoopRangeWhileInactive).
        Transport::default().with_beats(
            BeatsTimeline::new(Beat::new(0.0), Beat::new(0.0), 0).with_loop_range(range),
        ),
        // A position past CLAP's 31-bit fixed point (TransportError::Time).
        Transport::default().with_beats(BeatsTimeline::new(Beat::new(1e10), Beat::new(0.0), 0)),
        Transport::default().with_seconds(SecondsTimeline::new(Seconds::new(f64::NAN))),
    ];
    for transport in transports {
        let mut data = [0f32; 2 * FRAMES];
        let mut out = [AudioBufferMut::from(
            PlanesMut::new(&mut data, stereo()).unwrap(),
        )];
        let error = audio
            .start_processing()
            .unwrap()
            .process(
                Process::<f32>::new(frames())
                    .transport(&transport)
                    .audio_outputs(&mut out),
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{transport:?}");
    }
    assert!(
        rig.lib
            .records()
            .iter()
            .all(|r| r.kind != kind::TRANSPORT && r.kind != kind::PROCESS),
        "the plugin was never called"
    );
}

#[test]
fn the_process_status_maps_and_an_error_status_is_an_error() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    // CLAP_PROCESS_ERROR 0, CONTINUE 1, CONTINUE_IF_NOT_QUIET 2, TAIL 3, SLEEP 4.
    let cases = [
        (1, Some(ProcessStatus::Continue)),
        (2, Some(ProcessStatus::ContinueIfNotQuiet)),
        (3, Some(ProcessStatus::Tail)),
        (4, Some(ProcessStatus::Sleep)),
        (0, None),
    ];
    for (raw, expected) in cases {
        rig.lib.set_status(raw);
        let mut data = [0f32; 2 * FRAMES];
        let mut out = [AudioBufferMut::from(
            PlanesMut::new(&mut data, stereo()).unwrap(),
        )];
        let result = audio
            .start_processing()
            .unwrap()
            .process(Process::<f32>::new(frames()).audio_outputs(&mut out));
        match expected {
            Some(status) => assert_eq!(result.unwrap(), status, "status {raw}"),
            None => assert_eq!(result.unwrap_err().kind(), ErrorKind::Refused),
        }
    }
    rig.lib.set_status(99);
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    let error = audio
        .start_processing()
        .unwrap()
        .process(Process::<f32>::new(frames()).audio_outputs(&mut out))
        .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Malformed,
        "a status CLAP does not define"
    );
}

#[test]
fn a_silent_buffer_is_zero_and_constant_on_every_channel() {
    let mut data = [1f32; 2 * FRAMES];
    let silent = AudioBufferMut::silent(PlanesMut::new(&mut data, stereo()).unwrap());
    assert_eq!(silent.constant_mask, ConstantMask::first_n(2));
    assert!(silent.constant_mask.is_constant(1) && !silent.constant_mask.is_constant(2));
    assert!(data.iter().all(|v| *v == 0.0));
}

#[test]
fn a_silent_block_run_inside_a_realtime_scope_allocates_nothing_and_never_waits() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    run_silent_block(&mut audio);
    let _scope = tutti_rt_scope::RealtimeScope::enter();
    let (_, counts) = crate::alloc_count::count(|| run_silent_block(&mut audio));
    assert_eq!(
        (counts.allocs, counts.frees),
        (0, 0),
        "the block allocated or freed: {counts:?}"
    );
    // In a debug build `tutti_rt_lock` also panics on a wait inside a scope, so this block ran without one
    // (a release build does not check that; the count above holds in both).
}

#[test]
fn a_plugin_without_start_processing_is_malformed_not_refused() {
    let lib = Lib::plain();
    lib.set_fault(fault::NO_START_PROCESSING);
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    let error = audio.start_processing().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(
        error.reason(),
        "start processing: the plugin has no start_processing"
    );
    assert!(!audio.is_processing());
}

#[test]
fn a_plugin_without_process_is_malformed_not_refused() {
    let lib = Lib::plain();
    lib.set_fault(fault::NO_PROCESS);
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    let error = audio
        .start_processing()
        .unwrap()
        .process(Process::<f32>::new(frames()).audio_outputs(&mut out))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(error.reason(), "process a block: the plugin has no process");
}

/// A port of no channels has a view of no frames, and the block reaches the plugin.
#[test]
fn a_port_of_no_channels_takes_a_view_of_no_frames() {
    let lib = Lib::plain();
    let entry = lib.entry();
    lib.set_port_shape(0, u64::MAX);
    let (mut plugin, mut processor) = activate(make(&entry, EFFECT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let input = [AudioInput::Buffer(AudioBuffer::from(
        Planes::<f32>::new(&[], ChannelCount::EMPTY).unwrap(),
    ))];
    let mut out = [AudioBufferMut::from(
        PlanesMut::<f32>::new(&mut [], ChannelCount::EMPTY).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(frames())
                .audio_inputs(&input)
                .audio_outputs(&mut out),
        )
        .unwrap();
    let ports: Vec<_> = lib
        .of_kind(kind::BUFFER)
        .iter()
        .map(|r| (r.i[0], r.i[2]))
        .collect();
    // (is-input, channel count) of the one port each way.
    assert_eq!(ports, [(1, 0), (0, 0)]);
    lib.set_port_shape(2, u64::MAX);
}

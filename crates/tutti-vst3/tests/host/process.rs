//! A block through the gain effect and the instrument: the figures the plugin must produce from what the
//! host sent, what the plugin saw, and every block the host refuses before calling the plugin.

use tutti_buffers::{ChannelCount, Float, Planes, PlanesMut};
use tutti_midi1::channel_voice::NoteNumber;

use tutti_units::{Beat, Bpm, Frame, Losses, Samples, Velocity};
use tutti_vst3::{
    AudioBuffer, AudioBufferMut, AudioInput, BlockCapacity, BusChannel, ChangeCapacity,
    ContextRequirements, Direction, ErrorKind, Event, EventBody, EventCapacity, EventFlags,
    MediaType, NoteId, NoteOff, NoteOn, OutChanges, OutEvents, Process, ProcessMode, ProposalReply,
    SignatureNumber, SilenceFlags, SpeakerMask, TimeSignature, Transport,
};
use tutti_vst3_sys::Steinberg::{kNotImplemented, kResultFalse};
use tutti_vst3_test_plugin::{BAD_TRESULT, GAIN_CLASS, INSTRUMENT_CLASS, call, ext, fault, kind};

use crate::blocks::{
    self, GAIN, Io, METER, Opts, Synth, at, aux_in, main_in, point, queue, stored,
};
use crate::fixture::{
    FRAMES, Lib, Rig, call_of, capacities, make, rig, rig_with, rig_with_exts, setup,
};

fn rate() -> f64 {
    crate::fixture::RATE
}

fn pitch(p: u8) -> NoteNumber {
    NoteNumber::new(p).unwrap()
}

fn velocity(v: f64) -> Velocity {
    Velocity::new(v).unwrap()
}

fn on(p: u8, v: f64) -> Event<'static> {
    Event::new(EventBody::NoteOn(NoteOn::new(
        BusChannel::new(0),
        pitch(p),
        velocity(v),
    )))
}

fn off(p: u8) -> Event<'static> {
    Event::new(EventBody::NoteOff(NoteOff::new(
        BusChannel::new(0),
        pitch(p),
        velocity(0.0),
    )))
}

/// Runs a gain block of `F` and returns the output and the records the plugin made of it.
fn gain_block<F: Float>(rig: &mut Rig, io: &mut Io<F>, opts: Opts<'_>) -> blocks::Silence {
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    if !audio.is_processing() {
        audio.start_processing().unwrap();
    }
    blocks::gain(&mut audio, io, opts).unwrap()
}

fn gain_is_the_inputs_times_the_gain<F: Float>() {
    let mut rig = rig::<F>(GAIN_CLASS);
    let mut io = Io::<F>::new(FRAMES);
    gain_block(&mut rig, &mut io, Opts::default());
    for c in 0..2 {
        for i in 0..FRAMES {
            assert_eq!(
                io.out(c, i),
                stored::<F>(main_in(c, i)),
                "channel {c} sample {i}"
            );
        }
    }
    // The gain follows the curve: 1.0 until 16, 0.5 from 16 (0.25 normalized), 1.5 from 48 (0.75).
    let changes = [point(16, 0.25), point(48, 0.75)];
    let queues = [queue(GAIN, &changes)];
    gain_block(
        &mut rig,
        &mut io,
        Opts {
            changes: &queues,
            ..Opts::default()
        },
    );
    for c in 0..2 {
        for i in 0..FRAMES {
            let g = if i < 16 {
                1.0
            } else if i < 48 {
                0.5
            } else {
                1.5
            };
            assert_eq!(
                io.out(c, i),
                stored::<F>(main_in(c, i) * g),
                "channel {c} sample {i}"
            );
        }
    }
    // The last value stays for the next block, which has no change.
    gain_block(&mut rig, &mut io, Opts::default());
    for i in 0..FRAMES {
        assert_eq!(io.out(0, i), stored::<F>(main_in(0, i) * 1.5));
    }
}

#[test]
fn gain_f32() {
    gain_is_the_inputs_times_the_gain::<f32>();
}

#[test]
fn gain_f64() {
    gain_is_the_inputs_times_the_gain::<f64>();
}

#[test]
fn the_plugin_is_told_the_block_it_is_given() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(40);
    let _ = rig.lib.records();
    gain_block(&mut rig, &mut io, Opts::default());
    let records = rig.lib.records();
    let process: Vec<_> = records.iter().filter(|r| r.kind == kind::PROCESS).collect();
    assert_eq!(process.len(), 1);
    // numSamples, realtime (0) | 32-bit (0), one input bus, one output bus.
    assert_eq!(process[0].a, 40);
    assert_eq!(process[0].b, 0);
    assert_eq!(process[0].c & 0xFF, 2, "a buffer for each input bus");
    assert_eq!((process[0].c >> 8) & 0xFF, 1);
    assert!(records.iter().all(|r| r.kind != kind::ILLEGAL));
    let buses: Vec<_> = records
        .iter()
        .filter(|r| r.kind == kind::PROCESS_BUS)
        .collect();
    assert_eq!(buses.len(), 3);
    // The stereo buses have every channel pointer set; the mono aux bus has its one.
    let channels: Vec<_> = buses.iter().map(|r| (r.b & 0xFFFF, r.b >> 16)).collect();
    assert_eq!(channels, [(2, 1), (1, 1), (2, 1)]);
}

#[test]
fn the_aux_bus_is_added_only_when_it_is_active_and_an_inactive_one_is_given_a_silent_buffer() {
    for active in [false, true] {
        let lib = Lib::new();
        let plugin = make(&lib, GAIN_CLASS);
        let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
        plugin.activate_default_buses().unwrap();
        if active {
            plugin.activate_bus(MediaType::Audio, Direction::Input, 1)
        } else {
            plugin.deactivate_bus(MediaType::Audio, Direction::Input, 1)
        }
        .unwrap();
        let (input, output) = capacities();
        let (plugin, processor) = plugin.activate(input, output).unwrap();
        let mut rig = Rig {
            processor,
            plugin,
            lib,
        };
        let mut io = Io::<f32>::new(FRAMES);
        let _ = rig.lib.records();
        gain_block(
            &mut rig,
            &mut io,
            Opts {
                aux: active,
                ..Opts::default()
            },
        );
        for c in 0..2 {
            for i in 0..FRAMES {
                let aux = if active { aux_in(i) } else { 0.0 };
                assert_eq!(
                    io.out(c, i),
                    main_in(c, i) + aux,
                    "aux {active} channel {c} sample {i}"
                );
            }
        }
        // The plugin saw the aux bus either way: with the app's buffer, or the binding's silent one.
        let aux_bus = rig
            .lib
            .of_kind(kind::PROCESS_BUS)
            .into_iter()
            .find(|r| r.a == 1 << 8)
            .expect("the aux input bus");
        assert_eq!(aux_bus.b & 0xFFFF, 1, "one channel");
        assert_eq!(aux_bus.b >> 16, 1, "its pointer is set");
        assert_eq!(
            aux_bus.c,
            if active { 0 } else { 1 },
            "an inactive bus is flagged silent"
        );
    }
}

#[test]
fn a_block_must_carry_a_buffer_for_each_active_bus_and_none_for_an_inactive_one() {
    for (aux_active, pass_aux) in [(true, false), (false, true)] {
        let lib = Lib::new();
        let plugin = make(&lib, GAIN_CLASS);
        let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
        plugin.activate_default_buses().unwrap();
        if aux_active {
            plugin.activate_bus(MediaType::Audio, Direction::Input, 1)
        } else {
            plugin.deactivate_bus(MediaType::Audio, Direction::Input, 1)
        }
        .unwrap();
        let (input, output) = capacities();
        let (plugin, processor) = plugin.activate(input, output).unwrap();
        let mut rig = Rig {
            processor,
            plugin,
            lib,
        };
        let mut io = Io::<f32>::new(FRAMES);
        let _ = rig.lib.records();
        let mut audio = rig
            .plugin
            .enter_on_main_thread(&mut rig.processor)
            .unwrap()
            .0;
        audio.start_processing().unwrap();
        let error = blocks::gain(
            &mut audio,
            &mut io,
            Opts {
                aux: pass_aux,
                ..Opts::default()
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(call_of(&error), "process a block");
        drop(audio);
        assert!(rig.lib.of_kind(kind::PROCESS).is_empty());
    }
}

#[test]
fn input_silence_flags_reach_the_plugin_and_the_output_flags_come_back() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    let _ = rig.lib.records();
    let out = gain_block(
        &mut rig,
        &mut io,
        Opts {
            main_silence: SilenceFlags::first_n(2),
            ..Opts::default()
        },
    );
    assert_eq!(
        out.bits(),
        0b11,
        "a silent main input and no aux give a silent output"
    );
    let buses = rig.lib.of_kind(kind::PROCESS_BUS);
    // The input bus is `dir 0`, the output `dir 1`; `c` is the flags the plugin read.
    let input = buses.iter().find(|r| r.a & 0xFF == 0).unwrap();
    assert_eq!(input.c, 0b11);
    let out = gain_block(&mut rig, &mut io, Opts::default());
    assert_eq!(out.bits(), 0, "an audible input is not flagged");
    let out = gain_block(
        &mut rig,
        &mut io,
        Opts {
            main_silence: SilenceFlags::first_n(1),
            ..Opts::default()
        },
    );
    assert_eq!(
        out.bits(),
        0,
        "one silent channel of two is not a silent bus"
    );
}

#[test]
fn an_in_place_block_reads_what_the_output_holds() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    io.out.copy_from_slice(&io.main);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    gain_block(
        &mut rig,
        &mut io,
        Opts {
            changes: &queues,
            in_place: true,
            ..Opts::default()
        },
    );
    for c in 0..2 {
        for i in 0..FRAMES {
            assert_eq!(io.out(c, i), main_in(c, i) * 0.5);
        }
    }
}

#[test]
fn the_meter_is_written_out_as_a_parameter_change_at_the_blocks_peak() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    gain_block(
        &mut rig,
        &mut io,
        Opts {
            out_changes: Some(&mut out),
            ..Opts::default()
        },
    );
    let peak = (0..FRAMES).map(|i| main_in(0, i).abs()).fold(0.0, f64::max);
    let mut seen = Vec::new();
    for (id, points) in out.iter() {
        seen.push((
            id.get(),
            points
                .iter()
                .map(|p| (p.offset.get(), p.value.get()))
                .collect::<Vec<_>>(),
        ));
    }
    assert_eq!(seen, [(METER, vec![(0, peak)])]);
    // The named iterator knows its length, clones to the same items and `for` takes the list by reference.
    let iter = out.iter();
    assert_eq!(iter.len(), 1);
    let again = iter.clone();
    assert_eq!(iter.count(), again.count());
    let mut by_reference = 0;
    for (id, _) in &out {
        assert_eq!(id.get(), METER);
        by_reference += 1;
    }
    assert_eq!(by_reference, 1);
    assert_eq!(out.losses().total(), 0);
    assert_eq!(rig.processor.counts().changes_lost.total(), 0);
}

#[test]
fn a_block_may_flush_parameters_without_audio() {
    flushes_without_audio::<f32>();
    flushes_without_audio::<f64>();
}

fn flushes_without_audio<F: tutti_buffers::Float>() {
    let mut rig = rig::<F>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    audio
        .start_processing()
        .unwrap()
        .flush(&queues, &mut out)
        .unwrap();
    drop(audio);
    let records = rig.lib.records();
    let process: Vec<_> = records.iter().filter(|r| r.kind == kind::PROCESS).collect();
    assert_eq!(process.len(), 1);
    assert_eq!(process[0].a, 0, "no frames");
    let buses: Vec<_> = records
        .iter()
        .filter(|r| r.kind == kind::PROCESS_BUS)
        .collect();
    assert!(
        buses.iter().all(|r| r.b & 0xFFFF == 0),
        "every bus has no channels"
    );
    // The flushed value is what the next block starts from.
    let mut io = Io::<F>::new(FRAMES);
    gain_block(&mut rig, &mut io, Opts::default());
    assert_eq!(io.out(0, 3), main_in(0, 3) * 0.5);
}

#[test]
fn the_transport_the_plugin_reads_is_the_one_the_host_sent() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    let _ = rig.lib.records();
    gain_block(&mut rig, &mut io, Opts::default());
    let none = rig.lib.of_kind(kind::PROCESS_CONTEXT);
    assert_eq!(none.len(), 1);
    // No transport: only the system time is valid, with the setup's rate and the 120 bpm, 4/4 default.
    assert_eq!(none[0].a, 1 << 8);
    assert_eq!(none[0].x, rate());

    let mut transport = Transport::new();
    transport.playing = true;
    transport.cycle_active = true;
    transport.recording = true;
    transport.project_time_samples = 1000;
    transport.tempo = Some(Bpm::new(97.5).unwrap());
    transport.project_time_music = Some(Beat::new(12.5));
    transport.time_signature = Some(TimeSignature::new(
        SignatureNumber::new(3).unwrap(),
        SignatureNumber::new(8).unwrap(),
    ));
    let _ = rig.lib.records();
    gain_block(
        &mut rig,
        &mut io,
        Opts {
            transport: Some(&transport),
            ..Opts::default()
        },
    );
    let ctx = rig.lib.of_kind(kind::PROCESS_CONTEXT);
    assert_eq!(ctx.len(), 1);
    let state = ctx[0].a;
    for (bit, name) in [
        (1 << 1, "playing"),
        (1 << 2, "cycle active"),
        (1 << 3, "recording"),
        (1 << 8, "system time valid"),
        (1 << 9, "project time music valid"),
        (1 << 10, "tempo valid"),
        (1 << 13, "time signature valid"),
    ] {
        assert_ne!(state & bit, 0, "{name} is set: {state:#x}");
    }
    for (bit, name) in [
        (1 << 11, "bar position valid"),
        (1 << 12, "cycle valid"),
        (1 << 14, "smpte valid"),
        (1 << 15, "clock valid"),
        (1 << 17, "continuous time valid"),
        (1 << 18, "chord valid"),
    ] {
        assert_eq!(state & bit, 0, "{name} is clear: {state:#x}");
    }
}

#[test]
fn the_system_time_and_the_rate_are_the_bindings_and_the_system_time_strictly_increases() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    let transport = Transport::new();
    let _ = rig.lib.records();
    for block in 0..20 {
        // Blocks with and without a transport read one clock.
        let opts = if block % 2 == 0 {
            Opts {
                transport: Some(&transport),
                ..Opts::default()
            }
        } else {
            Opts::default()
        };
        gain_block(&mut rig, &mut io, opts);
    }
    let contexts = rig.lib.of_kind(kind::PROCESS_CONTEXT);
    assert_eq!(contexts.len(), 20);
    for context in &contexts {
        assert_ne!(context.a & (1 << 8), 0, "system time valid");
        assert_eq!(context.x, rate(), "the setup's rate");
    }
    assert!(
        contexts.windows(2).all(|w| w[0].b < w[1].b),
        "strictly increasing: {:?}",
        contexts.iter().map(|c| c.b).collect::<Vec<_>>()
    );
}

#[test]
fn the_context_requirements_are_what_the_plugin_declared() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    assert_eq!(
        plugin.context_requirements(),
        None,
        "the interface is not offered by default"
    );
    drop(plugin);
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::PROCESS_CONTEXT_REQUIREMENTS);
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    assert_eq!(
        plugin.context_requirements(),
        Some(
            ContextRequirements::SYSTEM_TIME
                | ContextRequirements::TEMPO
                | ContextRequirements::TRANSPORT_STATE
        )
    );
}

#[test]
fn a_plugin_that_does_not_ask_for_the_system_time_is_sent_none() {
    for (without, sent) in [(ext::NO_SYSTEM_TIME, false), (0, true)] {
        let mut rig = rig_with_exts::<f32>(GAIN_CLASS, ext::PROCESS_CONTEXT_REQUIREMENTS | without);
        let mut io = Io::<f32>::new(FRAMES);
        let _ = rig.lib.records();
        for _ in 0..3 {
            gain_block(&mut rig, &mut io, Opts::default());
        }
        let contexts = rig.lib.of_kind(kind::PROCESS_CONTEXT);
        assert_eq!(contexts.len(), 3);
        for context in &contexts {
            assert_eq!(context.a & (1 << 8) != 0, sent, "system time valid");
            assert_eq!(context.b != 0, sent, "systemTime {}", context.b);
        }
        if sent {
            assert!(contexts.windows(2).all(|w| w[0].b < w[1].b));
        }
    }
}

#[test]
fn a_prefetch_block_reaches_the_plugin_as_prefetch_and_not_under_an_offline_setup() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    let _ = rig.lib.records();
    gain_block(
        &mut rig,
        &mut io,
        Opts {
            prefetch: true,
            ..Opts::default()
        },
    );
    assert_eq!(rig.lib.of_kind(kind::PROCESS)[0].b & 0xFF, 1, "kPrefetch");
    drop(rig);

    let lib = Lib::new();
    let offline = setup().with_mode(ProcessMode::Offline);
    let mut rig = rig_with::<f32>(lib, GAIN_CLASS, offline, capacities().1.changes);
    let _ = rig.lib.records();
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    let error = blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            prefetch: true,
            ..Opts::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    blocks::gain(&mut audio, &mut io, Opts::default()).unwrap();
    drop(audio);
    assert_eq!(rig.lib.of_kind(kind::PROCESS)[0].b & 0xFF, 2, "kOffline");
}

#[test]
fn every_refused_block_leaves_the_plugin_uncalled() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    let mut io = Io::<f32>::new(FRAMES);
    audio.start_processing().unwrap();
    // The wrong sample type: an f32 setup given f64 buffers.
    let mut io64 = Io::<f64>::new(FRAMES);
    assert_eq!(
        blocks::gain(&mut audio, &mut io64, Opts::default())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    // A block longer than the setup's largest.
    let mut long = Io::<f32>::new(crate::fixture::MAX_BLOCK + 1);
    assert_eq!(
        blocks::gain(&mut audio, &mut long, Opts::default())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    // An in-place input with channels the output does not have.
    let mut wrong_width = Io::<f32>::new(FRAMES);
    wrong_width.out.truncate(FRAMES);
    // Parameter queues: an unknown id, the same id twice, unsorted points, a point past the block, too many
    // queues, too many points.
    let one = [point(0, 0.5)];
    let unsorted = [point(5, 0.5), point(2, 0.5)];
    let past = [point(FRAMES, 0.5)];
    let many: Vec<_> = (0..9).map(|_| point(0, 0.5)).collect();
    let cases: Vec<(&str, Vec<tutti_vst3::ParamQueue<'_>>)> = vec![
        ("unknown id", vec![queue(12345, &one)]),
        ("duplicate id", vec![queue(GAIN, &one), queue(GAIN, &one)]),
        (
            "a duplicate id apart from the first, ids out of order",
            vec![queue(METER, &one), queue(GAIN, &one), queue(METER, &one)],
        ),
        (
            "a duplicate id apart from the first, after ids in order",
            vec![queue(GAIN, &one), queue(METER, &one), queue(GAIN, &one)],
        ),
        ("unsorted", vec![queue(GAIN, &unsorted)]),
        ("offset past the block", vec![queue(GAIN, &past)]),
        ("too many points", vec![queue(GAIN, &many)]),
        (
            "too many queues",
            (0..5).map(|_| queue(GAIN, &one)).collect(),
        ),
    ];
    let _ = rig.lib.records();
    for (name, queues) in &cases {
        let error = blocks::gain(
            &mut audio,
            &mut io,
            Opts {
                changes: queues,
                ..Opts::default()
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{name}");
        assert_eq!(call_of(&error), "process a block", "{name}");
    }
    assert!(
        rig.lib.of_kind(kind::PROCESS).is_empty(),
        "no refused block reached the plugin"
    );
    // Ids out of order with none repeated are a block the plugin gets.
    let queues = [queue(METER, &one), queue(GAIN, &one)];
    blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            changes: &queues,
            ..Opts::default()
        },
    )
    .unwrap();
}

#[test]
fn a_plugin_that_refuses_a_block_is_named_by_its_answer() {
    let cases = [
        (kResultFalse, ErrorKind::Refused),
        (kNotImplemented, ErrorKind::Unsupported),
        (BAD_TRESULT, ErrorKind::Malformed),
    ];
    for (result, expected) in cases {
        let mut rig = rig::<f32>(GAIN_CLASS);
        let mut io = Io::<f32>::new(FRAMES);
        let mut audio = rig
            .plugin
            .enter_on_main_thread(&mut rig.processor)
            .unwrap()
            .0;
        audio.start_processing().unwrap();
        rig.lib.set_result(call::PROCESS, result);
        let error = blocks::gain(&mut audio, &mut io, Opts::default()).unwrap_err();
        assert_eq!(error.kind(), expected, "tresult {result}");
        assert_eq!(error.tresult(), Some(result));
        assert_eq!(call_of(&error), "process a block");
    }
}

fn run_synth(
    rig: &mut Rig,
    frames: usize,
    events: &[tutti_events::Timed<Event<'_>>],
    out: &mut Vec<f32>,
) -> Result<SilenceFlags, tutti_vst3::Error> {
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    if !audio.is_processing() {
        audio.start_processing().unwrap();
    }
    blocks::synth(&mut audio, frames, events, out)
}

#[test]
fn the_instrument_plays_a_sine_between_note_on_and_note_off() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    let mut out: Vec<f32> = Vec::new();
    let events = [at(8, on(69, 0.5)), at(40, off(69))];
    let silence = run_synth(&mut rig, FRAMES, &events, &mut out).unwrap();
    assert_eq!(silence.bits(), 0);
    for c in 0..2 {
        for k in 0..FRAMES {
            let want = if (8..40).contains(&k) {
                0.5 * (std::f64::consts::TAU * 440.0 * (k - 8) as f64 / rate()).sin()
            } else {
                0.0
            };
            assert!(
                (f64::from(out[c * FRAMES + k]) - want).abs() < 1e-5,
                "channel {c} frame {k}: {} vs {want}",
                out[c * FRAMES + k]
            );
        }
    }
    // Nothing sounds now: the plugin says so.
    let silence = run_synth(&mut rig, FRAMES, &[], &mut out).unwrap();
    assert_eq!(silence.bits(), 0b11);
    assert!(out.iter().all(|&s| s == 0.0));
}

#[test]
fn a_note_off_by_id_ends_the_note_it_names() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    let mut out: Vec<f32> = Vec::new();
    let id = NoteId::new(7).unwrap();
    let start = Event::new(EventBody::NoteOn(
        NoteOn::new(BusChannel::new(0), pitch(60), velocity(1.0)).with_note_id(id),
    ));
    let stop = Event::new(EventBody::NoteOff(
        NoteOff::new(BusChannel::new(0), pitch(61), velocity(0.0)).with_note_id(id),
    ));
    run_synth(&mut rig, FRAMES, &[at(0, start), at(10, stop)], &mut out).unwrap();
    assert_ne!(out[5], 0.0);
    assert_eq!(
        out[20], 0.0,
        "the note ended at frame 10, though the pitch differs"
    );
}

#[test]
fn the_instrument_hands_back_every_event_it_was_given() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    // Output bus 0 is "Notes Out"; it must be active for the plugin's events to be taken.
    let mut out: Vec<f32> = Vec::new();
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 256));
    let events = [
        at(2, on(60, 0.25).with_flags(EventFlags::IS_LIVE)),
        at(9, off(60)),
    ];
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &events,
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut out,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    assert_eq!(out_events.len(), 2);
    assert_eq!(out_events.losses().total(), 0);
    let mut it = out_events.iter();
    let first = it.next().unwrap();
    assert_eq!(first.offset.get(), 2);
    assert!(matches!(first.value.body, EventBody::NoteOn(n) if n.pitch.get() == 60));
    assert_eq!(first.value.bus, 0);
    let second = it.next().unwrap();
    assert_eq!(second.offset.get(), 9);
    assert!(matches!(second.value.body, EventBody::NoteOff(n) if n.pitch.get() == 60));
}

#[test]
fn an_out_event_list_smaller_than_the_plugins_output_counts_what_it_lost() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    let mut out: Vec<f32> = Vec::new();
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(1, 64));
    let events = [
        at(2, on(60, 0.25)),
        at(3, on(62, 0.25)),
        at(4, on(64, 0.25)),
    ];
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &events,
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut out,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    // The plugin's three events fit the activation's room (32): the user's list takes one and counts the rest.
    assert_eq!(out_events.len(), 1);
    assert_eq!(out_events.losses().refused, 2);
}

#[test]
fn an_event_list_longer_than_the_activation_capacity_is_refused() {
    let lib = Lib::new();
    let mut rig = rig_with::<f32>(lib, INSTRUMENT_CLASS, setup(), ChangeCapacity::new(4, 8));
    let events: Vec<_> = (0..40).map(|i| at(i, on(60, 0.5))).collect();
    let mut out: Vec<f32> = Vec::new();
    let error = run_synth(&mut rig, FRAMES, &events, &mut out).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(rig.lib.of_kind(kind::PROCESS).is_empty());
}

#[test]
fn an_event_the_plugin_must_not_receive_is_refused_before_the_call() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    let mut out: Vec<f32> = Vec::new();
    let plugin_range = NoteId::new(-2000).unwrap();
    let cases: Vec<(&str, Event<'static>)> = vec![
        ("bus past the event buses", on(60, 0.5).with_bus(3)),
        (
            "channel past the bus",
            Event::new(EventBody::NoteOn(NoteOn::new(
                BusChannel::new(16),
                pitch(60),
                velocity(0.5),
            ))),
        ),
        (
            "a note id in the plugin's range",
            Event::new(EventBody::NoteOn(
                NoteOn::new(BusChannel::new(0), pitch(60), velocity(0.5))
                    .with_note_id(plugin_range),
            )),
        ),
    ];
    for (name, event) in cases {
        let events = [at(0, event)];
        let error = run_synth(&mut rig, FRAMES, &events, &mut out).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{name}");
        assert_eq!(call_of(&error), "process a block", "{name}");
    }
    // The event list was built for another length than the block.
    let events = [at(0, on(60, 0.5))];
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    assert!(audio.is_processing());
    let error = Synth {
        frames: FRAMES,
        events: &events,
        events_frames: Some(FRAMES / 2),
        out_events: None,
        out_changes: None,
        out: &mut out,
    }
    .run(&mut audio)
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    drop(audio);
    assert!(rig.lib.of_kind(kind::PROCESS).is_empty());
}

#[test]
fn an_in_place_input_without_an_output_bus_of_its_index_and_width_is_refused_uncalled() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    plugin.activate_default_buses().unwrap();
    plugin
        .activate_bus(MediaType::Audio, Direction::Input, 1)
        .unwrap();
    let (input, output) = capacities();
    let (plugin, processor) = plugin.activate(input, output).unwrap();
    let mut rig = Rig {
        processor,
        plugin,
        lib,
    };
    let mut io = Io::<f32>::new(FRAMES);
    let _ = rig.lib.records();
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    // The mono aux input has no output bus of index 1.
    let error = blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            aux: true,
            aux_in_place: true,
            ..Opts::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(call_of(&error), "process a block");
    drop(audio);
    assert!(rig.lib.of_kind(kind::PROCESS).is_empty());
}

/// The plugin is told no, and what the app did not ask for is no loss.
#[test]
fn an_output_list_the_app_did_not_give_refuses_the_plugins_writes_and_loses_nothing() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    gain_block(&mut rig, &mut io, Opts::default());
    let writes = rig.lib.of_kind(kind::PROCESS_OUT_PARAM);
    assert_eq!(writes.len(), 1, "the gain plugin writes its meter point");
    assert_eq!((writes[0].a, writes[0].b), (0, -1), "it got no queue");
    assert_eq!(rig.processor.counts().changes_lost, Losses::ZERO);

    let mut rig = self::rig::<f32>(INSTRUMENT_CLASS);
    let mut data: Vec<f32> = Vec::new();
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &[at(2, on(60, 0.25)), at(9, off(60))],
        events_frames: None,
        out_events: None,
        out_changes: None,
        out: &mut data,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    let writes = rig.lib.of_kind(kind::PROCESS_OUT_EVENT);
    assert_eq!(writes.len(), 2, "the instrument hands each event back");
    assert!(writes.iter().all(|write| write.a != 0), "each is refused");
    assert_eq!(rig.processor.counts().events_lost, Losses::ZERO);
}

/// A flush has no list to give for events, so the app cannot have declined them.
#[test]
fn an_event_the_plugin_writes_in_a_flush_is_refused_and_lost() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    rig.lib.set_fault(fault::OUT_EVENT_PPQ_BACKWARDS); // two events
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio
        .start_processing()
        .unwrap()
        .flush(&[], &mut out)
        .unwrap();
    drop(audio);
    let answers: Vec<_> = rig
        .lib
        .of_kind(kind::PROCESS_OUT_EVENT)
        .iter()
        .map(|r| r.a)
        .collect();
    assert_eq!(answers, [i64::from(kResultFalse); 2]);
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(2));

    // A block without frames is no flush: the app could have given a list.
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: 0,
        events: &[],
        events_frames: None,
        out_events: None,
        out_changes: None,
        out: &mut Vec::<f32>::new(),
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    assert_eq!(rig.lib.of_kind(kind::PROCESS_OUT_EVENT).len(), 2);
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(2));
}

/// The plugin wrote one point, which the app's list has no room for: no parameter, or no point of one.
#[test]
fn a_point_the_apps_list_has_no_room_for_is_a_loss_of_the_list() {
    for capacity in [ChangeCapacity::new(0, 8), ChangeCapacity::new(4, 0)] {
        let mut rig = rig::<f32>(GAIN_CLASS);
        let mut io = Io::<f32>::new(FRAMES);
        let mut out = OutChanges::with_capacity(capacity);
        for block in 1..=2 {
            let opts = Opts {
                out_changes: Some(&mut out),
                ..Opts::default()
            };
            gain_block(&mut rig, &mut io, opts);
            assert_eq!(out.losses(), Losses::refused(block), "{capacity:?}");
        }
        assert_eq!(rig.processor.counts().changes_lost, Losses::ZERO);
    }
}

/// A bus of no channels (`kEmpty`) has a view of no frames, and the block goes through.
#[test]
fn a_bus_of_no_channels_takes_a_view_of_no_frames() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::EMPTY_ARRANGEMENTS);
    for (aux, out) in [
        (SpeakerMask::EMPTY, SpeakerMask::STEREO),
        (SpeakerMask::MONO, SpeakerMask::EMPTY),
    ] {
        let mut plugin = make(&lib, GAIN_CLASS)
            .setup_processing::<f32>(setup())
            .unwrap();
        let reply = plugin
            .set_bus_arrangements(&[SpeakerMask::STEREO, aux], &[out])
            .unwrap();
        assert_eq!(reply, ProposalReply::Accepted);
        plugin.activate_default_buses().unwrap();
        plugin
            .activate_bus(MediaType::Audio, Direction::Input, 1)
            .unwrap();
        let (send, reserve) = capacities();
        let (mut plugin, mut processor) = plugin.activate(send, reserve).unwrap();
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();

        let input: Vec<f32> = (0..2 * FRAMES).map(|i| i as f32 / 512.0).collect();
        let silent = [0.0f32; FRAMES];
        let aux_view = if aux == SpeakerMask::EMPTY {
            Planes::new(&silent[..0], ChannelCount::EMPTY)
        } else {
            Planes::new(&silent[..], ChannelCount::MONO)
        };
        let inputs = [
            AudioInput::Buffer(AudioBuffer::from(
                Planes::new(&input, ChannelCount::STEREO).unwrap(),
            )),
            AudioInput::Buffer(AudioBuffer::from(aux_view.unwrap())),
        ];
        let mut data = [9.0f32; 2 * FRAMES];
        let view = if out == SpeakerMask::EMPTY {
            PlanesMut::new(&mut data[..0], ChannelCount::EMPTY)
        } else {
            PlanesMut::new(&mut data, ChannelCount::STEREO)
        };
        let mut outputs = [AudioBufferMut::from(view.unwrap())];
        audio
            .start_processing()
            .unwrap()
            .process(
                Process::<f32>::new(Samples::new(FRAMES))
                    .audio_inputs(&inputs)
                    .audio_outputs(&mut outputs),
            )
            .unwrap();
        if out != SpeakerMask::EMPTY {
            // Gain 1 and an aux bus that adds nothing.
            assert_eq!(&data[..], &input[..]);
        }
    }
}

/// What `activate` reserves for one direction is that direction's: the app's input lists and the plugin's
/// output lists have their own capacities.
#[test]
fn each_direction_of_a_block_has_its_own_capacity() {
    let run = |input: BlockCapacity, output: BlockCapacity| {
        let lib = Lib::new();
        let mut plugin = make(&lib, GAIN_CLASS)
            .setup_processing::<f32>(setup())
            .unwrap();
        plugin.activate_default_buses().unwrap();
        let (mut plugin, mut processor) = plugin.activate(input, output).unwrap();
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        let points = [point(0, 0.25)];
        let changes = [queue(GAIN, &points)];
        let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
        let opts = Opts {
            changes: &changes,
            out_changes: Some(&mut out),
            ..Opts::default()
        };
        let done = blocks::gain(&mut audio, &mut Io::<f32>::new(FRAMES), opts)
            .map(drop)
            .map_err(|e| e.kind());
        (done, out.iter().len(), audio.counts().changes_lost)
    };
    let (full, _) = capacities();
    let mut none = full;
    none.changes = ChangeCapacity::new(0, 0);
    assert_eq!(
        run(full, none),
        (Ok(()), 0, Losses::refused(1)),
        "the plugin has no queue to write; the app's change goes in"
    );
    assert_eq!(
        run(none, full),
        (Err(ErrorKind::InvalidInput), 0, Losses::ZERO),
        "the app has no queue to write"
    );
}

/// `continousTimeSamples` and `kContTimeValid` (1 << 17) come from the block's steady time, and only from it.
#[test]
fn the_steady_time_is_the_continuous_time_of_the_context() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    let mut data = [0f32; 2 * FRAMES];
    let input = [0f32; 2 * FRAMES];
    let mut run = |time: Option<u64>| {
        let inputs = [AudioInput::Buffer(AudioBuffer::from(
            Planes::new(&input, ChannelCount::STEREO).unwrap(),
        ))];
        let mut outputs = [AudioBufferMut::from(
            PlanesMut::new(&mut data, ChannelCount::STEREO).unwrap(),
        )];
        let mut block = Process::<f32>::new(Samples::new(FRAMES))
            .audio_inputs(&inputs)
            .audio_outputs(&mut outputs);
        if let Some(time) = time {
            block = block.steady_time(Frame::new(time));
        }
        let done = audio.start_processing().unwrap().process(block);
        done.map_err(|e| e.kind())
    };
    let _ = rig.lib.records();
    run(Some(54_321)).unwrap();
    run(None).unwrap();
    assert_eq!(
        run(Some(i64::MAX as u64 + 1)),
        Err(ErrorKind::InvalidInput),
        "past i64"
    );
    let records = rig.lib.records();
    let of = |k: u32| records.iter().filter(move |r| r.kind == k);
    let valid: Vec<bool> = of(kind::PROCESS_CONTEXT)
        .map(|r| r.a & (1 << 17) != 0)
        .collect();
    assert_eq!(
        valid,
        [true, false],
        "the refused block never reached the plugin"
    );
    let times: Vec<i64> = of(kind::PROCESS_CONTEXT2).map(|r| r.a).collect();
    assert_eq!(times, [54_321, 0]);
}

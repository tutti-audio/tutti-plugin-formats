use tutti_au::tutti_buffers::{ChannelCount, Planes, PlanesMut};
use tutti_au::tutti_units::{Frame, Samples};
use tutti_au::{AudioBufferMut, ErrorKind, Notices, Process, Processor, Status, component_type};
use tutti_au_test_plugin::Variant;

use super::allocations::count;
use super::support::{FRAMES, activate, apple, enable_inputs, instantiate, load, ramp, render};

trials!(
    every_output_bus_is_rendered_from_every_input_bus,
    a_unit_that_overwrites_what_it_pulls_does_not_change_the_hosts_input,
    a_unit_that_pulls_a_block_in_parts_gets_all_of_it,
    a_unit_that_answers_with_its_own_memory_is_copied_out,
    a_buffer_shorter_than_the_block_is_refused,
    an_output_the_unit_calls_silent_is_zero,
    an_input_with_nothing_connected_reads_as_silence,
    the_unit_gets_the_blocks_time,
    a_block_that_does_not_fit_is_refused,
    a_unit_that_does_not_render_gives_its_status,
    a_render_that_finds_the_units_process_ended_is_a_notice,
    the_processor_ends_with_its_activation,
    a_processor_renders_on_another_thread_while_the_plugin_is_dropped,
    reset_clears_a_version_2_units_delay_line,
    a_block_allocates_and_frees_nothing,
    a_blocks_inputs_may_live_shorter_than_its_outputs,
);

/// Output 0 is twice the first input plus the second, and output 1 the first.
fn assert_mix(processor: &mut Processor, frames: usize) {
    let (main, side) = (ramp(1.0, frames), ramp(1000.0, frames));
    let [mix, copy] = render(processor, [Some(&main), Some(&side)], frames).unwrap();
    let expected: Vec<f32> = main.iter().zip(&side).map(|(m, s)| 2.0 * m + s).collect();
    assert_eq!(mix, (expected, false));
    assert_eq!(copy, (main, false));
}

fn every_output_bus_is_rendered_from_every_input_bus() {
    let (_plugin, mut processor) = activate(load(Variant::Plain));
    assert_mix(&mut processor, FRAMES);
    assert_mix(&mut processor, 3);
}

fn a_unit_that_overwrites_what_it_pulls_does_not_change_the_hosts_input() {
    let (_plugin, mut processor) = activate(load(Variant::PullsInPlace));
    // The second output pulls the first input again: it reads the host's audio, not what the unit left.
    assert_mix(&mut processor, FRAMES);
}

fn a_unit_that_pulls_a_block_in_parts_gets_all_of_it() {
    let (_plugin, mut processor) = activate(load(Variant::PullsInParts));
    assert_mix(&mut processor, FRAMES);
}

fn a_unit_that_answers_with_its_own_memory_is_copied_out() {
    let (_plugin, mut processor) = activate(load(Variant::OwnMemory));
    assert_mix(&mut processor, FRAMES);
}

fn a_buffer_shorter_than_the_block_is_refused() {
    let (_plugin, mut processor) = activate(load(Variant::ShortMemory));
    let input = ramp(1.0, FRAMES);
    let error = render(&mut processor, [Some(&input), None], FRAMES).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
}

fn an_output_the_unit_calls_silent_is_zero() {
    let (_plugin, mut processor) = activate(load(Variant::Silent));
    let input = ramp(1.0, FRAMES);
    for output in render(&mut processor, [Some(&input), None], FRAMES).unwrap() {
        assert_eq!(output, (vec![0.0; 2 * FRAMES], true));
    }
}

fn an_input_with_nothing_connected_reads_as_silence() {
    let (_plugin, mut processor) = activate(load(Variant::Plain));
    // A block with a side input first, so that stale audio would show.
    assert_mix(&mut processor, FRAMES);
    let main = ramp(1.0, FRAMES);
    let [mix, _] = render(&mut processor, [Some(&main), None], FRAMES).unwrap();
    assert_eq!(mix.0, main.iter().map(|m| 2.0 * m).collect::<Vec<_>>());
}

fn the_unit_gets_the_blocks_time() {
    let (_plugin, mut processor) = activate(load(Variant::Time));
    let silence = Planes::new(&[], ChannelCount::EMPTY).unwrap();
    for (host_time, seen) in [(None, -1.0), (Some(77), 77.0)] {
        let mut out = [0.0; 4];
        let mut process = Process::new(Samples::new(2), Frame::new(4800));
        if let Some(ticks) = host_time {
            process = process.host_time(ticks);
        }
        processor
            .process(
                process
                    .audio_inputs(&[silence, silence])
                    .audio_outputs(&mut [
                        AudioBufferMut::from(
                            PlanesMut::new(&mut out, ChannelCount::STEREO).unwrap(),
                        ),
                        // An output that is not rendered.
                        AudioBufferMut::from(PlanesMut::new(&mut [], ChannelCount::EMPTY).unwrap()),
                    ]),
            )
            .unwrap();
        assert_eq!(out[..2], [4800.0, seen]);
    }
}

fn a_block_that_does_not_fit_is_refused() {
    let (_plugin, mut processor) = activate(load(Variant::Plain));
    let kind = |result: Result<_, tutti_au::Error>| result.map(|_| ()).unwrap_err().kind();
    let long = ramp(1.0, FRAMES + 1);
    assert_eq!(
        kind(render(&mut processor, [Some(&long), None], FRAMES + 1)),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(render(&mut processor, [None, None], 0)),
        ErrorKind::InvalidInput
    );
    let short = ramp(1.0, FRAMES - 1);
    assert_eq!(
        kind(render(&mut processor, [Some(&short), None], FRAMES)),
        ErrorKind::InvalidInput
    );
    let no_buses = processor.process(Process::new(Samples::new(FRAMES), Frame::new(0)));
    assert_eq!(no_buses.unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_mix(&mut processor, FRAMES);
}

fn a_unit_that_does_not_render_gives_its_status() {
    let (_plugin, mut processor) = activate(load(Variant::RenderFails));
    let error = render(&mut processor, [None, None], FRAMES).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(error.status(), Some(Status::new(-10863)));
}

fn a_render_that_finds_the_units_process_ended_is_a_notice() {
    let (plugin, mut processor) = activate(load(Variant::Invalidated));
    let _ = plugin.take_notices();
    let error = render(&mut processor, [None, None], FRAMES).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Invalidated);
    assert_eq!(plugin.take_notices(), Notices::INVALIDATED);
}

fn the_processor_ends_with_its_activation() {
    let (plugin, mut processor) = activate(load(Variant::Plain));
    let plugin = plugin.deactivate();
    let gone = render(&mut processor, [None, None], FRAMES).unwrap_err();
    assert_eq!(gone.kind(), ErrorKind::Gone);
    assert_eq!(processor.reset().unwrap_err().kind(), ErrorKind::Gone);

    let (plugin, mut processor) = activate(plugin);
    assert_mix(&mut processor, FRAMES);
    drop(plugin);
    let gone = render(&mut processor, [None, None], FRAMES).unwrap_err();
    assert_eq!(gone.kind(), ErrorKind::Gone);
}

fn a_processor_renders_on_another_thread_while_the_plugin_is_dropped() {
    let (plugin, mut processor) = activate(load(Variant::Plain));
    let (started, start) = std::sync::mpsc::channel();
    let audio = std::thread::spawn(move || {
        let input = ramp(1.0, FRAMES);
        let mut blocks = 0;
        loop {
            match render(&mut processor, [Some(&input), None], FRAMES) {
                Ok([mix, _]) => assert_eq!(mix.0[0], 2.0),
                Err(error) if error.kind() == ErrorKind::Busy => {}
                Err(error) => return error.kind(),
            }
            blocks += 1;
            if blocks == 10 {
                started.send(()).unwrap();
            }
        }
    });
    start.recv().unwrap();
    drop(plugin);
    assert_eq!(audio.join().unwrap(), ErrorKind::Gone);
}

fn reset_clears_a_version_2_units_delay_line() {
    let plugin = instantiate(apple(component_type::EFFECT, *b"dely")).unwrap();
    enable_inputs(&plugin);
    let (_plugin, mut processor) = activate(plugin);
    // Apple's delay is one second long by default: it is filled, and read one second later.
    let mut run = |reset: bool| {
        let loud = vec![0.5; 2 * FRAMES];
        let quiet = vec![0.0; 2 * FRAMES];
        let mut peak = 0.0f32;
        for block in 0..1000 {
            let filling = block < 100;
            if block == 100 && reset {
                processor.reset().unwrap();
            }
            let mut out = vec![0.0; 2 * FRAMES];
            let input = if filling { &loud } else { &quiet };
            processor
                .process(
                    Process::new(Samples::new(FRAMES), Frame::new(block * FRAMES as u64))
                        .audio_inputs(&[Planes::new(input, ChannelCount::STEREO).unwrap()])
                        .audio_outputs(&mut [AudioBufferMut::from(
                            PlanesMut::new(&mut out, ChannelCount::STEREO).unwrap(),
                        )]),
                )
                .unwrap();
            if block > 110 {
                peak = out.iter().fold(peak, |peak, sample| peak.max(sample.abs()));
            }
        }
        peak
    };
    assert!(run(false) > 0.1, "the delay repeats the sound");
    assert!(run(true) < 1e-3, "a reset delay repeats nothing");
}

fn a_block_allocates_and_frees_nothing() {
    for variant in [Variant::Plain, Variant::PullsInPlace, Variant::OwnMemory] {
        let (_plugin, mut processor) = activate(load(variant));
        let (main, side) = (ramp(1.0, FRAMES), ramp(5.0, FRAMES));
        let inputs = [&main, &side].map(|i| Planes::new(i, ChannelCount::STEREO).unwrap());
        let mut out = [vec![0.0; 2 * FRAMES], vec![0.0; 2 * FRAMES]];
        let [first, second] = &mut out;
        let mut outputs = [first, second]
            .map(|out| AudioBufferMut::from(PlanesMut::new(out, ChannelCount::STEREO).unwrap()));
        let mut run = |blocks: std::ops::Range<u64>| {
            for block in blocks {
                processor
                    .process(
                        Process::new(Samples::new(FRAMES), Frame::new(block * FRAMES as u64))
                            .audio_inputs(&inputs)
                            .audio_outputs(&mut outputs),
                    )
                    .unwrap();
            }
        };
        run(0..4);
        assert_eq!(count(|| run(4..100)), 0, "{variant:?}");
    }
    assert!(
        count(|| drop(vec![1u8; 9])) >= 2,
        "the count sees an allocation and a free"
    );
}

fn a_blocks_inputs_may_live_shorter_than_its_outputs() {
    fn shortest<'a, 'b, 'long>(
        inputs: &'a [Planes<'a, f32>],
        outputs: &'b mut [AudioBufferMut<'long>],
    ) -> Process<'a, 'b, 'long> {
        Process::new(Samples::new(FRAMES), Frame::new(0))
            .audio_inputs(inputs)
            .audio_outputs(outputs)
    }
    let _ = shortest;
}

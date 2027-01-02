//! Apple's units in a separate process, against the same units in this one.
//!
//! Every unit asked for a separate process is checked to be there. A system that cannot do that
//! fails these tests: none is skipped.
//!
//! Blocks are rendered on a thread with real-time priority. The main thread turns its run loop
//! meanwhile, as in an app, except where two units render at once or one is dropped as it renders:
//! there it waits.

use std::thread;
use std::time::{Duration, Instant};

use std::ffi::c_void;
use std::sync::mpsc;

use block2::RcBlock;
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, define_class, msg_send};
use objc2_audio_toolbox::{
    AUAudioUnit, AudioComponentDescription, AudioComponentInstantiationOptions,
};
use objc2_foundation::{
    NSDate, NSDictionary, NSError, NSKeyValueObservingOptions, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSRunLoop, NSString, ns_string,
};
use tutti_au::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_au::tutti_events::{Events, Timed};
use tutti_au::tutti_ump::midi1::MidiChannel;
use tutti_au::tutti_ump::midi1::channel_voice::NoteNumber;
use tutti_au::tutti_ump::midi2::{ChannelVoice, Velocity};
use tutti_au::tutti_ump::{Message, Ump};
use tutti_au::tutti_units::{Frame, SampleRate, Samples};
use tutti_au::{
    Active, AudioBufferMut, AudioUnitProcess, Component, ComponentId, ErrorKind, Event, Failed,
    FourCc, Host, Inactive, MidiEvent, Parameter, ParameterEvent, Plugin, Preset, Process,
    Processor, State, component_type,
};

use super::allocations::count;
use super::support::{apple, enable_inputs, main_thread, turn_until};

trials!(
    a_unit_asked_for_a_separate_process_is_not_loaded_in_this_one,
    parameters_are_the_same_in_both_processes,
    separate_units_load_one_after_another,
    many_separate_units_render_at_once,
    small_blocks_within_a_largest_block_of_512_sound_the_same,
    what_a_separate_unit_answers_to_a_small_largest_block,
    a_delay_sounds_the_same_at_every_block_size,
    a_lowpass_sounds_the_same_at_every_block_size,
    blocks_of_changing_sizes_sound_the_same,
    a_parameter_set_between_blocks_changes_the_sound_the_same,
    a_parameter_event_changes_the_sound_the_same,
    a_note_starts_at_its_frame_and_sounds_the_same,
    latency_and_tail_time_are_the_same,
    a_unit_activates_again_after_it_is_deactivated,
    a_state_saved_in_one_process_restores_in_the_other,
    two_units_render_at_a_time,
    a_unit_dropped_while_loading_leaves_the_next_one_working,
    a_unit_dropped_while_it_renders_ends_its_processor,
    a_dropped_unit_is_released,
    a_state_a_unit_does_not_take,
    the_edits_after_a_state,
    a_value_a_block_brings,
    a_block_allocates_and_frees_nothing_on_this_side,
    the_time_of_a_block_in_each_process,
);

/// The largest difference between a sample of a unit in a separate process and the same sample in
/// this one that still counts as the same sound: -120 dB below full scale.
const LARGEST_DIFFERENCE: f32 = 1e-6;

const SAMPLE_RATES: [f64; 2] = [44_100.0, 96_000.0];
const LARGEST_BLOCK: usize = 4096;

fn delay() -> ComponentId {
    apple(component_type::EFFECT, *b"dely")
}

fn lowpass() -> ComponentId {
    apple(component_type::EFFECT, *b"lpas")
}

/// Apple's peak limiter, which has a latency.
fn limiter() -> ComponentId {
    apple(component_type::EFFECT, *b"lmtr")
}

/// Apple's AUSampler, which plays a sine wave until it is given a sound.
fn sampler() -> ComponentId {
    apple(FourCc::new(*b"aumu"), *b"samp")
}

// The parameters used here, by the key paths the system gives a version 2 unit's.
const DELAY_MIX: &str = "global.0";
const DELAY_SECONDS: &str = "global.1";
const LOWPASS_CUTOFF: &str = "global.0";

/// Loads a unit, and checks that it is where `process` says.
fn load_in(id: ComponentId, process: AudioUnitProcess) -> Plugin<Inactive> {
    let component = Component::find(id).unwrap_or_else(|| panic!("the system has no unit {id}"));
    let mut instantiation = component.instantiate_in(&Host::new(main_thread()), process);
    let mut answer = None;
    turn_until("the system did not answer", || {
        answer = instantiation.try_take();
        answer.is_some()
    });
    let plugin = answer
        .expect("an answer")
        .unwrap_or_else(|error| panic!("the system could not load {id} as {process:?}: {error}"));
    let in_process = plugin.is_loaded_in_process();
    match process {
        AudioUnitProcess::Separate => assert!(
            !in_process,
            "asked for a separate process, but the system loaded {id} into this one: this system \
             cannot run the unit separately"
        ),
        _ => assert!(in_process, "the reference unit {id} is not in this process"),
    }
    enable_inputs(&plugin);
    plugin
}

/// The unit in this process, and the same unit in a separate one.
fn load_both(id: ComponentId) -> [Plugin<Inactive>; 2] {
    [AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate]
        .map(|process| load_in(id, process))
}

/// Turns the main run loop for `duration`.
fn turn_for(duration: Duration) {
    let until = Instant::now() + duration;
    turn_until("time stands", || Instant::now() >= until);
}

/// Which of the two a unit is, for a failure's message.
fn process_name<S: State>(plugin: &Plugin<S>) -> &'static str {
    if plugin.is_loaded_in_process() {
        "in this process"
    } else {
        "in a separate process"
    }
}

type Activation = Result<(Plugin<Active>, Processor), Failed>;

fn activate_once(plugin: Plugin<Inactive>, rate: f64, largest: usize) -> Activation {
    let rate = SampleRate::new(rate).expect("a rate");
    let largest = MaxBlock::new(Samples::new(largest)).expect("a block size");
    plugin.activate(rate, largest)
}

fn activate_at(plugin: Plugin<Inactive>, rate: f64, largest: usize) -> (Plugin<Active>, Processor) {
    let (id, process_name) = (plugin.component().id(), process_name(&plugin));
    activate_once(plugin, rate, largest).unwrap_or_else(|failed| {
        panic!(
            "{id} {process_name} did not activate at {rate} Hz with a largest block of \
             {largest}: {}",
            failed.into_parts().1
        )
    })
}

fn find_parameter(plugin: &Plugin<Inactive>, key_path: &str) -> Parameter {
    find_by_key_path(plugin.parameters(), key_path)
}

fn find_by_key_path(parameters: Vec<Parameter>, key_path: &str) -> Parameter {
    parameters
        .into_iter()
        .find(|parameter| parameter.key_path() == key_path)
        .unwrap_or_else(|| panic!("no parameter {key_path}"))
}

// The thread that renders.

#[repr(C)]
struct TimeConstraintPolicy {
    period: u32,
    computation: u32,
    constraint: u32,
    preemptible: i32,
}

#[repr(C)]
struct TimebaseInfo {
    numer: u32,
    denom: u32,
}

const TIME_CONSTRAINT_POLICY: u32 = 2;

unsafe extern "C" {
    safe fn pthread_self() -> usize;
    fn pthread_mach_thread_np(thread: usize) -> u32;
    fn thread_policy_set(
        thread: u32,
        flavor: u32,
        policy: *const TimeConstraintPolicy,
        count: u32,
    ) -> i32;
    fn mach_timebase_info(info: *mut TimebaseInfo) -> i32;
}

/// Gives this thread the priority of an audio thread that renders a block each `period`.
fn set_realtime_priority(period: Duration) {
    let mut timebase = TimebaseInfo { numer: 0, denom: 0 };
    // SAFETY: a place for the answer.
    assert_eq!(unsafe { mach_timebase_info(&mut timebase) }, 0);
    let ticks = |duration: Duration| {
        let ticks = duration.as_nanos() * u128::from(timebase.denom) / u128::from(timebase.numer);
        u32::try_from(ticks).expect("a period of some milliseconds")
    };
    let policy = TimeConstraintPolicy {
        period: ticks(period),
        computation: ticks((period / 2).min(Duration::from_millis(40))),
        constraint: ticks(period),
        preemptible: 1,
    };
    let words = (size_of::<TimeConstraintPolicy>() / size_of::<u32>()) as u32;
    // SAFETY: this thread's own port, and a policy of the size given.
    let status = unsafe {
        let thread = pthread_mach_thread_np(pthread_self());
        thread_policy_set(thread, TIME_CONSTRAINT_POLICY, &policy, words)
    };
    assert_eq!(status, 0, "the thread did not get real-time priority");
}

/// Runs `render` on a thread with real-time priority, while the main thread turns its run loop.
fn on_audio_thread<R: Send>(render: impl FnOnce() -> R + Send) -> R {
    thread::scope(|scope| {
        let audio = scope.spawn(|| {
            set_realtime_priority(Duration::from_secs_f64(512.0 / 48_000.0));
            render()
        });
        while !audio.is_finished() {
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.001);
            NSRunLoop::mainRunLoop().runUntilDate(&soon);
        }
        audio
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

// Rendering.

/// Two channels of sound.
type StereoSound = [Vec<f32>; 2];

/// Noise between -0.5 and 0.5 that depends on the channel and the frame alone.
fn noise(channel: u64, frame: u64) -> f32 {
    let mut bits = (frame << 1 | channel).wrapping_add(0x9e37_79b9_7f4a_7c15);
    bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((bits >> 40) as f32 / (1u32 << 24) as f32) - 0.5
}

/// One unit's processor, what it renders and what came out.
struct Recording {
    processor: Processor,
    process_name: &'static str,
    input_buses: usize,
    output_buses: usize,
    position: u64,
    sound: StereoSound,
}

impl Recording {
    fn new(plugin: &Plugin<Active>, processor: Processor) -> Self {
        Self {
            processor,
            process_name: process_name(plugin),
            input_buses: plugin.input_buses().len(),
            output_buses: plugin.output_buses().len(),
            position: 0,
            sound: [Vec::new(), Vec::new()],
        }
    }

    /// Renders the next block, and adds the first output bus to `sound`.
    fn render(&mut self, frames: usize, events: &[Timed<Event>]) {
        let start = self.position;
        let input: Vec<f32> = (0..2)
            .flat_map(|channel| (start..start + frames as u64).map(move |f| noise(channel, f)))
            .collect();
        let inputs = vec![Planes::new(&input, ChannelCount::STEREO).unwrap(); self.input_buses];
        let mut audio = vec![vec![7.0; 2 * frames]; self.output_buses];
        let mut outputs: Vec<AudioBufferMut<'_>> = audio
            .iter_mut()
            .map(|out| PlanesMut::new(out, ChannelCount::STEREO).unwrap().into())
            .collect();
        let block = Samples::new(frames);
        let process_name = self.process_name;
        self.processor
            .process(
                Process::new(block, Frame::new(start))
                    .audio_inputs(&inputs)
                    .audio_outputs(&mut outputs)
                    .in_events(Events::new(events, block).unwrap()),
            )
            .unwrap_or_else(|error| {
                panic!("the block at frame {start} of the unit {process_name} failed: {error}")
            });
        drop(outputs);
        let (left, right) = audio[0].split_at(frames);
        self.sound[0].extend_from_slice(left);
        self.sound[1].extend_from_slice(right);
        self.position += frames as u64;
    }
}

/// Renders `blocks` blocks of `frames` with each of the two, on an audio thread.
fn render_both(recordings: &mut [Recording; 2], frames: usize, blocks: usize) {
    on_audio_thread(|| {
        for recording in recordings {
            for _ in 0..blocks {
                recording.render(frames, &[]);
            }
        }
    });
}

/// The differences found by a test, all reported at its end.
#[derive(Default)]
struct Differences(Vec<String>);

impl Differences {
    /// Compares the sound of the unit in this process with that of the separate one.
    fn compare(&mut self, what: &str, [here, separate]: [&StereoSound; 2]) {
        assert!(
            here.iter().flatten().any(|&sample| sample != 0.0),
            "{what}: the unit in this process is silent, so there is nothing to compare"
        );
        let mut largest = 0.0f32;
        let mut differing: Option<(usize, usize)> = None;
        for (here, separate) in here.iter().zip(separate) {
            assert_eq!(here.len(), separate.len(), "{what}");
            for (frame, (a, b)) in here.iter().zip(separate).enumerate() {
                let difference = (a - b).abs();
                // A NaN is a difference too.
                if difference.is_nan() || difference > LARGEST_DIFFERENCE {
                    let (first, last) = differing.unwrap_or((frame, frame));
                    differing = Some((first.min(frame), last.max(frame)));
                }
                largest = largest.max(difference);
            }
        }
        println!(
            "{what}: largest difference {largest:e} over {} frames",
            here[0].len()
        );
        if let Some((first, last)) = differing {
            let late = (1..=LARGEST_BLOCK).find(|&shift| {
                shift < here[0].len()
                    && here[0]
                        .iter()
                        .zip(&separate[0][shift..])
                        .all(|(a, b)| (a - b).abs() <= LARGEST_DIFFERENCE)
            });
            self.0.push(format!(
                "{what}: differs from frame {first} to frame {last} of {}, by up to {largest:e} \
                 (left channel there: here {}, separate {}); the separate one is this one late by \
                 {late:?} frames",
                here[0].len(),
                here[0][first],
                separate[0][first],
            ));
        }
    }

    fn check_that(&mut self, ok: bool, what: impl FnOnce() -> String) {
        if !ok {
            self.0.push(what());
        }
    }

    fn assert_none(&self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

type ActiveBoth = ([Plugin<Active>; 2], [Recording; 2]);

/// Activates both, this process's first, and gives a recording of each.
fn activate_both(plugins: [Plugin<Inactive>; 2], rate: f64, largest: usize) -> ActiveBoth {
    let [here, separate] = plugins.map(|plugin| {
        let (plugin, processor) = activate_at(plugin, rate, largest);
        let recording = Recording::new(&plugin, processor);
        (plugin, recording)
    });
    ([here.0, separate.0], [here.1, separate.1])
}

fn sound_of_both(recordings: &[Recording; 2]) -> [&StereoSound; 2] {
    [&recordings[0].sound, &recordings[1].sound]
}

// The tests.

fn a_unit_asked_for_a_separate_process_is_not_loaded_in_this_one() {
    let mut differences = Differences::default();
    for id in [delay(), lowpass(), limiter(), sampler()] {
        let component = Component::find(id).unwrap_or_else(|| panic!("no unit {id}"));
        let host = Host::new(main_thread());
        let mut instantiation = component.instantiate_in(&host, AudioUnitProcess::Separate);
        let mut answer = None;
        turn_until("the system did not answer", || {
            answer = instantiation.try_take();
            answer.is_some()
        });
        match answer.expect("an answer") {
            Ok(plugin) => differences.check_that(!plugin.is_loaded_in_process(), || {
                format!("{id} was asked for separately and is loaded in this process")
            }),
            Err(error) => differences.check_that(false, || format!("{id} did not load: {error}")),
        }
    }
    differences.assert_none();
}

fn parameters_are_the_same_in_both_processes() {
    let mut differences = Differences::default();
    for id in [delay(), lowpass(), limiter()] {
        let [here, separate] = load_both(id).map(|plugin| {
            plugin
                .parameters()
                .iter()
                .map(|p| {
                    format!(
                        "{} at {} from {} to {} is {}",
                        p.key_path(),
                        p.address(),
                        p.min_value(),
                        p.max_value(),
                        p.value()
                    )
                })
                .collect::<Vec<_>>()
        });
        assert!(!here.is_empty(), "{id} has no parameters");
        differences.check_that(here == separate, || {
            format!("{id}: here {here:#?}\nseparate {separate:#?}")
        });
    }
    differences.assert_none();
}

/// More than a few, so that a unit that is not freed, or a limit on how many a process has had,
/// would show.
fn separate_units_load_one_after_another() {
    const UNITS: usize = 10;
    for number in 1..=UNITS {
        println!("separate unit number {number} of {UNITS}");
        let plugin = load_in(lowpass(), AudioUnitProcess::Separate);
        let (plugin, processor) = activate_at(plugin, 48_000.0, 512);
        let mut recording = Recording::new(&plugin, processor);
        on_audio_thread(|| (0..2).for_each(|_| recording.render(512, &[])));
        assert!(
            recording.sound[0].iter().any(|&sample| sample != 0.0),
            "separate unit number {number} is silent"
        );
    }
}

fn many_separate_units_render_at_once() {
    const UNITS: usize = 16;
    let reference = load_in(lowpass(), AudioUnitProcess::SystemDefault);
    let (reference, processor) = activate_at(reference, 48_000.0, 512);
    let mut reference = Recording::new(&reference, processor);
    on_audio_thread(|| (0..4).for_each(|_| reference.render(512, &[])));

    // The plugins stay on this thread; their recordings go to the audio thread.
    let (mut plugins, mut held) = (Vec::new(), Vec::new());
    for number in 1..=UNITS {
        println!("separate unit number {number} of {UNITS} held at once");
        let plugin = load_in(lowpass(), AudioUnitProcess::Separate);
        let (plugin, processor) = activate_at(plugin, 48_000.0, 512);
        held.push(Recording::new(&plugin, processor));
        plugins.push(plugin);
    }
    on_audio_thread(|| {
        for _ in 0..4 {
            for recording in &mut held {
                recording.render(512, &[]);
            }
        }
    });
    let mut differences = Differences::default();
    for (number, recording) in held.iter().enumerate() {
        differences.compare(
            &format!("separate unit number {} of {UNITS} held", number + 1),
            [&reference.sound, &recording.sound],
        );
    }
    differences.assert_none();
}

/// What a host does for blocks shorter than a separate unit takes as its largest.
fn small_blocks_within_a_largest_block_of_512_sound_the_same() {
    let mut differences = Differences::default();
    for rate in [44_100.0, 96_000.0, 192_000.0] {
        for id in [delay(), lowpass()] {
            let plugins = load_both(id);
            if id == delay() {
                shorten_the_delay(&plugins);
            }
            let (_plugins, mut recordings) = activate_both(plugins, rate, 512);
            on_audio_thread(|| {
                for recording in &mut recordings {
                    for frames in [16, 32, 64, 128] {
                        (0..1024 / frames).for_each(|_| recording.render(frames, &[]));
                    }
                }
            });
            differences.compare(
                &format!("{id} at {rate} Hz, blocks of 16 to 128 within 512"),
                sound_of_both(&recordings),
            );
        }
    }
    differences.assert_none();
}

/// Prints, and judges nothing: Apple states no smallest largest block, and may change what a unit
/// takes.
fn what_a_separate_unit_answers_to_a_small_largest_block() {
    let mut plugin = load_in(lowpass(), AudioUnitProcess::Separate);
    for (rate, largest) in [
        (44_100.0, 16),
        (44_100.0, 32),
        (96_000.0, 32),
        (96_000.0, 64),
        (192_000.0, 64),
        (192_000.0, 128),
    ] {
        let (back, answer) = match activate_once(plugin, rate, largest) {
            Ok((active, _processor)) => (active.deactivate(), "taken".to_owned()),
            Err(failed) => {
                let (plugin, error) = failed.into_parts();
                (plugin, format!("refused: {error}"))
            }
        };
        plugin = back;
        println!("a largest block of {largest} at {rate} Hz is {answer}");
    }
}

/// The delay is a second long at first: short enough here that echoes come out.
fn shorten_the_delay(plugins: &[Plugin<Inactive>; 2]) {
    for plugin in plugins {
        find_parameter(plugin, DELAY_SECONDS).set_value(0.001);
    }
}

/// A fresh pair for each rate and block size, so that each starts with its first block. The sizes
/// are ones a separate unit takes as its largest.
fn sounds_the_same_at_every_block_size(id: ComponentId, set_up: impl Fn(&[Plugin<Inactive>; 2])) {
    let mut differences = Differences::default();
    for (rate, sizes) in [(44_100.0, [32, 256, 4096]), (96_000.0, [64, 256, 4096])] {
        for frames in sizes {
            let plugins = load_both(id);
            set_up(&plugins);
            let (_plugins, mut recordings) = activate_both(plugins, rate, frames);
            render_both(&mut recordings, frames, (8192 / frames).max(4));
            differences.compare(
                &format!("{id} at {rate} Hz, blocks of {frames}"),
                sound_of_both(&recordings),
            );
        }
    }
    differences.assert_none();
}

fn a_delay_sounds_the_same_at_every_block_size() {
    sounds_the_same_at_every_block_size(delay(), shorten_the_delay);
}

fn a_lowpass_sounds_the_same_at_every_block_size() {
    // As it comes: the first block is the first one it renders with its own settings.
    sounds_the_same_at_every_block_size(lowpass(), |_| {});
}

fn blocks_of_changing_sizes_sound_the_same() {
    let mut differences = Differences::default();
    for rate in SAMPLE_RATES {
        for id in [delay(), lowpass()] {
            let plugins = load_both(id);
            if id == delay() {
                shorten_the_delay(&plugins);
            }
            let (_plugins, mut recordings) = activate_both(plugins, rate, LARGEST_BLOCK);
            on_audio_thread(|| {
                for recording in &mut recordings {
                    for frames in [512, 32, 4096, 33, 1000, 4096, 64] {
                        recording.render(frames, &[]);
                    }
                }
            });
            differences.compare(&format!("{id} at {rate} Hz"), sound_of_both(&recordings));
        }
    }
    differences.assert_none();
}

fn a_parameter_set_between_blocks_changes_the_sound_the_same() {
    let mut differences = Differences::default();
    for (id, key_path, value) in [
        (lowpass(), LOWPASS_CUTOFF, 200.0),
        (delay(), DELAY_MIX, 0.0),
    ] {
        for rate in SAMPLE_RATES {
            let (plugins, mut recordings) = activate_both(load_both(id), rate, 512);
            let (_unchanged, mut unchanged) = {
                let plugin = load_in(id, AudioUnitProcess::SystemDefault);
                let (plugin, processor) = activate_at(plugin, rate, 512);
                let recording = Recording::new(&plugin, processor);
                (plugin, recording)
            };
            render_both(&mut recordings, 512, 4);
            for plugin in &plugins {
                find_by_key_path(plugin.parameters(), key_path).set_value(value);
            }
            render_both(&mut recordings, 512, 4);
            on_audio_thread(|| (0..8).for_each(|_| unchanged.render(512, &[])));
            assert_ne!(
                recordings[0].sound, unchanged.sound,
                "{id}: the change is not heard"
            );
            differences.compare(
                &format!("{id} at {rate} Hz, {key_path} set after frame 2048"),
                sound_of_both(&recordings),
            );
        }
    }
    differences.assert_none();
}

/// Apple's low-pass takes a change at the start of its block, so no frame is claimed for it: the
/// two are compared, and a note shows that a frame reaches a separate unit.
fn a_parameter_event_changes_the_sound_the_same() {
    const FRAMES: usize = 512;
    const OFFSET: usize = 100;
    let mut differences = Differences::default();
    for rate in SAMPLE_RATES {
        let plugins = load_both(lowpass());
        let events = plugins.each_ref().map(|plugin| {
            [Timed::new(
                Samples::new(OFFSET),
                Event::from(ParameterEvent {
                    address: find_parameter(plugin, LOWPASS_CUTOFF).address(),
                    value: 200.0,
                    ramp: Samples::ZERO,
                }),
            )]
        });
        let (_plugins, mut recordings) = activate_both(plugins, rate, FRAMES);
        let (_unchanged, mut unchanged) = activate_both(load_both(lowpass()), rate, FRAMES);
        on_audio_thread(|| {
            for (recording, events) in recordings.iter_mut().zip(&events) {
                for block in 0..5 {
                    recording.render(FRAMES, if block == 2 { events } else { &[] });
                }
            }
        });
        render_both(&mut unchanged, FRAMES, 5);
        for (recording, unchanged) in recordings.iter().zip(&unchanged) {
            let first = recording.sound[0]
                .iter()
                .zip(&unchanged.sound[0])
                .position(|(a, b)| (a - b).abs() > LARGEST_DIFFERENCE);
            differences.check_that(first.is_some(), || {
                format!("at {rate} Hz the event changes nothing")
            });
            println!("at {rate} Hz the event is first heard at frame {first:?}");
        }
        differences.compare(
            &format!("at {rate} Hz, an event in a block"),
            sound_of_both(&recordings),
        );
    }
    differences.assert_none();
}

fn note_event(is_on: bool) -> Event {
    let key = NoteNumber::new(69).expect("a note number");
    let velocity = Velocity::new(0xc000);
    let voice = if is_on {
        ChannelVoice::note_on(key, velocity)
    } else {
        ChannelVoice::note_off(key, velocity)
    };
    Event::from(MidiEvent {
        cable: 0,
        packet: Ump::from(Message::midi2(MidiChannel::MIN, voice)),
    })
}

fn a_note_starts_at_its_frame_and_sounds_the_same() {
    const FRAMES: usize = 512;
    let mut differences = Differences::default();
    for rate in SAMPLE_RATES {
        let (_plugins, mut recordings) = activate_both(load_both(sampler()), rate, FRAMES);
        on_audio_thread(|| {
            for recording in &mut recordings {
                for block in 0..12 {
                    match block {
                        1 => recording
                            .render(FRAMES, &[Timed::new(Samples::new(100), note_event(true))]),
                        6 => recording
                            .render(FRAMES, &[Timed::new(Samples::new(7), note_event(false))]),
                        _ => recording.render(FRAMES, &[]),
                    }
                }
            }
        });
        for recording in &recordings {
            let first = recording.sound[0].iter().position(|&sample| sample != 0.0);
            // A sine wave may start at zero, and rises from there.
            let asked = FRAMES + 100;
            let on_time = first.is_some_and(|frame| (asked..asked + 32).contains(&frame));
            differences.check_that(on_time, || {
                format!("at {rate} Hz the note, at frame {asked}, is first heard at {first:?}")
            });
        }
        differences.compare(&format!("a note at {rate} Hz"), sound_of_both(&recordings));
    }
    differences.assert_none();
}

fn latency_and_tail_time_are_the_same() {
    const RATE: f64 = 48_000.0;
    let mut differences = Differences::default();
    for id in [delay(), lowpass(), limiter(), sampler()] {
        let (plugins, _recordings) = activate_both(load_both(id), RATE, 512);
        let [here, separate] = plugins
            .each_ref()
            .map(|plugin| (plugin.latency().get(), plugin.tail_time().get()));
        println!("{id} at {RATE} Hz: latency and tail {here:?}, separate {separate:?}");
        if id == limiter() {
            assert!(here.0 > 0.0, "the limiter is here for its latency");
        }
        differences.check_that(here == separate, || {
            format!("{id} at {RATE} Hz: here {here:?}, separate {separate:?}")
        });
    }
    differences.assert_none();
}

fn a_unit_activates_again_after_it_is_deactivated() {
    let mut differences = Differences::default();
    let mut plugins = load_both(lowpass());
    for rate in [44_100.0, 96_000.0, 44_100.0] {
        let (active, mut recordings) = activate_both(plugins, rate, 512);
        render_both(&mut recordings, 512, 4);
        differences.compare(
            &format!("activated at {rate} Hz"),
            sound_of_both(&recordings),
        );
        plugins = active.map(Plugin::deactivate);
        for recording in &mut recordings {
            let error = recording
                .processor
                .reset()
                .expect_err("the activation ended");
            assert_eq!(error.kind(), ErrorKind::Gone);
        }
    }
    differences.assert_none();
}

fn a_state_saved_in_one_process_restores_in_the_other() {
    use AudioUnitProcess::{Separate, SystemDefault};

    let mut differences = Differences::default();
    let settings: [(ComponentId, &[(&str, f32)]); 3] = [
        (delay(), &[(DELAY_MIX, 80.0), (DELAY_SECONDS, 0.002)]),
        (lowpass(), &[(LOWPASS_CUTOFF, 300.0)]),
        (sampler(), &[]),
    ];
    for (id, values) in settings {
        for (from, to) in [(SystemDefault, Separate), (Separate, SystemDefault)] {
            let source = load_in(id, from);
            for &(key_path, value) in values {
                find_parameter(&source, key_path).set_value(value);
            }
            let states = [
                source.full_state_for_document().expect("a state"),
                source.full_state().expect("a state"),
            ];
            for (state, for_document) in states.iter().zip([true, false]) {
                let mut target = load_in(id, to);
                let restored = if for_document {
                    target.set_full_state_for_document(state)
                } else {
                    target.set_full_state(state)
                };
                restored.unwrap_or_else(|error| panic!("{id} from {from:?} to {to:?}: {error}"));
                // A separate unit may tell of its new values a moment later.
                let read = |target: &Plugin<Inactive>| {
                    values
                        .iter()
                        .map(|&(key_path, _)| find_parameter(target, key_path).value())
                        .collect::<Vec<_>>()
                };
                let expected: Vec<_> = values.iter().map(|&(_, value)| value).collect();
                let start = Instant::now();
                while read(&target) != expected && start.elapsed() < Duration::from_secs(5) {
                    let soon = NSDate::dateWithTimeIntervalSinceNow(0.01);
                    NSRunLoop::mainRunLoop().runUntilDate(&soon);
                }
                let found = read(&target);
                println!(
                    "{id} to {to:?}: the values were read after {:?}",
                    start.elapsed()
                );
                let what = format!("{id} from {from:?} to {to:?}, for a document {for_document}");
                differences.check_that(found == expected, || {
                    format!("{what}: the values are {found:?}, not {expected:?}")
                });
                if values.is_empty() {
                    continue;
                }
                // The restored unit sounds as one in this process that was set by hand.
                let reference = load_in(id, SystemDefault);
                for &(key_path, value) in values {
                    find_parameter(&reference, key_path).set_value(value);
                }
                let (_plugins, mut recordings) = activate_both([reference, target], 48_000.0, 512);
                render_both(&mut recordings, 512, 4);
                differences.compare(&what, sound_of_both(&recordings));
            }
        }
    }
    differences.assert_none();
}

fn two_units_render_at_a_time() {
    const FRAMES: usize = 512;
    let mut differences = Differences::default();
    // Two of one unit with their own settings, so that neither can answer for the other, and a
    // second unit.
    let pairs = [(lowpass(), 200.0), (lowpass(), 5000.0), (delay(), 30.0)].map(|(id, value)| {
        let plugins = load_both(id);
        // The first parameter of each: the lowpass's cutoff, the delay's mix.
        for plugin in &plugins {
            find_parameter(plugin, "global.0").set_value(value);
        }
        activate_both(plugins, 48_000.0, FRAMES)
    });
    let (_plugins, mut recordings): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();

    // In turn on one thread.
    on_audio_thread(|| {
        for _ in 0..8 {
            for recording in recordings.iter_mut().flatten() {
                recording.render(FRAMES, &[]);
            }
        }
    });
    // And each on a thread of its own, at once.
    thread::scope(|scope| {
        for recording in recordings.iter_mut().flatten() {
            scope.spawn(|| {
                set_realtime_priority(Duration::from_secs_f64(FRAMES as f64 / 48_000.0));
                for _ in 0..64 {
                    recording.render(FRAMES, &[]);
                    thread::sleep(Duration::from_micros(200));
                }
            });
        }
    });
    for (number, recordings) in recordings.iter().enumerate() {
        differences.compare(
            &format!("unit {number} of three"),
            sound_of_both(recordings),
        );
    }
    differences.assert_none();
}

fn a_unit_dropped_while_loading_leaves_the_next_one_working() {
    let component = Component::find(lowpass()).expect("the lowpass");
    let host = Host::new(main_thread());
    for wait in [0, 5, 100] {
        let instantiation = component.instantiate_in(&host, AudioUnitProcess::Separate);
        let until = Instant::now() + Duration::from_millis(wait);
        turn_until("time stands", || Instant::now() >= until);
        // Not taken: the plugin, or the answer still on its way, is given up.
        drop(instantiation);
    }
    let until = Instant::now() + Duration::from_secs(1);
    turn_until("time stands", || Instant::now() >= until);

    let mut differences = Differences::default();
    let (_plugins, mut recordings) = activate_both(load_both(lowpass()), 48_000.0, 512);
    render_both(&mut recordings, 512, 4);
    differences.compare("after units given up", sound_of_both(&recordings));
    differences.assert_none();
}

fn a_unit_dropped_while_it_renders_ends_its_processor() {
    for round in 0..4 {
        let plugin = load_in(delay(), AudioUnitProcess::Separate);
        let (plugin, mut processor) = activate_at(plugin, 48_000.0, 512);
        // A change just before the end, whose events may still be on their way.
        find_by_key_path(plugin.parameters(), DELAY_MIX).set_value(round as f32);
        let (started, start) = std::sync::mpsc::channel();
        let audio = thread::spawn(move || {
            set_realtime_priority(Duration::from_secs_f64(512.0 / 48_000.0));
            let input = vec![0.25; 2 * 512];
            let mut output = vec![0.0; 2 * 512];
            let mut rendered_blocks = 0;
            for block in 0.. {
                let rendered = processor.process(
                    Process::new(Samples::new(512), Frame::new(block * 512))
                        .audio_inputs(&[Planes::new(&input, ChannelCount::STEREO).unwrap()])
                        .audio_outputs(&mut [AudioBufferMut::from(
                            PlanesMut::new(&mut output, ChannelCount::STEREO).unwrap(),
                        )]),
                );
                match rendered {
                    Ok(()) => {
                        rendered_blocks += 1;
                        if rendered_blocks == 5 {
                            started.send(()).unwrap();
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Busy => {}
                    Err(error) => return (error.kind(), error.to_string()),
                }
                thread::sleep(Duration::from_micros(200));
            }
            unreachable!("the plugin is dropped")
        });
        start
            .recv_timeout(Duration::from_secs(20))
            .expect("blocks render");
        drop(plugin);
        let (kind, error) = audio.join().expect("the audio thread");
        assert_eq!(kind, ErrorKind::Gone, "{error}");
    }
    let until = Instant::now() + Duration::from_millis(500);
    turn_until("time stands", || Instant::now() >= until);
}

fn a_block_allocates_and_frees_nothing_on_this_side() {
    const FRAMES: usize = 512;
    let mut differences = Differences::default();
    for (id, takes_audio) in [(delay(), true), (lowpass(), true), (sampler(), false)] {
        let plugin = load_in(id, AudioUnitProcess::Separate);
        let events = [
            Timed::new(
                Samples::new(10),
                Event::from(ParameterEvent {
                    address: plugin.parameters()[0].address(),
                    value: plugin.parameters()[0].value(),
                    ramp: Samples::ZERO,
                }),
            ),
            Timed::new(Samples::new(20), note_event(true)),
        ];
        // An effect has no use for notes.
        let events = if takes_audio {
            &events[..1]
        } else {
            &events[1..]
        };
        let (plugin, mut processor) = activate_at(plugin, 48_000.0, FRAMES);
        assert_eq!(plugin.output_buses().len(), 1, "{id}");
        let input = vec![0.25; 2 * FRAMES];
        let inputs = [Planes::new(&input, ChannelCount::STEREO).unwrap()];
        let inputs = &inputs[..plugin.input_buses().len()];
        let mut output = vec![0.0; 2 * FRAMES];
        let mut outputs = [AudioBufferMut::from(
            PlanesMut::new(&mut output, ChannelCount::STEREO).unwrap(),
        )];
        let counted = on_audio_thread(|| {
            let mut run = |blocks: std::ops::Range<u64>| {
                for block in blocks {
                    let length = Samples::new(FRAMES);
                    processor
                        .process(
                            Process::new(length, Frame::new(block * FRAMES as u64))
                                .audio_inputs(inputs)
                                .audio_outputs(&mut outputs)
                                .in_events(Events::new(events, length).unwrap()),
                        )
                        .unwrap();
                }
            };
            run(0..16);
            count(|| run(16..216))
        });
        differences.check_that(counted == 0, || {
            format!("{id}: {counted} allocations and frees in 200 blocks")
        });
    }
    differences.assert_none();
}

/// Whether each unit's object is released, in both processes, just loaded and after it was used,
/// with the crate's own observation of it. The check is a weak reference, which sees the object in
/// this process and not what Apple's process frees.
///
/// The controls are units made here, with and without an observer of `allParameterValues`: whether
/// they are released is printed and not judged, as Apple may change it. One that stays alive with
/// the observer alone shows that the check sees such a unit.
fn a_dropped_unit_is_released() {
    let mut units = Vec::new();
    let mut controls = Vec::new();
    for id in [delay(), sampler()] {
        for process in [AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate] {
            for is_used in [false, true] {
                // The main thread has no pool of its own here, as an app's has for each event.
                let unit = autoreleasepool(|_| {
                    let plugin = load_in(id, process);
                    let is_alive = plugin.unit_alive_check();
                    assert!(is_alive(), "the check sees a living unit");
                    if is_used {
                        use_and_drop(plugin);
                    }
                    is_alive
                });
                units.push((format!("{id} loaded as {process:?}, used {is_used}"), unit));
            }
            for is_observed in [false, true] {
                let unit = autoreleasepool(|_| {
                    let unit = bare_unit(id, process);
                    let weak = Weak::from_retained(&unit);
                    use_bare_unit(&unit, is_observed);
                    weak
                });
                let observed = if is_observed { "" } else { "not " };
                let what = format!("{id} made as {process:?}, {observed}observed");
                controls.push((what, unit));
            }
        }
    }
    let start = Instant::now();
    while (units.iter().any(|(_, is_alive)| is_alive())
        || controls.iter().any(|(_, unit)| unit.load().is_some()))
        && start.elapsed() < Duration::from_secs(5)
    {
        autoreleasepool(|_| turn_for(Duration::from_millis(50)));
    }
    for (what, unit) in controls {
        let is_alive = unit.load().is_some();
        println!("control, {what}: still alive {is_alive}");
    }
    let mut differences = Differences::default();
    for (what, is_alive) in units {
        differences.check_that(!is_alive(), || {
            format!("{what}: dropped and never released")
        });
    }
    differences.assert_none();
}

define_class!(
    // SAFETY: `NSObject` has no rules for subclasses, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "TuttiAuTestObserver"]
    struct IgnoringObserver;

    impl IgnoringObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(
            &self,
            _key: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary>,
            _context: *mut c_void,
        ) {
        }
    }
);

/// A unit made here through Apple's call, with nothing of the crate's on it.
fn bare_unit(id: ComponentId, process: AudioUnitProcess) -> Retained<AUAudioUnit> {
    let description = AudioComponentDescription {
        componentType: id.kind.get(),
        componentSubType: id.subtype.get(),
        componentManufacturer: id.manufacturer.get(),
        componentFlags: 0,
        componentFlagsMask: 0,
    };
    let options = match process {
        AudioUnitProcess::Separate => AudioComponentInstantiationOptions::LoadOutOfProcess,
        _ => AudioComponentInstantiationOptions(0),
    };
    // The unit crosses the threads as an address, with one retain of its own.
    let (send, receive) = mpsc::channel();
    let completion = RcBlock::new(move |unit: *mut AUAudioUnit, _: *mut NSError| {
        // SAFETY: the system passes a unit or null; it lives for the call and is retained here.
        let unit = unsafe { Retained::retain(unit) };
        let _ = send.send(unit.map(|unit| Retained::into_raw(unit) as usize));
    });
    // SAFETY: the block may be called on any thread, as what it holds is `Send`.
    unsafe {
        AUAudioUnit::instantiateWithComponentDescription_options_completionHandler(
            description,
            options,
            &completion,
        );
    }
    let mut answer = None;
    turn_until("the system did not answer", || {
        answer = receive.try_recv().ok();
        answer.is_some()
    });
    let unit = answer
        .flatten()
        .unwrap_or_else(|| panic!("the system did not load {id}"));
    // SAFETY: the address of the unit retained above, taken back once.
    unsafe { Retained::from_raw(unit as *mut AUAudioUnit) }.expect("a unit")
}

/// Reads the unit's parameters and gets it ready to render, as a use of it does, and observes it if
/// `is_observed`.
fn use_bare_unit(unit: &AUAudioUnit, is_observed: bool) {
    // SAFETY: calls on the main thread, on a unit that lives.
    unsafe {
        let _ = unit.parameterTree();
        unit.allocateRenderResourcesAndReturnError()
            .expect("render resources");
    }
    if is_observed {
        observe_and_let_go(unit);
    }
    // SAFETY: as above.
    unsafe { unit.deallocateRenderResources() };
}

/// Adds an observer of `allParameterValues` to the unit, and removes it again.
fn observe_and_let_go(unit: &NSObject) {
    // SAFETY: the superclass's initialiser.
    let observer: Retained<IgnoringObserver> =
        unsafe { msg_send![IgnoringObserver::alloc(), init] };
    let key = ns_string!("allParameterValues");
    // SAFETY: the observer has the method the system calls, ignores what it is told, and is removed
    // before it is freed.
    unsafe {
        unit.addObserver_forKeyPath_options_context(
            &observer,
            key,
            NSKeyValueObservingOptions::empty(),
            std::ptr::null_mut(),
        );
        unit.removeObserver_forKeyPath(&observer, key);
    }
}

/// Lists and sets parameters, renders, reads what the unit told, and drops it all.
fn use_and_drop(plugin: Plugin<Inactive>) {
    let parameters = plugin.parameters();
    if let Some(parameter) = parameters.first() {
        parameter.set_value(parameter.value());
    }
    let (plugin, processor) = activate_at(plugin, 48_000.0, 512);
    let mut recording = Recording::new(&plugin, processor);
    on_audio_thread(|| (0..2).for_each(|_| recording.render(512, &[])));
    let _ = (plugin.take_notices(), plugin.take_edits());
}

/// The delay's state is no state of the low-pass, which refuses it.
fn a_state_a_unit_does_not_take() {
    let delay = load_in(delay(), AudioUnitProcess::SystemDefault);
    let states = [
        delay.full_state().expect("a state"),
        delay.full_state_for_document().expect("a state"),
    ];
    let mut differences = Differences::default();
    for process in [AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate] {
        let mut target = load_in(lowpass(), process);
        find_parameter(&target, LOWPASS_CUTOFF).set_value(300.0);
        turn_for(Duration::from_millis(200));
        for (state, for_document) in states.iter().zip([false, true]) {
            let result = if for_document {
                target.set_full_state_for_document(state)
            } else {
                target.set_full_state(state)
            };
            println!("{process:?}, for a document {for_document}: {result:?}");
            // Only a unit in this process can be heard to refuse.
            let as_documented = match process {
                AudioUnitProcess::SystemDefault => result
                    .as_ref()
                    .is_err_and(|error| error.kind() == ErrorKind::Refused),
                _ => result.is_ok(),
            };
            differences.check_that(as_documented, || {
                format!("{process:?}, for a document {for_document}: {result:?}")
            });
        }
        turn_for(Duration::from_millis(500));
        let cutoff = find_parameter(&target, LOWPASS_CUTOFF).value();
        differences.check_that(cutoff == 300.0, || {
            format!("{process:?}: the refused state left the cutoff at {cutoff}")
        });
        // Printed only: which number a unit has no preset for is its own affair.
        let preset = Preset {
            number: 1000,
            name: "None".to_owned(),
        };
        let result = target.set_current_preset(&preset);
        println!("{process:?}, a preset the unit has not: {result:?}");
    }
    differences.assert_none();
}

/// What the host is told of the parameters after it sets a state, then a factory preset, and after
/// an event of a block changed one. Only what the docs promise, of a state in the unit in this
/// process, is judged.
fn the_edits_after_a_state() {
    let source = load_in(lowpass(), AudioUnitProcess::SystemDefault);
    find_parameter(&source, LOWPASS_CUTOFF).set_value(300.0);
    let state = source.full_state_for_document().expect("a state");
    let mut differences = Differences::default();
    for process in [AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate] {
        let mut target = load_in(lowpass(), process);
        let cutoff = find_parameter(&target, LOWPASS_CUTOFF).address();
        turn_for(Duration::from_millis(500));
        let _ = (target.take_notices(), target.take_edits());
        target
            .set_full_state_for_document(&state)
            .expect("its own state");
        turn_for(Duration::from_secs(1));
        let (notices, edits) = (target.take_notices(), target.take_edits());
        println!("{process:?} after a state: notices {notices:?}, edits {edits:?}");
        if process == AudioUnitProcess::SystemDefault {
            let is_told = edits
                .iter()
                .any(|edit| edit.address == cutoff && edit.value == 300.0);
            differences.check_that(is_told, || format!("no edit of the cutoff: {edits:?}"));
        }
        print_what_an_event_tells(target, process);
        print_what_a_preset_tells(process);
    }
    differences.assert_none();
}

/// Renders an event of the low-pass's cutoff, and prints what the host is told.
fn print_what_an_event_tells(plugin: Plugin<Inactive>, process: AudioUnitProcess) {
    let events = [Timed::new(
        Samples::new(10),
        Event::from(ParameterEvent {
            address: find_parameter(&plugin, LOWPASS_CUTOFF).address(),
            value: 200.0,
            ramp: Samples::ZERO,
        }),
    )];
    let (plugin, processor) = activate_at(plugin, 48_000.0, 512);
    let _ = (plugin.take_notices(), plugin.take_edits());
    let mut recording = Recording::new(&plugin, processor);
    on_audio_thread(|| {
        recording.render(512, &events);
        recording.render(512, &[]);
    });
    turn_for(Duration::from_secs(1));
    let (notices, edits) = (plugin.take_notices(), plugin.take_edits());
    println!("{process:?} after an event: notices {notices:?}, edits {edits:?}");
}

/// Sets a factory preset of Apple's matrix reverb, and prints what the host is told.
fn print_what_a_preset_tells(process: AudioUnitProcess) {
    let mut plugin = load_in(apple(component_type::EFFECT, *b"mrev"), process);
    let preset = plugin.factory_presets().pop().expect("a factory preset");
    turn_for(Duration::from_millis(500));
    let _ = (plugin.take_notices(), plugin.take_edits());
    plugin.set_current_preset(&preset).expect("its own preset");
    turn_for(Duration::from_secs(1));
    let (notices, edits) = (plugin.take_notices(), plugin.take_edits());
    println!(
        "{process:?} after a preset: notices {notices:?}, {} edits",
        edits.len()
    );
}

/// What a parameter reads after an event of a block. The separate unit's is printed only: its docs
/// promise nothing.
fn a_value_a_block_brings() {
    let mut differences = Differences::default();
    for process in [AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate] {
        let plugin = load_in(lowpass(), process);
        let parameter = find_parameter(&plugin, LOWPASS_CUTOFF);
        let events = [Timed::new(
            Samples::new(10),
            Event::from(ParameterEvent {
                address: parameter.address(),
                value: 200.0,
                ramp: Samples::ZERO,
            }),
        )];
        let (plugin, processor) = activate_at(plugin, 48_000.0, 512);
        let mut recording = Recording::new(&plugin, processor);
        on_audio_thread(|| {
            recording.render(512, &events);
            recording.render(512, &[]);
        });
        turn_for(Duration::from_secs(1));
        let value = parameter.value();
        let edits = plugin.take_edits();
        println!("{process:?}: the cutoff reads {value} after an event of 200; edits {edits:?}");
        if process == AudioUnitProcess::SystemDefault {
            differences.check_that(value == 200.0, || format!("the cutoff reads {value}"));
        }
    }
    differences.assert_none();
}

/// The time of each of `blocks` calls, sorted.
fn measure_block_times(process: AudioUnitProcess, frames: usize, blocks: u64) -> Vec<Duration> {
    let plugin = load_in(lowpass(), process);
    let (_plugin, mut processor) = activate_at(plugin, 48_000.0, frames);
    let input: Vec<f32> = (0..2 * frames as u64).map(|i| noise(0, i)).collect();
    let mut output = vec![0.0; 2 * frames];
    let mut times = Vec::with_capacity(blocks as usize);
    on_audio_thread(|| {
        // The first blocks are not timed.
        for block in 0..blocks + 16 {
            let inputs = [Planes::new(&input, ChannelCount::STEREO).unwrap()];
            let mut outputs = [AudioBufferMut::from(
                PlanesMut::new(&mut output, ChannelCount::STEREO).unwrap(),
            )];
            let process = Process::new(Samples::new(frames), Frame::new(block * frames as u64))
                .audio_inputs(&inputs)
                .audio_outputs(&mut outputs);
            let start = Instant::now();
            processor.process(process).unwrap();
            if block >= 16 {
                times.push(start.elapsed());
            }
            // Both threads sleep between blocks, as they do between a device's calls.
            thread::sleep(Duration::from_micros(500));
        }
    });
    times.sort_unstable();
    times
}

/// Prints the times and judges none of them: a shared machine's times say little.
fn the_time_of_a_block_in_each_process() {
    const BLOCKS: u64 = 2000;
    for frames in [64, 512] {
        for process in [AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate] {
            let times = measure_block_times(process, frames, BLOCKS);
            let micros = |time: Duration| time.as_secs_f64() * 1e6;
            println!(
                "lowpass, {frames} frames at 48 kHz, {process:?}: median {:.1} us, 99th percentile \
                 {:.1} us, worst {:.1} us of {BLOCKS} blocks",
                micros(times[times.len() / 2]),
                micros(times[times.len() * 99 / 100]),
                micros(times[times.len() - 1]),
            );
        }
    }
}

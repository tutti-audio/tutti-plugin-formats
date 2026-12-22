//! Every path of the audio-thread handle, run inside a `RealtimeScope` and counted: none allocates or frees.

use clap_sys::ext::params::CLAP_EXT_PARAMS;
use tutti_buffers::{ChannelCount, Planes, PlanesMut};
use tutti_clap::{
    AudioBuffer, AudioBufferMut, AudioInput, AudioThread, Direction, ErrorKind, Event, EventBody,
    EventCapacity, Expression, NoteAddress, NoteExpression, OutEvents, ParamMod, ParamValue,
    Process, SampleSize, Tempo, Transport,
};
use tutti_clap_test_plugin::{fault, mode};
use tutti_events::{Events, Timed};
use tutti_param::ParamId;
use tutti_rt_scope::RealtimeScope;
use tutti_units::{Amplitude, Samples};

use crate::alloc_count::count;
use crate::events::{at, event};
use crate::fixture::{EFFECT, FRAMES, INSTRUMENT, Lib, activate, activate_for, make};
use crate::process::start_here;

/// A path takes the audio thread and the event list the test built outside the count.
type Path = fn(&mut AudioThread<'_>, &mut OutEvents);

fn stereo() -> ChannelCount {
    ChannelCount::STEREO
}

fn frames() -> Samples {
    Samples::new(FRAMES)
}

fn effect_with_inputs(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    let input = [0.5f32; 2 * FRAMES];
    let inputs = [AudioInput::Buffer(AudioBuffer::from(
        Planes::new(&input, stereo()).unwrap(),
    ))];
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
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
}

fn effect_in_place(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    let mut data = [0.5f32; 2 * FRAMES];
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
}

fn instrument_f64(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    let mut data = [0f64; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(Process::<f64>::new(frames()).audio_outputs(&mut out))
        .unwrap();
}

fn instrument_with_transport(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    let transport = Transport::default()
        .with_playing(true)
        .with_tempo(Tempo::new(tutti_units::Bpm::new(120.0).unwrap()));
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
}

fn instrument_with_parameter_and_expression_events(
    audio: &mut AudioThread<'_>,
    events: &mut OutEvents,
) {
    let id = ParamId::new(7);
    let items: [Timed<Event<'_>>; 5] = [
        at(0, event(EventBody::ParamValue(ParamValue::new(id, 0.5)))),
        at(1, event(EventBody::ParamMod(ParamMod::new(id, 0.25)))),
        at(2, event(EventBody::ParamGestureBegin(id))),
        at(
            3,
            event(EventBody::NoteExpression(NoteExpression::new(
                NoteAddress::default(),
                Expression::Volume(Amplitude::new(1.0).unwrap()),
            ))),
        ),
        at(4, event(EventBody::ParamGestureEnd(id))),
    ];
    let mut data = [0f32; 2 * FRAMES];
    let mut buffers = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(frames())
                .in_events(Events::new(&items, frames()).unwrap())
                .out_events(events)
                .audio_outputs(&mut buffers),
        )
        .unwrap();
}

fn a_refused_block(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    let refused = audio
        .start_processing()
        .unwrap()
        .process(Process::<f32>::new(Samples::new(0)).audio_outputs(&mut out));
    assert!(refused.is_err(), "zero frames are refused");
    // The refusal is dropped inside the scope too: freeing its error is part of the path.
}

fn stop_reset_and_start(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    audio.stop_processing();
    audio.reset();
    audio.start_processing().unwrap();
}

fn tail_and_raw_extension(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    assert!(audio.tail().is_some());
    assert!(audio.raw_extension(CLAP_EXT_PARAMS).is_some());
}

fn set_active_while_processing(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    audio
        .audio_ports_activation()
        .unwrap()
        .set_active(Direction::Output, 0, true, SampleSize::F32)
        .unwrap();
}

fn params_flush(audio: &mut AudioThread<'_>, events: &mut OutEvents) {
    audio
        .params()
        .unwrap()
        .flush(Events::new(&[], Samples::new(4)).unwrap(), events)
        .unwrap();
}

#[cfg(feature = "unstable-drafts")]
fn drafts_flush_and_metering(audio: &mut AudioThread<'_>, events: &mut OutEvents) {
    audio
        .flush_events()
        .unwrap()
        .flush(Events::new(&[], Samples::new(4)).unwrap(), events)
        .unwrap();
    let _ = audio.gain_adjustment_metering().unwrap().get();
}

/// Runs `path` once outside the count (the thread's one-time setup), then inside a scope and counted.
fn assert_allocates_nothing(name: &str, audio: &mut AudioThread<'_>, path: Path) {
    let mut out = OutEvents::with_capacity(EventCapacity::new(8, 64));
    path(audio, &mut out);
    let ((), counts) = count(|| {
        let _scope = RealtimeScope::enter();
        path(audio, &mut out);
    });
    assert_eq!(
        (counts.allocs, counts.frees),
        (0, 0),
        "{name} allocated or freed: {counts:?}"
    );
}

/// The refusals the audio thread can get from the calls that are not `process`: the binding's (the plugin
/// cannot switch ports while active), the plugin's (it has one port) and a broken extension's (no `flush`).
/// Each error is made and dropped inside the scope.
fn set_active_of_a_port_the_plugin_refuses(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    let refused = audio.audio_ports_activation().unwrap().set_active(
        Direction::Output,
        1,
        true,
        SampleSize::F32,
    );
    assert_eq!(refused.unwrap_err().kind(), ErrorKind::Refused);
}

fn params_flush_without_the_function(audio: &mut AudioThread<'_>, events: &mut OutEvents) {
    let refused = audio
        .params()
        .unwrap()
        .flush(Events::new(&[], Samples::new(4)).unwrap(), events);
    assert_eq!(refused.unwrap_err().kind(), ErrorKind::Malformed);
}

#[test]
fn audio_thread_error_paths_allocate_nothing() {
    let lib = Lib::plain();
    let entry = lib.entry();
    // The plugin does not say it can switch ports while active: the binding refuses.
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    assert_allocates_nothing(
        "set_active the binding refuses",
        &mut audio,
        set_active_of_a_port_the_plugin_refuses,
    );
    drop(audio);

    lib.set_fault(fault::CAN_ACTIVATE_WHILE_PROCESSING);
    lib.set_mode(mode::NULL_FLUSH);
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let paths: [(&str, Path); 2] = [
        (
            "set_active the plugin refuses",
            set_active_of_a_port_the_plugin_refuses,
        ),
        (
            "params flush without flush",
            params_flush_without_the_function,
        ),
    ];
    for (name, path) in paths {
        assert_allocates_nothing(name, &mut audio, path);
    }
}

/// A block whose ports are all off: the binding's own zeros.
fn a_block_with_every_port_off(audio: &mut AudioThread<'_>, _events: &mut OutEvents) {
    audio
        .start_processing()
        .unwrap()
        .process(Process::<f32>::new(frames()))
        .unwrap();
}

#[test]
fn a_block_with_inactive_ports_allocates_nothing() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), EFFECT);
    for direction in [Direction::Input, Direction::Output] {
        plugin
            .audio_ports_activation()
            .unwrap()
            .set_active(direction, 0, false, SampleSize::F32)
            .unwrap();
    }
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    assert_allocates_nothing(
        "a block with inactive ports",
        &mut audio,
        a_block_with_every_port_off,
    );
}

#[test]
fn audio_thread_paths_allocate_nothing() {
    let lib = Lib::plain();
    lib.set_fault(fault::CAN_ACTIVATE_WHILE_PROCESSING);
    #[cfg(feature = "unstable-drafts")]
    lib.set_draft_exts(tutti_clap_test_plugin::ext::ALL);
    let entry = lib.entry();

    let (mut plugin, mut processor) = activate(make(&entry, EFFECT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let effect_paths: [(&str, Path); 2] = [
        ("an effect with a separate input", effect_with_inputs),
        ("an effect processed in place", effect_in_place),
    ];
    for (name, path) in effect_paths {
        assert_allocates_nothing(name, &mut audio, path);
    }
    drop(audio);

    // For 64-bit audio, which takes the f64 block and the f32 ones.
    let (mut plugin, mut processor) = activate_for::<f64>(make(&entry, INSTRUMENT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    #[cfg_attr(not(feature = "unstable-drafts"), expect(unused_mut))]
    let mut instrument_paths: Vec<(&str, Path)> = vec![
        ("an f64 block", instrument_f64),
        ("a block with a transport", instrument_with_transport),
        (
            "a block with parameter, modulation, gesture and note-expression events",
            instrument_with_parameter_and_expression_events,
        ),
        ("a refused block", a_refused_block),
        ("stop, reset and start", stop_reset_and_start),
        ("tail and raw_extension", tail_and_raw_extension),
        ("set_active while processing", set_active_while_processing),
        ("params flush", params_flush),
    ];
    #[cfg(feature = "unstable-drafts")]
    instrument_paths.push(("flush_events and gain metering", drafts_flush_and_metering));
    for (name, path) in instrument_paths {
        assert_allocates_nothing(name, &mut audio, path);
    }
}

//! Every path of the audio-thread handle, run inside a `RealtimeScope` and counted: none allocates or frees.

use clap_sys::ext::params::CLAP_EXT_PARAMS;
use tutti_buffers::{ChannelCount, Planes, PlanesMut};
use tutti_clap::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_clap::events::{
    Event, EventBody, Expression, NoteAddress, NoteExpression, ParamMod, ParamValue, Transport,
    TransportFlags,
};
use tutti_clap::ext::audio_ports::Direction;
use tutti_clap::ext::audio_ports_activation::SampleSize;
use tutti_clap::plugin::{AudioThread, Here};
use tutti_clap::process::{OutEvents, Process};
use tutti_clap_test_plugin::fault;
use tutti_events::{Events, Timed};
use tutti_rt_scope::RealtimeScope;
use tutti_units::{Amplitude, ParamId, Samples};

use crate::alloc_count::count;
use crate::events::{at, event};
use crate::fixture::{EFFECT, FRAMES, INSTRUMENT, Lib, activate, make};
use crate::process::start_here;

/// A path takes the audio thread and the event list the test built outside the count.
type Path = fn(&mut AudioThread<'_, Here<'_>>, &mut OutEvents);

fn stereo() -> ChannelCount {
    ChannelCount::STEREO
}

fn frames() -> Samples {
    Samples::new(FRAMES)
}

fn effect_with_inputs(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    let input = [0.5f32; 2 * FRAMES];
    let inputs = [AudioInput::Buffer(AudioBuffer::from(
        Planes::new(&input, stereo()).unwrap(),
    ))];
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .process(
            Process::<f32>::new(frames())
                .audio_inputs(&inputs)
                .audio_outputs(&mut out),
        )
        .unwrap();
}

fn effect_in_place(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    let mut data = [0.5f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .process(
            Process::<f32>::new(frames())
                .audio_inputs(&[AudioInput::InPlace])
                .audio_outputs(&mut out),
        )
        .unwrap();
}

fn instrument_f64(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    let mut data = [0f64; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .process(Process::<f64>::new(frames()).audio_outputs(&mut out))
        .unwrap();
}

fn instrument_with_transport(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    let transport = Transport::default()
        .with_flags(TransportFlags::HAS_TEMPO | TransportFlags::IS_PLAYING)
        .with_tempo(120.0);
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    audio
        .process(
            Process::<f32>::new(frames())
                .transport(&transport)
                .audio_outputs(&mut out),
        )
        .unwrap();
}

fn instrument_with_parameter_and_expression_events(
    audio: &mut AudioThread<'_, Here<'_>>,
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
        .process(
            Process::<f32>::new(frames())
                .in_events(Events::new(&items, frames()).unwrap())
                .out_events(events)
                .audio_outputs(&mut buffers),
        )
        .unwrap();
}

fn a_refused_block(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, stereo()).unwrap(),
    )];
    let refused = audio.process(Process::<f32>::new(Samples::new(0)).audio_outputs(&mut out));
    assert!(refused.is_err(), "zero frames are refused");
    // The refusal is dropped inside the scope too: freeing its error is part of the path.
}

fn stop_reset_and_start(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    audio.stop_processing().unwrap();
    audio.reset();
    audio.start_processing().unwrap();
}

fn tail_and_raw_extension(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    assert!(audio.tail().is_some());
    assert!(audio.raw_extension(CLAP_EXT_PARAMS).is_some());
}

fn set_active_while_processing(audio: &mut AudioThread<'_, Here<'_>>, _events: &mut OutEvents) {
    audio
        .audio_ports_activation()
        .unwrap()
        .set_active(Direction::Output, 0, true, SampleSize::F32)
        .unwrap();
}

fn params_flush(audio: &mut AudioThread<'_, Here<'_>>, events: &mut OutEvents) {
    audio
        .params()
        .unwrap()
        .flush(Events::new(&[], Samples::new(4)).unwrap(), events)
        .unwrap();
}

#[cfg(feature = "unstable-drafts")]
fn drafts_flush_and_metering(audio: &mut AudioThread<'_, Here<'_>>, events: &mut OutEvents) {
    audio
        .flush_events()
        .unwrap()
        .flush(Events::new(&[], Samples::new(4)).unwrap(), events)
        .unwrap();
    let _ = audio.gain_adjustment_metering().unwrap().get();
}

/// Runs `path` once outside the count (the thread's one-time setup), then inside a scope and counted.
fn assert_allocates_nothing(name: &str, audio: &mut AudioThread<'_, Here<'_>>, path: Path) {
    let mut out = OutEvents::with_capacity(8, 64);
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

    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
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

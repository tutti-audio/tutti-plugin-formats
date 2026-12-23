//! Bus discovery, arrangements, activation, routing, latency, tail and the presentation latency.

use tutti_buffers::{ChannelCount, Planes, PlanesMut};
use tutti_units::{Latency, Samples};
use tutti_vst3::{
    AudioBuffer, AudioBufferMut, AudioInput, BusFlags, BusType, Direction, ErrorKind, MediaType,
    Process, ProposalReply, RoutingInfo, SpeakerMask, Tail,
};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kResultFalse};
use tutti_vst3_test_plugin::{
    BAD_TRESULT, GAIN_CLASS, INSTRUMENT_CLASS, NO_OVERRIDE, call, ext, fault, kind,
};

use crate::fixture::{FRAMES, Lib, call_of, capacities, make, rig_with, setup};

fn latency(frames: usize) -> Latency {
    Latency::new(Samples::new(frames)).unwrap()
}

#[test]
fn the_gain_effects_buses_are_what_the_plugin_declares() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    let inputs = plugin.buses(MediaType::Audio, Direction::Input).unwrap();
    assert_eq!(inputs.len(), 2);
    let inputs: Vec<_> = inputs.map(Result::unwrap).collect();
    assert_eq!(
        inputs
            .iter()
            .map(|b| (b.name.as_str(), b.channels.count(), b.kind))
            .collect::<Vec<_>>(),
        [("Main In", 2, BusType::Main), ("Aux In", 1, BusType::Aux)]
    );
    assert_eq!(
        inputs.iter().map(|b| b.arrangement).collect::<Vec<_>>(),
        [Some(SpeakerMask::STEREO), Some(SpeakerMask::MONO)]
    );
    assert_eq!(inputs[0].flags, BusFlags::DEFAULT_ACTIVE);
    assert_eq!(inputs[1].flags, BusFlags::empty());
    assert!(
        inputs
            .iter()
            .all(|b| b.media == MediaType::Audio && b.direction == Direction::Input)
    );
    let outputs: Vec<_> = plugin
        .buses(MediaType::Audio, Direction::Output)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(outputs.len(), 1);
    assert_eq!(
        (outputs[0].name.as_str(), outputs[0].channels.count()),
        ("Main Out", 2)
    );
    assert_eq!(outputs[0].flags, BusFlags::DEFAULT_ACTIVE);
    for direction in [Direction::Input, Direction::Output] {
        assert_eq!(plugin.buses(MediaType::Event, direction).unwrap().len(), 0);
    }
    assert_eq!(
        plugin
            .bus_info(MediaType::Audio, Direction::Input, 1)
            .unwrap(),
        inputs[1]
    );
    for (media, direction, index) in [
        (MediaType::Audio, Direction::Input, 2),
        (MediaType::Audio, Direction::Output, 1),
        (MediaType::Event, Direction::Input, 0),
    ] {
        let error = plugin.bus_info(media, direction, index).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
        assert_eq!(call_of(&error), "read a bus");
    }
}

#[test]
fn the_instruments_event_buses_carry_sixteen_channels() {
    let lib = Lib::new();
    let plugin = make(&lib, INSTRUMENT_CLASS);
    let notes = plugin
        .bus_info(MediaType::Event, Direction::Input, 0)
        .unwrap();
    assert_eq!((notes.name.as_str(), notes.channels.count()), ("Notes", 16));
    assert_eq!(notes.arrangement, None, "an event bus has no arrangement");
    assert_eq!(notes.flags, BusFlags::DEFAULT_ACTIVE);
    let out = plugin
        .bus_info(MediaType::Event, Direction::Output, 0)
        .unwrap();
    assert_eq!((out.name.as_str(), out.channels.count()), ("Notes Out", 16));
    assert_eq!(out.flags, BusFlags::empty(), "not active by default");
    assert_eq!(
        plugin
            .buses(MediaType::Audio, Direction::Input)
            .unwrap()
            .len(),
        0
    );
    let audio = plugin
        .bus_info(MediaType::Audio, Direction::Output, 0)
        .unwrap();
    assert_eq!(audio.channels, ChannelCount::STEREO);
    assert_eq!(audio.arrangement, Some(SpeakerMask::STEREO));
}

#[test]
fn a_bus_with_more_channels_than_a_count_holds_is_malformed() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::HUGE_EVENT_CHANNELS);
    let plugin = make(&lib, INSTRUMENT_CLASS);
    let error = plugin
        .bus_info(MediaType::Event, Direction::Input, 0)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
}

#[test]
fn the_default_buses_are_the_ones_the_plugin_flags_and_activation_is_exact() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let _ = lib.records();
    plugin.activate_default_buses().unwrap();
    let activated: Vec<(i64, i64)> = lib
        .of_kind(kind::ACTIVATE_BUS)
        .iter()
        .map(|r| (r.a, r.b))
        .collect();
    // media | direction << 8 | index << 16, and the state.
    assert_eq!(
        activated,
        [(0, 1), (1 << 8, 1)],
        "main in, then main out; the aux bus stays inactive"
    );
    plugin
        .activate_bus(MediaType::Audio, Direction::Input, 1)
        .unwrap();
    plugin
        .deactivate_bus(MediaType::Audio, Direction::Input, 1)
        .unwrap();
    let last = lib.of_kind(kind::ACTIVATE_BUS);
    assert_eq!(
        last.iter().map(|r| (r.a, r.b)).collect::<Vec<_>>(),
        [(1 << 16, 1), (1 << 16, 0)]
    );
    let error = plugin
        .activate_bus(MediaType::Audio, Direction::Input, 5)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(call_of(&error), "activate a bus");
    assert_eq!(error.tresult(), Some(kInvalidArgument));
    lib.set_result(call::ACTIVATE_BUS, kResultFalse);
    assert_eq!(
        plugin.activate_default_buses().unwrap_err().kind(),
        ErrorKind::Refused,
        "the first refusal ends the walk"
    );
}

#[test]
fn an_arrangement_the_plugin_takes_is_accepted_and_one_it_does_not_is_adapted() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    assert_eq!(
        plugin.bus_arrangement(Direction::Input, 0).unwrap(),
        SpeakerMask::STEREO
    );
    assert_eq!(
        plugin.bus_arrangement(Direction::Input, 1).unwrap(),
        SpeakerMask::MONO
    );
    assert_eq!(
        plugin.bus_arrangement(Direction::Output, 0).unwrap(),
        SpeakerMask::STEREO
    );
    let accepted = plugin
        .set_bus_arrangements(
            &[SpeakerMask::STEREO, SpeakerMask::STEREO],
            &[SpeakerMask::MONO],
        )
        .unwrap();
    assert_eq!(accepted, ProposalReply::Accepted);
    assert_eq!(
        plugin.bus_arrangement(Direction::Input, 1).unwrap(),
        SpeakerMask::STEREO
    );
    assert_eq!(
        plugin.bus_arrangement(Direction::Output, 0).unwrap(),
        SpeakerMask::MONO
    );
    // A count that is not the plugin's count of buses is refused before the plugin is called.
    let wrong = plugin
        .set_bus_arrangements(&[SpeakerMask::STEREO], &[SpeakerMask::STEREO])
        .unwrap_err();
    assert_eq!(wrong.kind(), ErrorKind::InvalidInput);
    assert_eq!(call_of(&wrong), "set the bus arrangements");
    assert_eq!(
        plugin.bus_arrangement(Direction::Output, 0).unwrap(),
        SpeakerMask::MONO
    );
    let odd = SpeakerMask::from_bits(0b111);
    assert_eq!(
        plugin
            .set_bus_arrangements(&[odd, SpeakerMask::MONO], &[SpeakerMask::STEREO])
            .unwrap(),
        ProposalReply::Adapted
    );
    let records = lib.of_kind(kind::SET_BUS_ARRANGEMENTS);
    // The buses counted: inputs | outputs << 16.
    assert_eq!(
        records.iter().map(|r| r.a).collect::<Vec<_>>(),
        [2 | 1 << 16, 2 | 1 << 16]
    );
}

#[test]
fn a_proposal_the_plugin_refuses_or_answers_badly_is_an_error() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let stereo = [SpeakerMask::STEREO, SpeakerMask::MONO];
    let out = [SpeakerMask::STEREO];
    for (result, kind) in [
        (kInvalidArgument, ErrorKind::Refused),
        (BAD_TRESULT, ErrorKind::Malformed),
    ] {
        lib.set_result(call::SET_BUS_ARRANGEMENTS, result);
        let error = plugin.set_bus_arrangements(&stereo, &out).unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(call_of(&error), "set the bus arrangements");
        assert_eq!(error.tresult(), Some(result));
    }
    lib.set_result(call::SET_BUS_ARRANGEMENTS, NO_OVERRIDE);
    assert_eq!(
        plugin.set_bus_arrangements(&stereo, &out).unwrap(),
        ProposalReply::Accepted
    );
}

#[test]
fn a_proposal_changes_the_named_buses_and_keeps_the_others() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let masks = |plugin: &tutti_vst3::Plugin<tutti_vst3::SetUp>| {
        [
            (Direction::Input, 0),
            (Direction::Input, 1),
            (Direction::Output, 0),
        ]
        .map(|(direction, index)| plugin.bus_arrangement(direction, index).unwrap())
    };
    let reply = plugin
        .propose_arrangements(&[(Direction::Output, 0, SpeakerMask::MONO)])
        .unwrap();
    assert_eq!(reply, ProposalReply::Accepted);
    assert_eq!(
        masks(&plugin),
        [SpeakerMask::STEREO, SpeakerMask::MONO, SpeakerMask::MONO]
    );
    let sent = lib.of_kind(kind::SET_BUS_ARRANGEMENTS);
    // Two inputs and one output, each with an arrangement: the first of each is recorded.
    assert_eq!(
        sent.iter().map(|r| (r.a, r.b, r.y)).collect::<Vec<_>>(),
        [(2 | 1 << 16, 0b11, f64::from(1u32 << 19))]
    );
    let refused = [
        (
            vec![(Direction::Input, 2, SpeakerMask::MONO)],
            ErrorKind::NotFound,
        ),
        (
            vec![(Direction::Output, 1, SpeakerMask::MONO)],
            ErrorKind::NotFound,
        ),
        (
            vec![(Direction::Input, 0, SpeakerMask::MONO); 2],
            ErrorKind::InvalidInput,
        ),
    ];
    let _ = lib.records();
    for (changes, kind) in refused {
        let error = plugin.propose_arrangements(&changes).unwrap_err();
        assert_eq!(error.kind(), kind, "{changes:?}");
    }
    assert!(lib.of_kind(kind::SET_BUS_ARRANGEMENTS).is_empty());
}

#[test]
fn a_proposal_fills_in_no_arrangement_of_its_own() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::EMPTY_ARRANGEMENTS);
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let reply = plugin
        .set_bus_arrangements(
            &[SpeakerMask::STEREO, SpeakerMask::EMPTY],
            &[SpeakerMask::STEREO],
        )
        .unwrap();
    assert_eq!(reply, ProposalReply::Accepted);
    let arrangement = |plugin: &tutti_vst3::Plugin<tutti_vst3::SetUp>, direction, index| {
        plugin.bus_arrangement(direction, index).unwrap()
    };
    // The unnamed bus of no channels keeps its empty arrangement.
    let reply = plugin.propose_arrangements(&[]).unwrap();
    assert_eq!(reply, ProposalReply::Accepted);
    assert_eq!(
        arrangement(&plugin, Direction::Input, 1),
        SpeakerMask::EMPTY
    );
    // An empty arrangement asked for reaches the plugin.
    let reply = plugin
        .propose_arrangements(&[(Direction::Output, 0, SpeakerMask::EMPTY)])
        .unwrap();
    assert_eq!(reply, ProposalReply::Accepted);
    assert_eq!(
        arrangement(&plugin, Direction::Output, 0),
        SpeakerMask::EMPTY
    );
}

#[test]
fn a_bus_whose_arrangement_is_refused_is_still_read_and_activated() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::REFUSE_ARRANGEMENTS);
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let bus = plugin
        .bus_info(MediaType::Audio, Direction::Input, 0)
        .unwrap();
    assert_eq!(bus.channels, ChannelCount::STEREO);
    assert_eq!(bus.arrangement, None);
    // A proposal needs an arrangement for every bus, and there is none to send for the unnamed ones.
    let _ = lib.records();
    let error = plugin
        .propose_arrangements(&[(Direction::Output, 0, SpeakerMask::MONO)])
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert!(lib.of_kind(kind::SET_BUS_ARRANGEMENTS).is_empty());

    plugin.activate_default_buses().unwrap();
    let (events, changes) = capacities();
    let (plugin, _processor) = plugin.activate(events, changes).unwrap();
    let layout = plugin.bus_layout();
    let input = layout.audio(Direction::Input)[0];
    assert_eq!(input.channels(), ChannelCount::STEREO);
    assert_eq!(input.arrangement(), None);
    let error = plugin.bus_arrangement(Direction::Input, 0).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
}

#[test]
fn a_bus_whose_two_channel_counts_disagree_has_the_count_of_its_bus_info() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    // `getBusInfo` of the output says one channel more than its stereo arrangement.
    lib.set_fault(fault::BUS_CHANNEL_DISAGREES);
    let three = ChannelCount::from_count(3);
    let bus = plugin
        .bus_info(MediaType::Audio, Direction::Output, 0)
        .unwrap();
    assert_eq!(bus.channels, three);
    assert_eq!(bus.arrangement, Some(SpeakerMask::STEREO));
    plugin.activate_default_buses().unwrap();
    let (events, changes) = capacities();
    let (mut plugin, mut processor) = plugin.activate(events, changes).unwrap();
    let output = plugin.bus_layout().audio(Direction::Output)[0];
    assert_eq!(output.channels(), three);
    assert_eq!(output.arrangement(), Some(SpeakerMask::STEREO));

    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    audio.start_processing().unwrap();
    let input = [0.0f32; 2 * FRAMES];
    let inputs = [AudioInput::Buffer(AudioBuffer::from(
        Planes::new(&input, ChannelCount::STEREO).unwrap(),
    ))];
    // A block carries the three channels of `BusInfo`, and the arrangement's two are refused.
    for (channels, taken) in [(three, true), (ChannelCount::STEREO, false)] {
        let mut data = [0.0f32; 3 * FRAMES];
        let view = &mut data[..channels.count() * FRAMES];
        let mut outputs = [AudioBufferMut::from(
            PlanesMut::new(view, channels).unwrap(),
        )];
        let block = Process::<f32>::new(Samples::new(FRAMES))
            .audio_inputs(&inputs)
            .audio_outputs(&mut outputs);
        assert_eq!(
            audio.start_processing().unwrap().process(block).is_ok(),
            taken,
            "{channels:?}"
        );
    }
}

#[test]
fn the_active_plugin_reports_the_layout_it_read_at_activation() {
    let rig = crate::fixture::rig::<f32>(GAIN_CLASS);
    let layout = rig.plugin.bus_layout();
    let masks = |direction| -> Vec<_> {
        layout
            .audio(direction)
            .iter()
            .map(|b| b.arrangement().unwrap())
            .collect()
    };
    assert_eq!(
        masks(Direction::Input),
        [SpeakerMask::STEREO, SpeakerMask::MONO]
    );
    assert_eq!(masks(Direction::Output), [SpeakerMask::STEREO]);
    // The aux input is not default-active: only the main buses carry a buffer in a block.
    let active = |direction| -> Vec<_> {
        layout
            .audio(direction)
            .iter()
            .map(|b| b.is_active())
            .collect()
    };
    assert_eq!(active(Direction::Input), [true, false]);
    assert_eq!(active(Direction::Output), [true]);
    assert_eq!(
        layout.active_audio(Direction::Input).collect::<Vec<_>>(),
        [tutti_buffers::ChannelCount::STEREO]
    );
    assert!(layout.events(Direction::Input).is_empty());
    assert!(layout.events(Direction::Output).is_empty());
    assert_eq!(
        rig.plugin.bus_arrangement(Direction::Input, 1).unwrap(),
        SpeakerMask::MONO
    );
    let error = rig.plugin.bus_arrangement(Direction::Input, 2).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    let instrument = crate::fixture::rig::<f32>(INSTRUMENT_CLASS);
    let layout = instrument.plugin.bus_layout();
    assert_eq!(layout.events(Direction::Input), [16]);
    assert_eq!(layout.events(Direction::Output), [16]);
    assert!(layout.audio(Direction::Input).is_empty());
}

#[test]
fn routing_info_is_the_plugins_answer_or_its_refusal() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let ask = RoutingInfo::new(MediaType::Audio, 0).with_channel(1);
    // The plugin implements `getRoutingInfo` as "not implemented".
    assert_eq!(
        plugin.routing_info(&ask).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    lib.set_result(call::GET_ROUTING_INFO, kResultFalse);
    assert_eq!(
        plugin.routing_info(&ask).unwrap_err().kind(),
        ErrorKind::Refused
    );
    lib.set_result(call::GET_ROUTING_INFO, BAD_TRESULT);
    let error = plugin.routing_info(&ask).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    lib.set_result(call::GET_ROUTING_INFO, NO_OVERRIDE);
    assert!(
        lib.of_kind(kind::GET_ROUTING_INFO).len() >= 3,
        "each ask reached the plugin"
    );
}

#[test]
fn latency_and_tail_are_read_when_asked() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    assert_eq!(plugin.latency().unwrap(), Latency::ZERO);
    assert_eq!(plugin.tail(), Tail::None);
    lib.set_latency(480);
    lib.set_tail(96_000);
    assert_eq!(plugin.latency().unwrap(), latency(480));
    assert_eq!(plugin.tail(), Tail::Finite(Samples::new(96_000)));
    lib.set_latency(u32::MAX);
    lib.set_tail(u32::MAX);
    assert_eq!(plugin.latency().unwrap(), Latency::MAX);
    assert_eq!(plugin.tail(), Tail::Unbounded);
    lib.set_latency(7);
    lib.set_tail(1);
    let (mut activated, mut processor) = {
        let mut plugin = plugin;
        plugin.activate_default_buses().unwrap();
        let (input, output) = capacities();
        plugin.activate(input, output).unwrap()
    };
    assert_eq!(
        activated.latency().unwrap(),
        latency(7),
        "the active plugin reads it too"
    );
    assert_eq!(activated.tail(), Tail::Finite(Samples::new(1)));
    let audio = activated.enter_on_main_thread(&mut processor).unwrap().0;
    assert_eq!(audio.tail(), Tail::Finite(Samples::new(1)));
    lib.set_tail(0);
    assert_eq!(audio.tail(), Tail::None, "the audio thread reads it afresh");
    drop(audio);
    assert_eq!(activated.tail(), Tail::None);
}

#[test]
fn the_presentation_latency_reaches_the_plugin_only_when_it_has_the_interface() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::PRESENTATION_LATENCY);
    let mut rig = rig_with::<f32>(lib, GAIN_CLASS, setup(), capacities().1.changes);
    let _ = rig.lib.records();
    rig.plugin
        .set_presentation_latency(Direction::Output, 0, latency(256))
        .unwrap();
    rig.plugin
        .set_presentation_latency(Direction::Input, 1, Latency::ZERO)
        .unwrap();
    let sent: Vec<_> = rig
        .lib
        .of_kind(kind::SET_PRESENTATION_LATENCY)
        .iter()
        .map(|r| (r.a, r.b))
        .collect();
    // direction | bus << 8, then the latency.
    assert_eq!(sent, [(1, 256), (1 << 8, 0)]);
    rig.lib
        .set_result(call::SET_PRESENTATION_LATENCY, kResultFalse);
    let error = rig
        .plugin
        .set_presentation_latency(Direction::Output, 0, latency(1))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(call_of(&error), "set the presentation latency");
    rig.lib.set_result(
        call::SET_PRESENTATION_LATENCY,
        tutti_vst3_sys::Steinberg::kNotImplemented,
    );
    assert_eq!(
        rig.plugin
            .set_presentation_latency(Direction::Output, 0, latency(1))
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
    rig.lib
        .set_result(call::SET_PRESENTATION_LATENCY, NO_OVERRIDE);

    let mut without = crate::fixture::rig::<f32>(GAIN_CLASS);
    let error = without
        .plugin
        .set_presentation_latency(Direction::Output, 0, latency(1))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    assert_eq!(error.tresult(), None, "the plugin was not asked");
    assert!(
        without
            .lib
            .of_kind(kind::SET_PRESENTATION_LATENCY)
            .is_empty()
    );
}

#[test]
fn a_bus_index_that_no_int32_holds_is_refused_before_the_plugin_is_called() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let _ = lib.records();
    let error = plugin
        .activate_bus(MediaType::Audio, Direction::Input, usize::MAX)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(call_of(&error), "activate a bus");
    let error = plugin
        .bus_arrangement(Direction::Input, i32::MAX as usize + 1)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(
        lib.of_kind(kind::ACTIVATE_BUS).is_empty()
            && lib.of_kind(kind::GET_BUS_ARRANGEMENT).is_empty(),
        "the plugin was not asked"
    );
}

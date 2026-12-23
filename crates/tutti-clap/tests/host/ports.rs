//! The port, surround and ambisonic extensions: what the plugin answers, what the binding refuses, and where
//! each call is allowed.

use clap_sys::ext::surround::CLAP_EXT_SURROUND;
use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelCount, ChannelMap, MAX_CHANNELS, SoundSystem,
};
use tutti_clap::{
    AmbisonicConfig, AmbisonicNormalization, AmbisonicOrdering, AudioPortFlags, AudioPortInfo,
    ChannelMask, ConfigurationRequest, Direction, ErrorKind, Id, NoteDialect, NoteDialects,
    NotePortInfo, Plugin, PortDetails, PortType, SampleSize, speaker_arrangement,
};
use tutti_clap_test_plugin::{ext, fault, kind};

use crate::fixture::{EFFECT, INSTRUMENT, Lib, activate, make};

fn id(raw: u32) -> Id {
    Id::new(raw).unwrap()
}

#[test]
fn a_second_main_port_in_one_direction_is_malformed_and_the_walk_goes_on() {
    use tutti_clap_test_plugin::ports_fault;

    let lib = Lib::plain();
    let entry = lib.entry();
    let mut synth = make(&entry, INSTRUMENT);
    lib.set_ports_fault(ports_fault::TWO_MAINS);
    let ports = synth.audio_ports().unwrap();
    let mut outputs = ports.ports(Direction::Output);
    assert_eq!(outputs.len(), 2);
    assert!(
        outputs
            .next()
            .unwrap()
            .unwrap()
            .flags
            .contains(AudioPortFlags::IS_MAIN)
    );
    let second = outputs.next().unwrap().unwrap_err();
    assert_eq!(second.kind(), ErrorKind::Malformed);
    assert!(outputs.next().is_none(), "the walk ended with the ports");
    // `port` reads one port and cannot see the others.
    assert!(ports.port(1, Direction::Output).is_ok());
    lib.set_ports_fault(0);
}

#[test]
fn a_null_get_is_malformed_never_not_found_and_an_absent_index_is_not_found() {
    use tutti_clap_test_plugin::ports_fault;

    let lib = Lib::plain();
    let entry = lib.entry();
    let mut synth = make(&entry, INSTRUMENT);
    lib.set_ports_fault(ports_fault::NO_GET);
    let ports = synth.audio_ports().unwrap();
    let error = ports.port(0, Direction::Output).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(error.reason(), "read an audio port: the plugin has no get");
    lib.set_ports_fault(0);
    let ports = synth.audio_ports().unwrap();
    assert_eq!(
        ports.port(9, Direction::Output).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn audio_ports_are_described_as_the_plugin_declared_them() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let mut synth = make(&entry, INSTRUMENT);
    let ports = synth.audio_ports().expect("the plugin has audio ports");
    assert_eq!(ports.ports(Direction::Output).len(), 1);
    assert_eq!(ports.ports(Direction::Input).len(), 0);
    let fields = |info: &AudioPortInfo| {
        (
            info.id,
            info.name.clone(),
            info.flags,
            info.channel_count.count(),
            info.port_type.clone(),
            info.in_place_pair,
        )
    };
    let expected = (
        id(20),
        "p".to_owned(),
        AudioPortFlags::IS_MAIN | AudioPortFlags::SUPPORTS_64BITS,
        2,
        Some(PortType::Stereo),
        None,
    );
    assert_eq!(fields(&ports.port(0, Direction::Output).unwrap()), expected);
    assert_eq!(
        fields(&ports.ports(Direction::Output).next().unwrap().unwrap()),
        expected
    );
    assert_eq!(ports.ports(Direction::Output).clone().count(), 1);
    assert_eq!(
        ports.port(1, Direction::Output).unwrap_err().kind(),
        ErrorKind::NotFound,
        "no such index"
    );
    assert_eq!(
        ports.port(0, Direction::Input).unwrap_err().kind(),
        ErrorKind::NotFound,
        "an instrument has no input"
    );

    let mut effect = make(&entry, EFFECT);
    let input = effect
        .audio_ports()
        .unwrap()
        .port(0, Direction::Input)
        .unwrap();
    assert_eq!((input.id, input.in_place_pair), (id(10), Some(id(20))));
}

#[test]
fn a_port_name_that_is_not_utf8_is_refused_never_repaired() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.set_fault(fault::BAD_PORT_NAME);
    let ports = plugin.audio_ports().unwrap();
    assert_eq!(
        ports.port(0, Direction::Output).unwrap_err().kind(),
        ErrorKind::Malformed
    );
    assert_eq!(
        ports
            .ports(Direction::Output)
            .next()
            .unwrap()
            .unwrap_err()
            .kind(),
        ErrorKind::Malformed
    );
}

#[test]
fn an_extension_the_plugin_gives_only_under_its_compat_id_is_found() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let compat_only = ext::AUDIO_PORTS_CONFIG_INFO
        | ext::AUDIO_PORTS_ACTIVATION
        | ext::CONFIGURABLE_AUDIO_PORTS
        | ext::SURROUND
        | ext::AMBISONIC
        | ext::TRACK_INFO;
    lib.set_exts(ext::ALL, compat_only);
    assert!(
        plugin.raw_extension(CLAP_EXT_SURROUND).is_none(),
        "the plugin does not answer the stable id"
    );
    assert!(plugin.surround().is_some());
    assert!(plugin.ambisonic().is_some());
    assert!(plugin.track_info().is_some());
    assert!(plugin.audio_ports_config_info().is_some());
    assert!(plugin.audio_ports_activation().is_some());
    assert!(plugin.configurable_audio_ports().is_some());
}

#[test]
fn an_extension_the_plugin_does_not_have_is_none() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.set_exts(0, 0);
    assert!(plugin.audio_ports().is_none());
    assert!(plugin.audio_ports_config().is_none());
    assert!(plugin.note_ports().is_none());
    assert!(plugin.surround().is_none());
    assert!(plugin.ambisonic().is_none());
    assert!(plugin.params().is_none());
    assert!(plugin.track_info().is_none());
}

#[test]
fn port_configurations_are_listed_selected_and_read_back() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let configs = plugin.audio_ports_config().unwrap();
    assert_eq!(configs.configs().len(), 2);
    let mut walk = configs.configs();
    let stereo = walk.next().unwrap().unwrap();
    assert_eq!(
        (
            stereo.id,
            stereo.name.as_str(),
            stereo.input_port_count,
            stereo.output_port_count
        ),
        (id(100), "Stereo", 1, 1)
    );
    for main in [&stereo.main_input, &stereo.main_output] {
        let main = main.as_ref().expect("a main port");
        assert_eq!(
            (main.channel_count.count(), &main.port_type),
            (2, &Some(PortType::Stereo))
        );
    }
    let mono = walk.next().unwrap().unwrap();
    assert_eq!(mono.name, "Mono out");
    assert_eq!(mono.main_input, None, "has_main_input is false");
    let mono_out = mono.main_output.as_ref().expect("a main output");
    assert_eq!(
        (mono_out.channel_count.count(), &mono_out.port_type),
        (1, &Some(PortType::Mono))
    );
    assert!(walk.next().is_none());

    let _ = lib.records();
    configs.select(id(200)).unwrap();
    let selected = lib.of_kind(kind::SELECT_CONFIG);
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].i[0], 200);
    let error = configs.select(id(7)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);

    let info = plugin.audio_ports_config_info().unwrap();
    assert_eq!(info.current_config(), Some(id(200)));
    let port = info.port(id(200), 0, Direction::Output).unwrap();
    assert_eq!((port.id, port.channel_count), (id(2), ChannelCount::MONO));
    assert_eq!(port.port_type, Some(PortType::Mono));
    assert_eq!(
        info.port(id(200), 0, Direction::Input).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn audio_ports_activation_passes_the_arguments_and_the_plugin_may_refuse() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let _ = lib.records();
    let ports = plugin.audio_ports_activation().unwrap();
    assert!(!ports.can_activate_while_processing());
    ports
        .set_active(Direction::Output, 0, false, SampleSize::F32)
        .unwrap();
    let calls = lib.of_kind(kind::SET_ACTIVE);
    assert_eq!(calls.len(), 1);
    assert_eq!(&calls[0].i[..4], &[0, 0, 0, 32]);
    let refused = ports
        .set_active(Direction::Input, 1, false, SampleSize::Unspecified)
        .unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Refused);
    assert_eq!(lib.of_kind(kind::SET_ACTIVE)[0].i[3], 0, "unspecified is 0");
    // The plugin refuses this one too, and the port is on already.
    ports
        .set_active(Direction::Input, 1, true, SampleSize::F32)
        .unwrap();
    assert_eq!(lib.of_kind(kind::SET_ACTIVE).len(), 1);
}

#[test]
fn audio_thread_set_active_needs_a_plugin_that_can_do_it_while_processing() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make(&lib.entry(), INSTRUMENT));
    let _ = lib.records();
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        let ports = audio.audio_ports_activation().unwrap();
        let error = ports
            .set_active(Direction::Output, 0, false, SampleSize::F64)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Refused);
    }
    assert!(
        lib.of_kind(kind::SET_ACTIVE).is_empty(),
        "the plugin said it cannot, so it is not called"
    );
    drop((plugin, processor));

    lib.set_fault(fault::CAN_ACTIVATE_WHILE_PROCESSING);
    let (mut plugin, mut processor) = activate(make(&lib.entry(), INSTRUMENT));
    let _ = lib.records();
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    audio
        .audio_ports_activation()
        .unwrap()
        .set_active(Direction::Output, 0, false, SampleSize::F64)
        .unwrap();
    let calls = lib.of_kind(kind::SET_ACTIVE);
    assert_eq!(&calls[0].i[..4], &[0, 0, 0, 64]);
}

/// The first eight bytes as the plugin's records pack them.
fn pack(bytes: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    for (w, b) in word.iter_mut().zip(bytes) {
        *w = *b;
    }
    i64::from_le_bytes(word)
}

#[test]
fn a_configuration_reaches_the_plugin_request_by_request() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ports = plugin.configurable_audio_ports().unwrap();
    let requests = [
        ConfigurationRequest::new(Direction::Output, 0, ChannelCount::STEREO)
            .with_port_type(PortType::Stereo),
        ConfigurationRequest::new(Direction::Input, 1, ChannelCount::STEREO)
            .with_port_type(PortType::Surround)
            .with_details(PortDetails::Surround(&[0, 1])),
        ConfigurationRequest::new(Direction::Output, 2, ChannelCount::QUAD)
            .with_port_type(PortType::Ambisonic)
            .with_details(PortDetails::Ambisonic(AmbisonicConfig::new(
                AmbisonicOrdering::Acn,
                AmbisonicNormalization::Sn3d,
            ))),
    ];
    let _ = lib.records();
    assert!(ports.can_apply_configuration(&requests).unwrap());
    ports.apply_configuration(&requests).unwrap();
    let seen = lib.of_kind(kind::CONFIG_REQUEST);
    assert_eq!(
        seen.len(),
        6,
        "each request, once for can_apply and once for apply"
    );
    for (apply, chunk) in seen.chunks(3).enumerate() {
        assert_eq!(chunk[0].i[5], apply as i64);
        assert_eq!(&chunk[0].i[..4], &[0, 0, 2, pack(b"stereo")]);
        assert_eq!(
            &chunk[1].i[..5],
            &[1, 1, 2, pack(b"surround"), pack(&[0, 1])],
            "the map is the caller's bytes"
        );
        assert_eq!(
            &chunk[2].i[..5],
            &[0, 2, 4, pack(b"ambisonic"), 1 << 32 | 1],
            "ACN is 1 and SN3D is 1"
        );
    }
}

#[test]
fn a_request_the_plugin_cannot_take_is_refused_by_it() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ports = plugin.configurable_audio_ports().unwrap();
    let wide = [
        ConfigurationRequest::new(Direction::Output, 0, ChannelCount::from(3u16))
            .with_port_type(PortType::from("vendor.wide")),
    ];
    assert!(!ports.can_apply_configuration(&wide).unwrap());
    assert_eq!(
        ports.apply_configuration(&wide).unwrap_err().kind(),
        ErrorKind::Refused
    );
    assert_eq!(
        lib.of_kind(kind::CONFIG_REQUEST)[0].i[3],
        pack(b"vendor.wide"),
        "another extension's port type goes as its own string"
    );
}

#[test]
fn details_that_do_not_match_the_port_type_never_reach_the_plugin() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ports = plugin.configurable_audio_ports().unwrap();
    let _ = lib.records();
    let request = |port_type, channel_count, details| {
        [{
            let mut request = ConfigurationRequest::new(
                Direction::Output,
                0,
                ChannelCount::from_count(channel_count),
            )
            .with_details(details);
            request.port_type = port_type;
            request
        }]
    };
    let bad = [
        // A surround port without its map: the plugin would read a null `port_details`.
        request(Some(PortType::Surround), 2, PortDetails::None),
        // A map that is not one id per channel.
        request(Some(PortType::Surround), 2, PortDetails::Surround(&[0])),
        // An ambisonic port with a surround map.
        request(Some(PortType::Ambisonic), 4, PortDetails::Surround(&[0; 4])),
        // Details on a stereo port.
        request(Some(PortType::Stereo), 2, PortDetails::Surround(&[0, 1])),
        // A port type that holds a NUL.
        request(Some(PortType::from("a\0b")), 2, PortDetails::None),
    ];
    for requests in &bad {
        assert_eq!(
            ports.can_apply_configuration(requests).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            ports.apply_configuration(requests).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert!(lib.of_kind(kind::CONFIG_REQUEST).is_empty());
}

#[test]
fn note_ports_are_described_as_the_plugin_declared_them() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ports = plugin.note_ports().unwrap();
    assert_eq!(ports.ports(Direction::Input).len(), 1);
    // MIDI's 16 channels (events.h: "0..15").
    assert_eq!(NotePortInfo::CHANNELS.count(), 16);
    let fields = |info: &NotePortInfo| {
        (
            info.id,
            info.supported_dialects,
            info.preferred_dialect,
            info.name.clone(),
        )
    };
    let expected = (
        id(5),
        NoteDialects::CLAP | NoteDialects::MIDI,
        NoteDialect::Clap,
        "notes in".to_owned(),
    );
    assert_eq!(fields(&ports.port(0, Direction::Input).unwrap()), expected);
    assert_eq!(
        fields(&ports.ports(Direction::Input).next().unwrap().unwrap()),
        expected
    );
    assert_eq!(ports.port(0, Direction::Output).unwrap().id, id(6));
    assert_eq!(
        ports.port(1, Direction::Input).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn a_preferred_dialect_that_is_two_dialects_is_refused() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.set_fault(fault::BAD_PREFERRED_DIALECT);
    let ports = plugin.note_ports().unwrap();
    assert_eq!(
        ports.port(0, Direction::Input).unwrap_err().kind(),
        ErrorKind::Malformed
    );
    assert_eq!(
        ports
            .ports(Direction::Input)
            .next()
            .unwrap()
            .unwrap_err()
            .kind(),
        ErrorKind::Malformed
    );
}

#[test]
fn a_surround_channel_map_is_stored_in_the_callers_buffer() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let surround = plugin.surround().unwrap();
    assert!(
        surround
            .is_channel_mask_supported(ChannelMask::FL | ChannelMask::FR)
            .unwrap()
    );
    assert!(!surround.is_channel_mask_supported(ChannelMask::FL).unwrap());
    let _ = lib.records();
    let mut map = [0xAAu8; 8];
    let stored = surround
        .channel_map(Direction::Output, 0, &mut map)
        .unwrap();
    assert_eq!(stored, 2);
    assert_eq!(
        &map[..3],
        &[0, 1, 0xAA],
        "FL, FR, and nothing past what it stored"
    );
    assert_eq!(
        lib.of_kind(kind::SURROUND_MAP)[0].i[2],
        8,
        "the capacity is the buffer's"
    );
    assert_eq!(
        speaker_arrangement(&map[..stored]),
        Some(tutti_buffers::SpeakerArrangement::STEREO)
    );
}

#[test]
fn a_channel_map_buffer_shorter_than_the_port_is_refused_before_the_call() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let surround = plugin.surround().unwrap();
    let _ = lib.records();
    let mut short = [0u8; 1];
    let error = surround
        .channel_map(Direction::Output, 0, &mut short)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(
        lib.of_kind(kind::SURROUND_MAP).is_empty(),
        "surround.h: the capacity must be at least the channel count, so the plugin is not asked"
    );
    // Exactly the channel count is enough.
    let mut exact = [0u8; 2];
    assert_eq!(
        surround
            .channel_map(Direction::Output, 0, &mut exact)
            .unwrap(),
        2
    );
}

#[test]
fn a_channel_map_for_a_port_the_plugin_lacks_or_a_count_it_overstates_is_refused() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let surround = plugin.surround().unwrap();
    let _ = lib.records();
    let mut map = [0u8; 4];
    let error = surround
        .channel_map(Direction::Input, 0, &mut map)
        .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Refused,
        "an instrument has no input port"
    );
    assert!(lib.of_kind(kind::SURROUND_MAP).is_empty());
    lib.set_fault(fault::SURROUND_OVERCOUNT);
    let error = surround
        .channel_map(Direction::Output, 0, &mut map)
        .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Malformed,
        "5 stored in a buffer of 4"
    );
}

#[test]
fn surround_channel_ids_and_arrangements_follow_the_header() {
    use tutti_clap::SurroundChannel;
    for (raw, channel) in [
        (0u8, SurroundChannel::FL),
        (3, SurroundChannel::LFE),
        (19, SurroundChannel::TSR),
    ] {
        assert_eq!(SurroundChannel::try_from(raw), Ok(channel));
        assert_eq!(u8::from(channel), raw);
        assert_eq!(channel.mask().bits(), 1 << raw);
    }
    assert_eq!(
        SurroundChannel::try_from(20).map_err(|e| e.value()),
        Err(20)
    );
    assert!(
        speaker_arrangement(&[0, 1, 2, 3, 4, 5]).is_some(),
        "5.1 in CLAP's order"
    );
    assert_eq!(speaker_arrangement(&[1, 1]), None, "a channel twice");
}

#[test]
fn an_ambisonic_config_is_read_and_checked() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ambisonic = plugin.ambisonic().unwrap();
    let ambix = AmbisonicConfig::new(AmbisonicOrdering::Acn, AmbisonicNormalization::Sn3d);
    assert!(ambisonic.is_config_supported(&ambix).unwrap());
    assert!(
        !ambisonic
            .is_config_supported(&AmbisonicConfig::new(
                AmbisonicOrdering::FuMa,
                AmbisonicNormalization::MaxN
            ))
            .unwrap()
    );
    assert_eq!(ambisonic.config(Direction::Output, 0), Some(ambix));
    assert_eq!(ambisonic.config(Direction::Output, 1), None);
    lib.set_fault(fault::BAD_AMBISONIC_ORDERING);
    assert_eq!(
        ambisonic.config(Direction::Output, 0),
        None,
        "an ordering CLAP does not define is refused"
    );
}

#[test]
fn a_port_type_name_clap_defines_is_the_same_type_however_it_is_spelled() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ports = plugin.configurable_audio_ports().unwrap();
    let _ = lib.records();
    let request = |name: &str, channel_count, details| {
        [ConfigurationRequest::new(
            Direction::Output,
            0,
            ChannelCount::from_count(channel_count),
        )
        .with_port_type(PortType::from(name))
        .with_details(details)]
    };
    // Without details these would put a null `port_details` in front of a plugin that casts it.
    for requests in [
        request("surround", 2, PortDetails::None),
        request("ambisonic", 4, PortDetails::None),
        request("mono", 2, PortDetails::None),
    ] {
        assert_eq!(
            ports.can_apply_configuration(&requests).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            ports.apply_configuration(&requests).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert!(lib.of_kind(kind::CONFIG_REQUEST).is_empty());
    // With its details it is the known type: sent as "surround".
    assert!(
        ports
            .can_apply_configuration(&request("surround", 2, PortDetails::Surround(&[0, 1])))
            .unwrap()
    );
    assert_eq!(lib.of_kind(kind::CONFIG_REQUEST)[0].i[3], pack(b"surround"));
}

#[test]
fn a_request_that_breaks_the_headers_channel_rules_never_reaches_the_plugin() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ports = plugin.configurable_audio_ports().unwrap();
    let _ = lib.records();
    let request = |port_type, channel_count, details| {
        [ConfigurationRequest::new(
            Direction::Output,
            0,
            ChannelCount::from_count(channel_count),
        )
        .with_port_type(port_type)
        .with_details(details)]
    };
    let bad = [
        request(PortType::Mono, 2, PortDetails::None),
        request(PortType::Stereo, 1, PortDetails::None),
        request(PortType::Surround, 2, PortDetails::Surround(&[0, 0])),
        request(PortType::Surround, 2, PortDetails::Surround(&[0, 20])),
        request(PortType::Surround, 1, PortDetails::Surround(&[255])),
    ];
    for requests in &bad {
        assert_eq!(
            ports.apply_configuration(requests).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert!(lib.of_kind(kind::CONFIG_REQUEST).is_empty());
    assert!(
        ports
            .can_apply_configuration(&request(PortType::Mono, 1, PortDetails::None))
            .unwrap()
    );
    assert!(
        ports
            .can_apply_configuration(&request(PortType::Stereo, 2, PortDetails::None))
            .unwrap()
    );
    assert!(
        ports
            .can_apply_configuration(&request(
                PortType::Surround,
                2,
                PortDetails::Surround(&[19, 0])
            ))
            .unwrap()
    );
}

#[test]
fn a_channel_map_shorter_than_the_port_is_refused() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let surround = plugin.surround().unwrap();
    lib.set_fault(fault::SURROUND_SHORT);
    let mut map = [0u8; 4];
    assert_eq!(
        surround
            .channel_map(Direction::Output, 0, &mut map)
            .unwrap_err()
            .kind(),
        ErrorKind::Malformed,
        "1 stored for a stereo port"
    );
}

#[test]
fn the_stable_id_is_used_when_the_plugin_answers_both_ids() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.set_fault(fault::COMPAT_DIFFERS);
    assert!(
        plugin
            .surround()
            .unwrap()
            .is_channel_mask_supported(ChannelMask::FL | ChannelMask::FR)
            .unwrap(),
        "the compat vtable would say no"
    );
    // Only the compat id: the other vtable is the one there is.
    lib.set_exts(ext::ALL, ext::SURROUND);
    assert!(
        !plugin
            .surround()
            .unwrap()
            .is_channel_mask_supported(ChannelMask::FL | ChannelMask::FR)
            .unwrap()
    );
}

#[test]
fn a_ports_channel_map_is_read_from_its_type_and_the_extension_that_says_more() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let ambix =
        |order| ChannelMap::Ambisonic(AmbisonicFormat::ambix(AmbisonicOrder::new(order).unwrap()));
    let discrete = |count| ChannelMap::Discrete(ChannelCount::from_count(count));
    // (port type, channels, map): 0 stereo, 1 mono, 2 surround, 3 ambisonic, 4 none.
    let cases = [
        (0, 2, ChannelMap::STEREO),
        (0, 3, discrete(3)),
        (1, 1, ChannelMap::MONO),
        (1, 2, discrete(2)),
        // The plugin's surround map is FL, FR.
        (2, 2, ChannelMap::STEREO),
        (3, 4, ambix(1)),
        (3, 9, ambix(2)),
        (3, 5, discrete(5)),
        (4, 2, discrete(2)),
    ];
    for (port_type, channels, map) in cases {
        lib.set_port_type(port_type);
        lib.set_port_shape(channels, u64::MAX);
        assert_eq!(
            plugin.port_channel_map(Direction::Output, 0).unwrap(),
            map,
            "type {port_type}, {channels} channels"
        );
    }
    // A surround or ambisonic port of a plugin without the extension is channels and no more.
    lib.set_exts(ext::AUDIO_PORTS, 0);
    for (port_type, channels) in [(2, 2), (3, 4)] {
        lib.set_port_type(port_type);
        lib.set_port_shape(channels, u64::MAX);
        let map = plugin.port_channel_map(Direction::Output, 0).unwrap();
        assert_eq!(map, discrete(channels as u16));
    }
    lib.set_exts(0, 0);
    let error = plugin.port_channel_map(Direction::Output, 0).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    lib.set_exts(ext::ALL, 0);
    lib.set_port_type(0);
    lib.set_port_shape(2, u64::MAX);
}

#[test]
fn a_port_with_more_channels_than_a_count_holds_is_malformed() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let read = |plugin: &mut Plugin| plugin.audio_ports().unwrap().port(0, Direction::Output);
    lib.set_port_shape(65_535, u64::MAX);
    assert_eq!(
        read(&mut plugin).unwrap().channel_count,
        ChannelCount::from_count(u16::MAX)
    );
    lib.set_port_shape(65_536, u64::MAX);
    assert_eq!(read(&mut plugin).unwrap_err().kind(), ErrorKind::Malformed);
    lib.set_port_shape(2, u64::MAX);
}

#[test]
fn a_main_port_with_more_channels_than_a_count_holds_is_malformed() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let configs = plugin.audio_ports_config().unwrap();
    let first = || configs.configs().next().unwrap();
    lib.set_port_shape(65_535, u64::MAX);
    let main = first().unwrap().main_output.unwrap();
    assert_eq!(main.channel_count, ChannelCount::from_count(u16::MAX));
    lib.set_port_shape(65_536, u64::MAX);
    assert_eq!(first().unwrap_err().kind(), ErrorKind::Malformed);
    lib.set_port_shape(2, u64::MAX);
}

#[test]
fn a_request_made_from_a_map_reaches_the_plugin_as_that_map() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let five_one = ChannelMap::from(SoundSystem::Surround51);
    let mut surround = [0; MAX_CHANNELS];
    let request =
        ConfigurationRequest::from_channel_map(Direction::Output, 0, &five_one, &mut surround)
            .unwrap();
    let _ = lib.records();
    let configurable = plugin.configurable_audio_ports().unwrap();
    let _ = configurable.can_apply_configuration(&[request]).unwrap();
    let records = lib.of_kind(kind::CONFIG_REQUEST);
    let sent: Vec<_> = records.iter().map(|r| (r.i[2], r.i[4])).collect();
    // Six channels, and the bytes FL FR FC LFE SL SR (0 to 3, 9, 10), packed low byte first.
    assert_eq!(sent, [(6, 0x0A09_0302_0100)]);
}

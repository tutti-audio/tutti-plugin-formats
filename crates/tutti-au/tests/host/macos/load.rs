use tutti_au::tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelCount, ChannelMap, MaxBlock, SoundSystem,
};
use tutti_au::tutti_units::{SampleRate, Samples, Seconds};
use tutti_au::{
    Component, ComponentFlags, ComponentId, ComponentVersion, ErrorKind, FourCc, Host, Status,
    component_type,
};
use tutti_au_test_plugin::{Variant, register};

use super::support::{activate, apple, id_of, instantiate, load, main_thread, turn_until};

trials!(
    the_registry_lists_a_registered_unit_with_its_name_and_version,
    a_unit_the_registry_lacks_is_not_found,
    a_plugin_describes_itself_and_its_buses,
    a_bus_takes_a_name_and_a_latency_while_the_plugin_is_active,
    a_bus_keeps_the_channel_map_it_is_given,
    activation_sets_the_rate_of_each_bus_and_keeps_its_channels,
    a_refused_activation_gives_the_plugin_back_with_the_units_status,
    a_version_2_unit_is_the_same_plugin,
    midi_cables_are_as_many_as_a_cable_number_can_name,
    a_panic_of_the_apps_wake_is_counted_and_the_plugin_still_comes,
);

fn midi_cables_are_as_many_as_a_cable_number_can_name() {
    let plugin = load(Variant::ManyCables);
    assert_eq!(plugin.virtual_midi_cable_count(), 256);
    assert_eq!(plugin.midi_output_names().len(), 256);
}

fn a_panic_of_the_apps_wake_is_counted_and_the_plugin_still_comes() {
    register();
    let host = Host::new(main_thread()).with_notify(|_| panic!("the app's wake"));
    let component = Component::find(id_of(Variant::Plain)).expect("the unit is registered");
    let mut instantiation = component.instantiate(&host);
    let mut answer = None;
    turn_until("no plugin", || {
        answer = instantiation.try_take();
        answer.is_some()
    });
    let plugin = answer.expect("an answer").expect("a plugin");
    // The answer is there before the wake, which another thread may still be in.
    turn_until("no count", || plugin.counts().panics == 1);
}

fn the_registry_lists_a_registered_unit_with_its_name_and_version() {
    register();
    let id = id_of(Variant::Plain);
    let listed: Vec<_> = Component::all().filter(|c| c.id() == id).collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(Component::find(id), Some(listed[0]));
    // It is registered as "Tutti: Test".
    assert_eq!(listed[0].name().as_deref(), Some("Test"));
    assert_eq!(listed[0].manufacturer_name().as_deref(), Some("Tutti"));
    let version = ComponentVersion {
        major: 1,
        minor: 2,
        bug_fix: 3,
    };
    assert_eq!(listed[0].version(), Some(version));
    assert!(listed[0].flags().contains(ComponentFlags::IS_V3_AUDIO_UNIT));
}

fn a_unit_the_registry_lacks_is_not_found() {
    assert_eq!(
        Component::find(apple(component_type::EFFECT, *b"none")),
        None
    );
    let any = FourCc::from(0);
    let wildcard = ComponentId {
        kind: any,
        subtype: any,
        manufacturer: any,
    };
    assert_eq!(
        Component::find(wildcard),
        None,
        "a zero code is no identity"
    );
}

fn a_plugin_describes_itself_and_its_buses() {
    let plugin = load(Variant::Plain);
    assert_eq!(plugin.component().id(), id_of(Variant::Plain));
    assert!(plugin.is_loaded_in_process());
    assert_eq!(plugin.latency(), Seconds::new(0.25));
    assert_eq!(plugin.tail_time(), Seconds::new(f64::INFINITY));
    let inputs = plugin.input_buses();
    assert_eq!(inputs.len(), 2);
    assert!(inputs.get(2).is_none());
    let names: Vec<_> = inputs.iter().map(|bus| bus.name()).collect();
    assert_eq!(names, [Some("Main".into()), Some("Side".into())]);
    assert_eq!(inputs.get(0).unwrap().channel_map(), ChannelMap::STEREO);
    assert_eq!(
        plugin.output_buses().iter().last().unwrap().name(),
        Some("Copy".into())
    );
}

fn a_bus_takes_a_name_and_a_latency_while_the_plugin_is_active() {
    let (plugin, _processor) = activate(load(Variant::Plain));
    let mut bus = plugin.output_buses().get(0).unwrap();
    assert_eq!(bus.context_presentation_latency(), Seconds::ZERO);
    bus.set_context_presentation_latency(Seconds::new(0.125));
    bus.set_name(Some("Drums"));
    let bus = plugin.output_buses().get(0).unwrap();
    assert_eq!(bus.context_presentation_latency(), Seconds::new(0.125));
    assert_eq!(bus.name().as_deref(), Some("Drums"));
}

fn a_bus_keeps_the_channel_map_it_is_given() {
    let plugin = load(Variant::Plain);
    let mut bus = plugin.input_buses().get(0).unwrap();
    let maps = [
        ChannelMap::MONO,
        ChannelMap::STEREO,
        ChannelMap::from(SoundSystem::Quad),
        ChannelMap::from(SoundSystem::Surround51),
        ChannelMap::from(SoundSystem::Surround71),
        ChannelMap::from(SoundSystem::Surround714),
        ChannelMap::from(AmbisonicFormat::ambix(AmbisonicOrder::new(1).unwrap())),
        ChannelMap::Discrete(ChannelCount::from(5)),
        ChannelMap::Discrete(ChannelCount::from(24)),
    ];
    for map in maps {
        bus.set_channel_map(&map).unwrap();
        assert_eq!(bus.channel_map(), map);
        assert_eq!(bus.channels(), map.channels());
    }
    let error = bus.set_channel_map(&ChannelMap::EMPTY).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

fn activation_sets_the_rate_of_each_bus_and_keeps_its_channels() {
    let plugin = load(Variant::Plain);
    let map = ChannelMap::from(SoundSystem::Surround51);
    plugin
        .input_buses()
        .get(1)
        .unwrap()
        .set_channel_map(&map)
        .unwrap();
    let (plugin, _processor) = super::support::activate(plugin);
    let maps: Vec<_> = plugin
        .input_buses()
        .iter()
        .map(|bus| bus.channel_map())
        .collect();
    assert_eq!(maps, [ChannelMap::STEREO, map]);
    let rate = SampleRate::new(48_000.0);
    assert!(
        plugin
            .input_buses()
            .iter()
            .all(|bus| bus.sample_rate() == rate)
    );
    assert!(
        plugin
            .output_buses()
            .iter()
            .all(|bus| bus.sample_rate() == rate)
    );
}

fn a_refused_activation_gives_the_plugin_back_with_the_units_status() {
    let plugin = load(Variant::AllocateFails);
    let id = plugin.id();
    let rate = SampleRate::new(48_000.0).unwrap();
    let max = MaxBlock::new(Samples::new(64)).unwrap();
    let (plugin, error) = plugin.activate(rate, max).unwrap_err().into_parts();
    assert_eq!(plugin.id(), id);
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(error.status(), Some(Status::new(-10875)));
}

fn a_version_2_unit_is_the_same_plugin() {
    let plugin = instantiate(apple(component_type::EFFECT, *b"dely")).unwrap();
    assert!(
        !plugin
            .component()
            .flags()
            .contains(ComponentFlags::IS_V3_AUDIO_UNIT)
    );
    assert!(plugin.is_loaded_in_process());
    assert_eq!(
        plugin.input_buses().get(0).unwrap().channel_map(),
        ChannelMap::STEREO
    );
}

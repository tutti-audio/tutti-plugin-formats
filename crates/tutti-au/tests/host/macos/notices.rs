use objc2::rc::autoreleasepool;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use tutti_au::tutti_units::Seconds;
use tutti_au::{
    ChannelCapability, Inactive, Notices, ParameterAddress, ParameterEdit, ParameterEditKind,
    Plugin, Preset, RenderQuality,
};
use tutti_au_test_plugin::{CUTOFF, GAIN, Gesture, LastUnit, MUSIC_EFFECT, V2_EFFECT};

use super::support::{activate, test_unit, test_unit_with_wakes};

trials!(
    a_change_of_the_unit_wakes_the_host_and_is_given_once,
    a_gesture_in_the_view_is_given_in_order,
    what_the_host_sets_is_no_edit,
    a_parameter_listed_before_the_unit_replaced_them_sets_the_new_one,
    other_parameters_are_followed_once_their_notice_is_taken,
    a_preset_of_a_version_2_unit_gives_every_parameter_when_it_can_be_read,
    a_state_of_a_version_3_unit_is_one_notice,
    the_end_of_the_units_process_is_told_from_anothers,
    a_dropped_plugin_leaves_no_observer_and_frees_its_unit,
    a_units_properties_are_read_and_set,
    each_property_that_changes_is_its_own_notice,
    a_parameter_outlives_its_plugin,
);

const LIMIT: Duration = Duration::from_secs(20);

fn edit(address: u64, kind: ParameterEditKind, value: f32, host_time: u64) -> ParameterEdit {
    ParameterEdit {
        address: ParameterAddress::new(address),
        kind,
        value,
        host_time,
    }
}

/// The edits of `plugin` up to when they are `enough`. The system gives them a moment after they are made, from a
/// thread of its own; the limit is only for edits that never come.
fn edits_until(
    plugin: &Plugin<Inactive>,
    enough: impl Fn(&[ParameterEdit]) -> bool,
) -> Vec<ParameterEdit> {
    let start = Instant::now();
    let mut edits: Vec<ParameterEdit> = Vec::new();
    while !enough(&edits) && start.elapsed() < LIMIT {
        for edit in plugin.take_edits() {
            // However many calls they came in, a value replaces the one before it.
            let is_same = |last: &&mut ParameterEdit| {
                (last.address, last.kind, edit.kind)
                    == (
                        edit.address,
                        ParameterEditKind::Value,
                        ParameterEditKind::Value,
                    )
            };
            match edits.last_mut().filter(is_same) {
                Some(last) => *last = edit,
                None => edits.push(edit),
            }
        }
        std::thread::yield_now();
    }
    edits
}

fn a_change_of_the_unit_wakes_the_host_and_is_given_once() {
    let (plugin, woken) = test_unit_with_wakes(MUSIC_EFFECT);
    let _ = plugin.take_notices();
    let unit = LastUnit::get().unwrap();
    unit.set_latency(0.5);
    assert_eq!(woken.recv_timeout(LIMIT), Ok(plugin.id()));
    assert_eq!(plugin.take_notices(), Notices::LATENCY);
    assert_eq!(plugin.latency(), Seconds::new(0.5));
    assert_eq!(plugin.take_notices(), Notices::empty());
    // It is seen while the plugin is active too.
    let (plugin, _processor) = activate(plugin);
    let _ = plugin.take_notices();
    unit.set_latency(0.25);
    assert_eq!(plugin.take_notices(), Notices::LATENCY);
}

fn a_gesture_in_the_view_is_given_in_order() {
    let (plugin, woken) = test_unit_with_wakes(MUSIC_EFFECT);
    let unit = LastUnit::get().unwrap();
    unit.turn(CUTOFF, Gesture::Touch, 1000.0, 10);
    unit.turn(CUTOFF, Gesture::Value, 1100.0, 11);
    unit.turn(CUTOFF, Gesture::Value, 1200.0, 12);
    unit.turn(GAIN, Gesture::Value, 0.75, 13);
    unit.turn(CUTOFF, Gesture::Value, 1300.0, 14);
    unit.turn(CUTOFF, Gesture::Release, 1300.0, 15);
    assert_eq!(woken.recv_timeout(LIMIT), Ok(plugin.id()));

    // The system keeps the order of each parameter's own changes.
    let edits = edits_until(&plugin, |edits| {
        edits.iter().any(|e| e.kind == ParameterEditKind::Release)
            && edits.iter().any(|e| e.address.get() == GAIN)
    });
    let (cutoff, gain): (Vec<_>, Vec<_>) =
        edits.into_iter().partition(|e| e.address.get() == CUTOFF);
    assert_eq!(
        cutoff,
        [
            edit(CUTOFF, ParameterEditKind::Touch, 1000.0, 10),
            edit(CUTOFF, ParameterEditKind::Value, 1300.0, 14),
            edit(CUTOFF, ParameterEditKind::Release, 1300.0, 15),
        ]
    );
    assert_eq!(gain, [edit(GAIN, ParameterEditKind::Value, 0.75, 13)]);
}

fn what_the_host_sets_is_no_edit() {
    let plugin = test_unit(MUSIC_EFFECT);
    let parameters = plugin.parameters();
    let gain = parameters.iter().find(|p| p.address().get() == GAIN);
    gain.unwrap().set_value(0.25);
    // The changes of one parameter come in order, so the host's would come before this one.
    LastUnit::get().unwrap().turn(GAIN, Gesture::Touch, 0.75, 1);
    let edits = edits_until(&plugin, |edits| {
        edits.iter().any(|e| e.kind == ParameterEditKind::Touch)
    });
    assert_eq!(edits, [edit(GAIN, ParameterEditKind::Touch, 0.75, 1)]);
}

fn a_parameter_listed_before_the_unit_replaced_them_sets_the_new_one() {
    // The pool lets go of the first tree.
    let (plugin, unit, gain) = autoreleasepool(|_| {
        let plugin = test_unit(MUSIC_EFFECT);
        let unit = LastUnit::get().unwrap();
        let gain = plugin.parameters().swap_remove(2);
        assert_eq!(gain.address().get(), GAIN);
        let _ = plugin.take_notices();
        unit.replace_parameters();
        assert_eq!(plugin.take_notices(), Notices::PARAMETERS);
        (plugin, unit, gain)
    });
    gain.set_value(0.25);
    assert_eq!(gain.value(), 0.25);
    assert_eq!(plugin.parameters()[2].value(), 0.25);
    assert_eq!(gain.value_to_text(0.5).as_deref(), Some("0.5 units"));
    assert_eq!(gain.text_to_value("0.75 units"), 0.75);
    // Nor is this set an edit.
    unit.turn(GAIN, Gesture::Touch, 0.75, 1);
    let edits = edits_until(&plugin, |edits| {
        edits.iter().any(|e| e.kind == ParameterEditKind::Touch)
    });
    assert_eq!(edits, [edit(GAIN, ParameterEditKind::Touch, 0.75, 1)]);
}

fn other_parameters_are_followed_once_their_notice_is_taken() {
    let plugin = test_unit(MUSIC_EFFECT);
    let unit = LastUnit::get().unwrap();
    let _ = plugin.take_notices();
    unit.replace_parameters();
    assert_eq!(plugin.take_notices(), Notices::PARAMETERS);
    unit.turn(GAIN, Gesture::Value, 0.75, 1);
    let edits = edits_until(&plugin, |edits| !edits.is_empty());
    assert_eq!(edits, [edit(GAIN, ParameterEditKind::Value, 0.75, 1)]);
}

fn a_preset_of_a_version_2_unit_gives_every_parameter_when_it_can_be_read() {
    let mut plugin = test_unit(V2_EFFECT);
    let parameters = plugin.parameters();
    let _ = parameters[0].value();
    let loud = Preset {
        number: 1,
        name: "Loud".to_owned(),
    };
    plugin.set_current_preset(&loud).unwrap();
    let edits = edits_until(&plugin, |edits| edits.len() == 2);
    let values: Vec<_> = edits.iter().map(|e| (e.address, e.kind, e.value)).collect();
    let new = |index: usize, value| (parameters[index].address(), ParameterEditKind::Value, value);
    assert_eq!(values, [new(0, 0.9), new(1, 0.5)]);
    assert_eq!(parameters[0].value(), 0.9);
}

fn a_state_of_a_version_3_unit_is_one_notice() {
    let mut plugin = test_unit(MUSIC_EFFECT);
    let state = plugin.full_state().unwrap();
    let _ = plugin.take_notices();
    plugin.set_full_state(&state).unwrap();
    assert!(plugin.take_notices().contains(Notices::PARAMETER_VALUES));
}

fn the_end_of_the_units_process_is_told_from_anothers() {
    let plugin = test_unit(MUSIC_EFFECT);
    let _ = plugin.take_notices();
    let unit = LastUnit::get().unwrap();
    unit.post_invalidation(false);
    assert_eq!(plugin.take_notices(), Notices::empty());
    unit.post_invalidation(true);
    assert_eq!(plugin.take_notices(), Notices::INVALIDATED);
}

fn a_dropped_plugin_leaves_no_observer_and_frees_its_unit() {
    let (plugin, woken) = test_unit_with_wakes(MUSIC_EFFECT);
    let unit = LastUnit::get().unwrap();
    let parameters = plugin.parameters();
    let (plugin, processor) = activate(plugin);
    drop(plugin);
    while woken.try_recv().is_ok() {}
    // The unit is kept alive here, and nobody listens to it: every observer has the call that wakes the host, and
    // the channel ends when the last of them is gone.
    unit.set_latency(0.5);
    unit.post_invalidation(true);
    assert_eq!(
        woken.recv_timeout(LIMIT),
        Err(RecvTimeoutError::Disconnected)
    );
    drop((unit, processor, parameters));
    assert!(LastUnit::get().is_none(), "the unit is still alive");
}

fn a_units_properties_are_read_and_set() {
    let mut plugin = test_unit(MUSIC_EFFECT);
    assert!(plugin.takes_midi());
    assert_eq!(plugin.virtual_midi_cable_count(), 4);
    assert_eq!(plugin.midi_output_names(), ["Out"]);
    assert!(!plugin.supports_mpe());
    let pair = |inputs, outputs| ChannelCapability { inputs, outputs };
    assert_eq!(plugin.channel_capabilities(), [pair(2, 2), pair(-1, -2)]);

    assert!(!plugin.should_bypass_effect());
    plugin.set_should_bypass_effect(true);
    assert!(plugin.should_bypass_effect());
    let quality = RenderQuality::new(64).unwrap();
    plugin.set_render_quality(quality);
    assert_eq!(plugin.render_quality(), Some(quality));
    plugin.set_context_name(Some("Track 3"));
    let unit = LastUnit::get().unwrap();
    assert_eq!(unit.context_name().as_deref(), Some("Track 3"));
}

fn each_property_that_changes_is_its_own_notice() {
    let plugin = test_unit(MUSIC_EFFECT);
    let unit = LastUnit::get().unwrap();
    for (property, notice) in [
        ("tailTime", Notices::TAIL_TIME),
        ("inputBusses", Notices::BUSES),
        ("outputBusses", Notices::BUSES),
        (
            "currentPreset",
            // The system has a preset change every value.
            Notices::CURRENT_PRESET | Notices::PARAMETER_VALUES,
        ),
        ("allParameterValues", Notices::PARAMETER_VALUES),
    ] {
        let _ = plugin.take_notices();
        unit.announce(property);
        assert_eq!(plugin.take_notices(), notice, "{property}");
    }
}

fn a_parameter_outlives_its_plugin() {
    let plugin = test_unit(MUSIC_EFFECT);
    let parameter = plugin.parameters().remove(0);
    drop(plugin);
    assert!(LastUnit::get().is_some(), "the parameter keeps its unit");
    parameter.set_value(440.0);
    assert_eq!(parameter.value(), 440.0);
    drop(parameter);
    assert!(LastUnit::get().is_none(), "the unit is still alive");
}

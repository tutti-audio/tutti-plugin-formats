//! The value kept with a plugin, and the properties of a version 2 unit.

use std::sync::Arc;

use objc2_audio_toolbox::{
    kAudioUnitErr_InvalidProperty, kAudioUnitProperty_MaximumFramesPerSlice,
};
use tutti_au::{ErrorKind, Inactive, Plugin};
use tutti_au_test_plugin::{V2_EFFECT, Variant};

use crate::support::{activate, load, test_unit};

fn is_open(plugin: &mut Plugin<Inactive>) -> bool {
    match plugin.keep_until_destroyed(Box::new(())) {
        Ok(()) => true,
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
            false
        }
    }
}

#[test]
fn a_plugin_keeps_one_value_until_it_is_destroyed() {
    let mut plugin = test_unit(V2_EFFECT);
    let value = Arc::new(());
    plugin
        .keep_until_destroyed(Box::new(Arc::clone(&value)))
        .expect("a new plugin");
    let second = Arc::new(());
    let error = plugin
        .keep_until_destroyed(Box::new(Arc::clone(&second)))
        .expect_err("it keeps one");
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(Arc::strong_count(&second), 1);
    let (plugin, _processor) = activate(plugin);
    let plugin = plugin.deactivate();
    assert_eq!(Arc::strong_count(&value), 2);
    drop(plugin);
    assert_eq!(Arc::strong_count(&value), 1);
}

#[test]
fn reading_a_plugin_does_not_use_it() {
    let mut plugin = test_unit(V2_EFFECT);
    plugin.parameters();
    plugin.full_state().expect("a state");
    plugin.factory_presets();
    plugin.take_notices();
    let not_a_state = plugin.set_full_state(b"no property list").unwrap_err();
    assert_eq!(not_a_state.kind(), ErrorKind::InvalidInput);
    assert!(is_open(&mut plugin));
}

#[test]
fn a_state_a_preset_a_view_and_an_activation_use_the_plugin() {
    type Use = fn(Plugin<Inactive>) -> Plugin<Inactive>;
    let uses: [(&str, Use); 5] = [
        ("state", |mut plugin| {
            let state = plugin.full_state().expect("a state");
            plugin.set_full_state(&state).expect("its own state");
            plugin
        }),
        ("document state", |mut plugin| {
            let state = plugin.full_state_for_document().expect("a state");
            plugin
                .set_full_state_for_document(&state)
                .expect("its own state");
            plugin
        }),
        ("preset", |mut plugin| {
            let preset = plugin.factory_presets().remove(0);
            plugin.set_current_preset(&preset).expect("its own preset");
            plugin
        }),
        ("view", |plugin| {
            drop(plugin.request_view());
            plugin
        }),
        ("activation", |plugin| activate(plugin).0.deactivate()),
    ];
    for (name, make_used) in uses {
        let mut plugin = make_used(test_unit(V2_EFFECT));
        assert!(!is_open(&mut plugin), "{name}");
    }
}

#[test]
fn a_property_is_read_from_a_version_2_unit_alone() {
    let plugin = test_unit(V2_EFFECT);
    let mut frames = 0_u32;
    // SAFETY: the property's value is a `u32`, and the unit reads nothing.
    unsafe { plugin.v2_property(kAudioUnitProperty_MaximumFramesPerSlice, &mut frames) }
        .expect("every version 2 unit has it");
    assert_ne!(frames, 0);

    // SAFETY: the unit does not have the property.
    let error = unsafe { plugin.v2_property(0xffff_0000, &mut frames) }.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(
        error.status().map(|status| status.get()),
        Some(kAudioUnitErr_InvalidProperty)
    );

    // SAFETY: a version 3 unit is not asked.
    let error = unsafe {
        load(Variant::Plain).v2_property(kAudioUnitProperty_MaximumFramesPerSlice, &mut frames)
    }
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

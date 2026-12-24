//! The value kept with a plugin, and the properties of a version 2 unit.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::autoreleasepool;
use objc2_audio_toolbox::{
    kAudioUnitErr_InvalidProperty, kAudioUnitProperty_MaximumFramesPerSlice,
};
use tutti_au::{ErrorKind, Inactive, Plugin, Preset};
use tutti_au_test_plugin::{Extension, V2_EFFECT, Variant, register_extended};

use super::support::{activate, load, test_unit};

trials!(
    a_plugin_keeps_one_value_until_it_is_destroyed,
    the_value_stays_while_anything_keeps_the_unit,
    the_value_is_dropped_after_the_unit_is_closed,
    reading_a_plugin_does_not_use_it,
    a_state_a_preset_a_view_and_an_activation_use_the_plugin,
    a_property_is_read_from_a_version_2_unit_alone,
);

fn is_open(plugin: &mut Plugin<Inactive>) -> bool {
    match plugin.keep_until_destroyed(Box::new(())) {
        Ok(()) => true,
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
            false
        }
    }
}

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

/// A parameter and a request for a view keep the unit alive, and so the value. A view does too: see the tests of views.
fn the_value_stays_while_anything_keeps_the_unit() {
    let value = Arc::new(());
    let kept_by = |keep: fn(&Plugin<Inactive>) -> Box<dyn Any>| {
        let mut plugin = test_unit(V2_EFFECT);
        plugin
            .keep_until_destroyed(Box::new(Arc::clone(&value)))
            .expect("a new plugin");
        let keeper = keep(&plugin);
        drop(plugin);
        assert_eq!(Arc::strong_count(&value), 2, "the unit is alive");
        drop(keeper);
        assert_eq!(Arc::strong_count(&value), 1, "nothing keeps the unit");
    };
    kept_by(|plugin| Box::new(plugin.parameters().remove(0)));
    kept_by(|plugin| Box::new(plugin.request_view()));
}

static CLOSED: AtomicBool = AtomicBool::new(false);
static CLOSED_BEFORE_THE_VALUE: AtomicBool = AtomicBool::new(false);

struct SeesTheUnitClosed;

impl Drop for SeesTheUnitClosed {
    fn drop(&mut self) {
        CLOSED_BEFORE_THE_VALUE.store(CLOSED.load(Ordering::SeqCst), Ordering::SeqCst);
    }
}

fn the_value_is_dropped_after_the_unit_is_closed() {
    let codes = (*b"aumf", *b"kept");
    register_extended(Extension {
        codes,
        property_size: |_| None,
        property: |_, _| 0,
        render: || {},
        close: || CLOSED.store(true, Ordering::SeqCst),
    });
    let new_plugin = || {
        let mut plugin = test_unit(codes);
        plugin
            .keep_until_destroyed(Box::new(SeesTheUnitClosed))
            .expect("a new plugin");
        // The system opens and closes units of its own while it makes one.
        CLOSED.store(false, Ordering::SeqCst);
        CLOSED_BEFORE_THE_VALUE.store(false, Ordering::SeqCst);
        plugin
    };
    let is_closed_first = |last: Box<dyn Any>| {
        assert!(!CLOSED.load(Ordering::SeqCst));
        drop(last);
        CLOSED_BEFORE_THE_VALUE.load(Ordering::SeqCst)
    };
    // The system lets go of what it was asked for in a pool when the pool ends, as at the end of a turn of the main
    // thread's loop.
    let plugin = autoreleasepool(|_| new_plugin());
    assert!(is_closed_first(Box::new(plugin)), "the plugin is the last");
    let parameters = autoreleasepool(|_| activate(new_plugin()).0.parameters());
    assert!(
        is_closed_first(Box::new(parameters)),
        "a parameter is the last"
    );
}

fn reading_a_plugin_does_not_use_it() {
    let mut plugin = test_unit(V2_EFFECT);
    let _ = plugin.parameters();
    plugin.full_state().expect("a state");
    let _ = plugin.factory_presets();
    let _ = plugin.take_notices();
    let not_a_state = plugin.set_full_state(b"no property list").unwrap_err();
    assert_eq!(not_a_state.kind(), ErrorKind::InvalidInput);
    assert!(is_open(&mut plugin));
}

fn a_state_a_preset_a_view_and_an_activation_use_the_plugin() {
    type Use = fn(Plugin<Inactive>) -> Plugin<Inactive>;
    let uses: [(&str, Use); 7] = [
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
        ("refused state", |mut plugin| {
            let no_data = r#"<plist version="1.0"><dict/></plist>"#;
            let error = plugin.set_full_state(no_data.as_bytes()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Refused);
            plugin
        }),
        ("refused preset", |mut plugin| {
            let error = plugin
                .set_current_preset(&Preset::user("Mine"))
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Refused);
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

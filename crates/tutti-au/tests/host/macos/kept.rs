//! The value kept with a plugin, and the properties of a version 2 unit.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_audio_toolbox::{
    kAudioUnitErr_InvalidProperty, kAudioUnitProperty_MaximumFramesPerSlice,
};
use objc2_foundation::{NSDate, NSRunLoop};
use tutti_au::tutti_rt_main_thread::MainThreadMarker;
use tutti_au::{Component, ComponentId, ErrorKind, FourCc, Host, Inactive, Plugin, Preset};
use tutti_au_test_plugin::{Extension, MANUFACTURER, V2_EFFECT, Variant, register_extended};

use super::support::{activate, load, test_unit};

trials!(
    a_plugin_keeps_one_value_until_it_is_destroyed,
    the_value_stays_while_anything_uses_the_unit,
    a_version_2_unit_is_closed_after_its_last_events,
    a_unit_nobody_took_is_closed_after_its_last_events,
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

/// A parameter and a request for a view keep the value. A view does too: see the tests of views.
fn the_value_stays_while_anything_uses_the_unit() {
    let value = Arc::new(());
    let kept_by = |keep: fn(&Plugin<Inactive>) -> Box<dyn Any>| {
        let mut plugin = test_unit(V2_EFFECT);
        plugin
            .keep_until_destroyed(Box::new(Arc::clone(&value)))
            .expect("a new plugin");
        let keeper = keep(&plugin);
        drop(plugin);
        assert_eq!(Arc::strong_count(&value), 2, "the unit is used");
        drop(keeper);
        assert_eq!(Arc::strong_count(&value), 1, "nothing uses the unit");
    };
    kept_by(|plugin| Box::new(plugin.parameters().remove(0)));
    kept_by(|plugin| Box::new(plugin.request_view()));
}

static CLOSED: AtomicUsize = AtomicUsize::new(0);

/// The codes of a unit that counts its closes in [`CLOSED`].
fn counted_unit() -> ([u8; 4], [u8; 4]) {
    let codes = (*b"aumf", *b"clos");
    register_extended(Extension {
        codes,
        property_size: |_| None,
        property: |_, _| 0,
        render: || {},
        close: || {
            CLOSED.fetch_add(1, Ordering::SeqCst);
        },
    });
    codes
}

/// Turns the run loop until `done`.
fn turn_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        let soon = NSDate::dateWithTimeIntervalSinceNow(0.05);
        NSRunLoop::mainRunLoop().runUntilDate(&soon);
    }
}

/// A unit is closed, and not as it is dropped: the events that were just sent would crash then.
fn a_version_2_unit_is_closed_after_its_last_events() {
    const UNITS: usize = 10;
    let codes = counted_unit();
    // The system lets go of what it was asked for in a pool when the pool ends.
    autoreleasepool(|_| {
        let mut plugins: Vec<_> = (0..UNITS).map(|_| test_unit(codes)).collect();
        // The system opens and closes units of its own while it makes one.
        CLOSED.store(0, Ordering::SeqCst);
        for plugin in &mut plugins {
            let preset = plugin.factory_presets().remove(0);
            plugin.set_current_preset(&preset).expect("its own preset");
        }
    });
    assert_eq!(CLOSED.load(Ordering::SeqCst), 0);
    turn_until("a unit stays open", || {
        CLOSED.load(Ordering::SeqCst) == UNITS
    });
}

/// As for a unit that was a plugin: one may send an event as it is made.
fn a_unit_nobody_took_is_closed_after_its_last_events() {
    let codes = counted_unit();
    autoreleasepool(|_| {
        let answered = Arc::new(AtomicBool::new(false));
        let host = Host::new(MainThreadMarker::new().expect("the main thread")).with_notify({
            let answered = Arc::clone(&answered);
            move |_| answered.store(true, Ordering::SeqCst)
        });
        let id = ComponentId {
            kind: FourCc::new(codes.0),
            subtype: FourCc::new(codes.1),
            manufacturer: FourCc::new(MANUFACTURER),
        };
        let instantiation = Component::find(id).expect("registered").instantiate(&host);
        turn_until("no answer", || answered.load(Ordering::SeqCst));
        CLOSED.store(0, Ordering::SeqCst);
        drop(instantiation);
    });
    assert_eq!(CLOSED.load(Ordering::SeqCst), 0);
    turn_until("the unit stays open", || CLOSED.load(Ordering::SeqCst) == 1);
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

//! The value kept with a plugin: `Plugin::keep_until_destroyed` takes it until a call that uses the
//! plugin ends it, holds one value, and drops it after the plugin's `destroy` on the plugin's thread.

use std::any::Any;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use clap_sys::plugin::clap_plugin;
use tutti_buffers::MaxBlock;
use tutti_clap::{ErrorKind, EventCapacity, Inactive, OutEvents, Plugin, PresetLocation};
use tutti_clap_test_plugin::{ext, kind, mode};
use tutti_events::Events;
use tutti_units::{SampleRate, Samples};

use crate::fixture::{INSTRUMENT, Lib, activate, host, make, make_with};
use crate::gui::embedded;

/// What a kept value saw when it was dropped.
#[derive(Default)]
struct Seen {
    drops: AtomicU32,
    /// The plugin's recorded call kinds at the drop, oldest first.
    calls: Mutex<Vec<u32>>,
    thread: Mutex<Option<ThreadId>>,
}

/// A kept value whose `Drop` reads the plugin's call log, so a test sees what had happened by then.
struct Witness {
    lib: Arc<Lib>,
    seen: Arc<Seen>,
}

impl Drop for Witness {
    fn drop(&mut self) {
        self.seen.drops.fetch_add(1, Ordering::SeqCst);
        *self.seen.calls.lock().unwrap() = self.lib.records().iter().map(|r| r.kind).collect();
        *self.seen.thread.lock().unwrap() = Some(std::thread::current().id());
    }
}

fn witness(lib: &Arc<Lib>) -> (Box<dyn Any + Send>, Arc<Seen>) {
    let seen = Arc::new(Seen::default());
    let value = Witness {
        lib: Arc::clone(lib),
        seen: Arc::clone(&seen),
    };
    (Box::new(value), seen)
}

fn drops(seen: &Seen) -> u32 {
    seen.drops.load(Ordering::SeqCst)
}

fn rig() -> (Arc<Lib>, Plugin<Inactive>) {
    let lib = Arc::new(Lib::plain());
    let plugin = make(&lib.entry(), INSTRUMENT);
    (lib, plugin)
}

/// The plugin has been used: the value is refused with that reason.
fn assert_closed(plugin: &mut Plugin<Inactive>) {
    let error = plugin.keep_until_destroyed(Box::new(())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(
        error.reason(),
        "keep a value until destroyed: the plugin has already been used"
    );
}

fn assert_open(plugin: &mut Plugin<Inactive>) {
    plugin
        .keep_until_destroyed(Box::new(()))
        .expect("the plugin has not been used");
}

fn rate() -> SampleRate {
    SampleRate::new(48_000.0).unwrap()
}

fn block_of(frames: usize) -> MaxBlock {
    MaxBlock::new(Samples::new(frames)).unwrap()
}

#[test]
fn a_fresh_plugin_takes_one_value_and_refuses_a_second() {
    let (lib, mut plugin) = rig();
    let (first, first_seen) = witness(&lib);
    let (second, second_seen) = witness(&lib);
    plugin.keep_until_destroyed(first).unwrap();
    let error = plugin.keep_until_destroyed(second).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(
        error.reason(),
        "keep a value until destroyed: the plugin holds a value already"
    );
    assert_eq!(drops(&second_seen), 1, "the refused value is dropped");
    assert_eq!(drops(&first_seen), 0, "the held value stays until teardown");
    drop(plugin);
    assert_eq!(drops(&first_seen), 1);
}

#[test]
fn what_does_not_reach_the_plugin_leaves_the_point_open() {
    let (_lib, mut plugin) = rig();
    let _ = plugin.id();
    let _ = plugin.descriptor();
    assert!(plugin.raw_extension(c"no.such.extension").is_none());
    assert!(plugin.raw_extension(c"clap.params").is_some());
    // SAFETY: the pointer is only read as a pointer, and not used past this statement.
    assert!(!unsafe { plugin.raw_plugin() }.as_ptr().is_null());
    let _ = plugin.params().unwrap().iter().count();
    let mut saved = Vec::new();
    plugin.state().unwrap().save(&mut saved).unwrap();
    let _ = plugin.take_notices();
    // A refusal before the plugin is reached: a frame range the header forbids.
    let error = plugin
        .activate::<f32>(
            rate(),
            Samples::new(0),
            block_of(64),
            EventCapacity::new(4, 0),
        )
        .unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::InvalidInput);
    let mut plugin = error.into_inner();
    assert_open(&mut plugin);
}

#[test]
fn activate_closes_the_point_and_deactivate_leaves_it_closed() {
    let (_lib, plugin) = rig();
    let (plugin, processor) = activate(plugin);
    drop(processor);
    let mut plugin = plugin.deactivate().unwrap();
    assert_closed(&mut plugin);
}

#[test]
fn a_refused_activation_has_reached_the_plugin_and_closed_the_point() {
    let (lib, plugin) = rig();
    lib.set_fail_activate(true);
    let error = plugin
        .activate::<f32>(
            rate(),
            Samples::new(1),
            block_of(64),
            EventCapacity::new(4, 0),
        )
        .unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::Refused);
    let mut plugin = error.into_inner();
    assert_closed(&mut plugin);
}

#[test]
fn state_load_closes_the_point() {
    let (_lib, mut plugin) = rig();
    let mut bytes = Vec::new();
    plugin.state().unwrap().save(&mut bytes).unwrap();
    plugin.state().unwrap().load(&mut bytes.as_slice()).unwrap();
    assert_closed(&mut plugin);
}

#[test]
fn state_context_load_closes_the_point() {
    let (_lib, mut plugin) = rig();
    let mut bytes = Vec::new();
    plugin
        .state_context()
        .unwrap()
        .save(&mut bytes, tutti_clap::StateContext::ForProject)
        .unwrap();
    plugin
        .state_context()
        .unwrap()
        .load(&mut bytes.as_slice(), tutti_clap::StateContext::ForProject)
        .unwrap();
    assert_closed(&mut plugin);
}

#[test]
fn a_preset_load_closes_the_point() {
    let (_lib, mut plugin) = rig();
    // Refused before the plugin: not a use of it.
    plugin
        .preset_load()
        .unwrap()
        .from_location(PresetLocation::Plugin, Some("k\0"))
        .unwrap_err();
    assert_open(&mut plugin);
    let (_lib, mut plugin) = rig();
    plugin
        .preset_load()
        .unwrap()
        .from_location(PresetLocation::Plugin, None)
        .unwrap();
    assert_closed(&mut plugin);
}

#[test]
fn gui_creation_closes_the_point() {
    let (_lib, mut plugin) = rig();
    // Asking what the gui supports is not creating it.
    let _ = plugin.gui().unwrap().preferred_api();
    embedded(&mut plugin);
    assert_closed(&mut plugin);
}

#[test]
fn params_flush_closes_the_point() {
    let (lib, mut plugin) = rig();
    lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(4, 0));
    plugin
        .params()
        .unwrap()
        .flush(Events::new(&[], Samples::new(4)).unwrap(), &mut out)
        .unwrap();
    assert_closed(&mut plugin);
}

#[test]
fn each_audio_ports_accessor_closes_the_point_when_the_plugin_has_the_extension() {
    type Accessor = fn(&mut Plugin<Inactive>) -> bool;
    let accessors: [(&str, Accessor); 5] = [
        ("audio_ports", |p| p.audio_ports().is_some()),
        ("audio_ports_config", |p| p.audio_ports_config().is_some()),
        ("audio_ports_config_info", |p| {
            p.audio_ports_config_info().is_some()
        }),
        ("audio_ports_activation", |p| {
            p.audio_ports_activation().is_some()
        }),
        ("configurable_audio_ports", |p| {
            p.configurable_audio_ports().is_some()
        }),
    ];
    for (name, accessor) in accessors {
        let (lib, mut plugin) = rig();
        assert!(
            accessor(&mut plugin),
            "{name}: the plugin has the extension"
        );
        assert_closed(&mut plugin);
        // A plugin without the extension is not reached.
        let absent = Arc::new(Lib::plain());
        absent.set_exts(
            ext::ALL
                & !(ext::AUDIO_PORTS
                    | ext::AUDIO_PORTS_CONFIG
                    | ext::AUDIO_PORTS_CONFIG_INFO
                    | ext::AUDIO_PORTS_ACTIVATION
                    | ext::CONFIGURABLE_AUDIO_PORTS),
            0,
        );
        let mut plain = make_with(&absent, &host(), INSTRUMENT, None);
        assert!(!accessor(&mut plain), "{name}: absent answers None");
        assert_open(&mut plain);
        drop(lib);
    }
}

#[test]
fn the_kept_value_is_dropped_after_destroy_on_the_plugins_thread() {
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    let _ = lib.records();
    drop(plugin);
    assert_eq!(drops(&seen), 1);
    assert_eq!(
        *seen.calls.lock().unwrap(),
        [kind::DESTROY],
        "the plugin was destroyed before the value dropped"
    );
    assert_eq!(
        *seen.thread.lock().unwrap(),
        Some(std::thread::current().id())
    );
}

#[test]
fn an_active_plugin_is_deactivated_then_destroyed_before_the_value_drops() {
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    let (plugin, _processor) = activate(plugin);
    let _ = lib.records();
    drop(plugin);
    assert_eq!(
        *seen.calls.lock().unwrap(),
        [kind::DEACTIVATE, kind::DESTROY]
    );
    assert_eq!(drops(&seen), 1);
}

#[test]
fn close_drops_the_value_once_and_a_busy_close_keeps_it() {
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    let (plugin, mut processor) = activate(plugin);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let audio = std::thread::spawn(move || {
        let audio = processor.enter().unwrap();
        held_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        drop(audio);
        processor
    });
    held_rx.recv().unwrap();
    let busy = plugin.close().expect_err("the role is held");
    assert_eq!(busy.error().kind(), ErrorKind::Busy);
    assert_eq!(
        drops(&seen),
        0,
        "a close that did not happen keeps the value"
    );
    let plugin = busy.into_inner();
    release_tx.send(()).unwrap();
    let _processor = audio.join().unwrap();
    plugin.close().expect("the role is free");
    assert_eq!(drops(&seen), 1);
    assert!(seen.calls.lock().unwrap().contains(&kind::DESTROY));
}

#[test]
fn a_plugin_an_activation_handed_back_drops_its_value_once() {
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    lib.set_fail_activate(true);
    let error = plugin
        .activate::<f32>(
            rate(),
            Samples::new(1),
            block_of(64),
            EventCapacity::new(4, 0),
        )
        .unwrap_err();
    assert_eq!(drops(&seen), 0, "the plugin was handed back with its value");
    let plugin = error.into_inner();
    assert_eq!(drops(&seen), 0);
    drop(plugin);
    assert_eq!(drops(&seen), 1);

    // The refusal dropped without taking the plugin back takes the plugin with it.
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    lib.set_fail_activate(true);
    let error = plugin
        .activate::<f32>(
            rate(),
            Samples::new(1),
            block_of(64),
            EventCapacity::new(4, 0),
        )
        .unwrap_err();
    drop(error);
    assert_eq!(drops(&seen), 1);
}

#[test]
fn the_deferred_teardown_of_a_swapped_out_plugin_drops_the_value_once_after_destroy() {
    let lib = Arc::new(Lib::plain());
    let entry = lib.entry();
    let mut first = make(&entry, INSTRUMENT);
    let (value, seen) = witness(&lib);
    first.keep_until_destroyed(value).unwrap();
    let (mut first, mut processor) = activate(first);
    let (second, _second_processor) = activate(make(&entry, INSTRUMENT));
    {
        let (audio, half) = first.enter_on_main_thread(&mut processor).unwrap();
        let _ = lib.records();
        let taken = std::mem::replace(half, second);
        drop(taken);
        assert_eq!(drops(&seen), 0, "nothing is torn down under the role");
        drop(audio);
        assert_eq!(drops(&seen), 1, "the role ended: torn down, once");
        assert!(
            seen.calls.lock().unwrap().contains(&kind::DESTROY),
            "after the plugin's destroy: {:?}",
            seen.calls.lock().unwrap()
        );
        assert_eq!(
            *seen.thread.lock().unwrap(),
            Some(std::thread::current().id())
        );
    }
    drop(first);
    drop(entry);
    assert_eq!(drops(&seen), 1, "still once, after everything is gone");
}

#[test]
fn raw_plugin_is_the_plugins_clap_plugin() {
    let (_lib, plugin) = rig();
    let mut plugin = plugin;
    // SAFETY: the pointer is read for the descriptor's id while the plugin lives, on its thread; nothing is
    // called through it.
    let id = unsafe {
        let raw = plugin.raw_plugin().as_ptr().cast::<clap_plugin>();
        std::ffi::CStr::from_ptr((*(*raw).desc).id)
            .to_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(id, plugin.descriptor().id);
    assert_open(&mut plugin);
}

#[cfg(feature = "unstable-drafts")]
mod drafts {
    use std::io::Cursor;

    use tutti_clap::StateContext;
    use tutti_clap_test_plugin::drafts::{ext, mode};

    use super::*;

    fn drafts_rig() -> (Arc<Lib>, Plugin<Inactive>) {
        let lib = Arc::new(Lib::plain());
        lib.set_draft_exts(ext::ALL);
        let plugin = make_with(&lib, &host(), INSTRUMENT, None);
        (lib, plugin)
    }

    #[test]
    fn flush_events_closes_the_point() {
        let (_lib, mut plugin) = drafts_rig();
        let mut out = OutEvents::with_capacity(EventCapacity::new(4, 0));
        plugin
            .flush_events()
            .unwrap()
            .flush(Events::new(&[], Samples::new(8)).unwrap(), &mut out)
            .unwrap();
        assert_closed(&mut plugin);
    }

    #[test]
    fn activate_in_background_closes_the_point() {
        let (lib, plugin) = drafts_rig();
        let (activating, job) = plugin
            .activate_in_background::<f32>(
                rate(),
                Samples::new(1),
                block_of(64),
                EventCapacity::new(4, 0),
            )
            .expect("activate in the background");
        // The plugin refuses the background call: the plugin comes back inactive, and only the begin of the
        // activation can have closed the point.
        lib.set_draft_mode(mode::BG_REFUSE);
        let done = job.run();
        let error = activating.finish(done).unwrap_err();
        let Ok(mut plugin) = error.into_inner() else {
            panic!("the plugin's own job failed")
        };
        assert_closed(&mut plugin);
    }

    #[test]
    fn load_in_background_closes_the_point() {
        let (_lib, mut plugin) = drafts_rig();
        // Looking the extension up does not close it; the job's load does, and the job exists from here.
        let job = plugin
            .load_in_background(Cursor::new(b"bgst".to_vec()), StateContext::ForProject)
            .unwrap();
        assert_closed(&mut plugin);
        drop(job);
    }
}

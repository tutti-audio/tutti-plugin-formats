//! The value kept with a plugin: `Plugin::keep_until_destroyed` takes it until a call that uses the
//! plugin ends it, holds one value, and drops it after the plugin's objects are released, on the plugin's
//! thread. And the raw accessors: the factory's `createInstance` and the plugin's own interfaces.

use std::any::Any;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use tutti_vst3::{ErrorKind, Inactive, InterfaceId, Plugin};
use tutti_vst3_sys::Steinberg::Vst::{IAudioProcessor_iid, IComponent_iid};
use tutti_vst3_sys::Steinberg::kResultFalse;
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, UNKNOWN_CLASS, call, kind, view_ext};

use crate::fixture::{Lib, call_of, capacities, class, host, make, make_with, marker, setup};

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
    let lib = Arc::new(Lib::new());
    let plugin = make(&lib, GAIN_CLASS);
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
fn what_does_not_reach_a_closing_call_leaves_the_point_open() {
    let (_lib, mut plugin) = rig();
    let _ = plugin.id();
    let _ = plugin.class_info();
    let _ = plugin.params().unwrap().iter().count();
    let mut saved = std::io::Cursor::new(Vec::new());
    plugin.state().save_component(&mut saved).unwrap();
    // `activate_bus` is not in the header's list.
    plugin
        .activate_bus(
            tutti_vst3::MediaType::Audio,
            tutti_vst3::Direction::Input,
            0,
        )
        .unwrap();
    let iid = InterfaceId::from_bytes(IComponent_iid.map(|b| b as u8));
    assert!(plugin.raw_component_interface(&iid).is_some());
    // SAFETY: the pointer is only read as a pointer, and not used past this statement.
    assert!(!unsafe { plugin.raw_plugin() }.as_ptr().is_null());
    // The gui's lookup and a refused creation (no editor view) is a call that reached the plugin, so it
    // is not in this list; a missing gui is.
    assert_open(&mut plugin);
}

#[test]
fn setup_processing_uses_the_plugin_and_a_refusal_hands_back_a_used_one() {
    let (lib, plugin) = rig();
    lib.set_result(call::SETUP_PROCESSING, kResultFalse);
    let failed = plugin.setup_processing::<f32>(setup()).unwrap_err();
    let mut plugin = failed.into_inner();
    assert_closed(&mut plugin);
}

#[test]
fn a_configure_refused_before_the_plugin_is_reached_leaves_the_point_open() {
    let (_lib, plugin) = rig();
    // The test plugin processes f32 only here; asking for a block above i32::MAX is refused by the binding.
    let mut huge = setup();
    huge.max_block =
        tutti_buffers::MaxBlock::new(tutti_units::Samples::new(i32::MAX as usize + 1)).unwrap();
    let failed = plugin.setup_processing::<f32>(huge).unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::InvalidInput);
    let mut plugin = failed.into_inner();
    assert_open(&mut plugin);
}

#[test]
fn state_load_closes_the_point() {
    let (_lib, mut plugin) = rig();
    plugin
        .state()
        .load(&mut 1.5f32.to_le_bytes().as_slice(), None)
        .unwrap();
    assert_closed(&mut plugin);
}

#[test]
fn creating_the_editor_closes_the_point() {
    let lib = Arc::new(Lib::new());
    lib.set_view_exts(view_ext::VIEW);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    plugin.gui().unwrap().create_editor().unwrap();
    assert_closed(&mut plugin);
}

#[test]
fn an_editor_the_plugin_does_not_have_has_still_been_asked_and_closed_the_point() {
    let (_lib, mut plugin) = rig();
    assert_eq!(
        plugin.gui().unwrap().create_editor().unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert_closed(&mut plugin);
}

#[test]
fn the_kept_value_is_dropped_after_the_plugin_objects_on_the_plugins_thread() {
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    let _ = lib.records();
    drop(plugin);
    assert_eq!(drops(&seen), 1);
    let calls = seen.calls.lock().unwrap().clone();
    assert!(
        calls.contains(&kind::TERMINATE) && calls.contains(&kind::DESTROY),
        "the plugin was terminated and its objects destroyed before the value dropped: {calls:?}"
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
    let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    plugin.activate_default_buses().unwrap();
    let (plugin, _processor) = plugin.activate(capacities().0, capacities().1).unwrap();
    let _ = lib.records();
    drop(plugin);
    let calls = seen.calls.lock().unwrap().clone();
    let at = |k: u32| calls.iter().position(|c| *c == k).unwrap_or(usize::MAX);
    assert!(at(kind::SET_ACTIVE) < at(kind::TERMINATE), "{calls:?}");
    assert!(at(kind::TERMINATE) < at(kind::DESTROY), "{calls:?}");
    assert_eq!(drops(&seen), 1);
}

#[test]
fn close_drops_the_value_once_and_a_busy_close_keeps_it() {
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    plugin.activate_default_buses().unwrap();
    let (plugin, mut processor) = plugin.activate(capacities().0, capacities().1).unwrap();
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
fn a_plugin_a_refused_step_handed_back_drops_its_value_once() {
    // A refused setup_processing hands the plugin back, with its value.
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    lib.set_result(call::SETUP_PROCESSING, kResultFalse);
    let failed = plugin.setup_processing::<f32>(setup()).unwrap_err();
    assert_eq!(drops(&seen), 0);
    let plugin = failed.into_inner();
    assert_eq!(drops(&seen), 0);
    drop(plugin);
    assert_eq!(drops(&seen), 1);

    // A refused activation hands it back SetUp; dropping the failure drops the plugin.
    let (lib, mut plugin) = rig();
    let (value, seen) = witness(&lib);
    plugin.keep_until_destroyed(value).unwrap();
    let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    plugin.activate_default_buses().unwrap();
    lib.set_result(call::SET_ACTIVE, kResultFalse);
    let failed = plugin.activate(capacities().0, capacities().1).unwrap_err();
    assert_eq!(drops(&seen), 0, "the plugin was handed back with its value");
    drop(failed);
    assert_eq!(drops(&seen), 1);
}

#[test]
fn the_deferred_teardown_of_a_swapped_out_plugin_drops_the_value_once_after_destroy() {
    let lib = Arc::new(Lib::new());
    let mut first = make(&lib, GAIN_CLASS);
    let (value, seen) = witness(&lib);
    first.keep_until_destroyed(value).unwrap();
    let activate = |plugin: Plugin<Inactive>| {
        let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
        plugin.activate_default_buses().unwrap();
        plugin.activate(capacities().0, capacities().1).unwrap()
    };
    let (mut first, mut processor) = activate(first);
    let (second, _second_processor) = activate(make(&lib, INSTRUMENT_CLASS));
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
    assert_eq!(drops(&seen), 1, "still once, after everything is gone");
}

#[test]
fn the_raw_plugin_is_the_component_and_the_interfaces_are_faces_of_it() {
    let (lib, mut plugin) = rig();
    let component = InterfaceId::from_bytes(IComponent_iid.map(|b| b as u8));
    let processor = InterfaceId::from_bytes(IAudioProcessor_iid.map(|b| b as u8));
    // SAFETY: the pointer is compared, not called, while the plugin lives.
    let own = unsafe { plugin.raw_plugin() }.as_ptr() as usize;
    let queried = plugin
        .raw_component_interface(&component)
        .expect("an IComponent")
        .as_ptr() as usize;
    assert_eq!(own, queried, "the plugin's object is its IComponent");
    assert!(plugin.raw_component_interface(&processor).is_some());
    assert!(
        plugin
            .raw_component_interface(&InterfaceId::from_inline_uid(1, 2, 3, 4))
            .is_none(),
        "an interface the component does not offer is None"
    );
    drop(plugin);
    assert_eq!(
        lib.counts().instances_alive,
        0,
        "every reference was given back"
    );
}

#[test]
fn raw_create_instance_makes_an_object_and_names_what_it_refused() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let component = InterfaceId::from_bytes(IComponent_iid.map(|b| b as u8));
    {
        let raw = factory
            .raw_create_instance(&class(GAIN_CLASS), &component)
            .expect("an IComponent");
        assert!(!raw.as_ptr().is_null());
    }
    assert_eq!(
        lib.counts().instances_alive,
        0,
        "the reference was given back on drop"
    );
    let missing = factory
        .raw_create_instance(&class(UNKNOWN_CLASS), &component)
        .unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
    assert_eq!(call_of(&missing), "create an instance");
    let unoffered = factory
        .raw_create_instance(
            &class(GAIN_CLASS),
            &InterfaceId::from_inline_uid(1, 2, 3, 4),
        )
        .unwrap_err();
    assert_eq!(unoffered.kind(), ErrorKind::Unsupported);
    assert_eq!(call_of(&unoffered), "create an instance");
}

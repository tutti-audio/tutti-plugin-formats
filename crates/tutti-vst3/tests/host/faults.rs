//! A plugin that answers what no plugin should: each malformed answer is named, none crashes the host and
//! nothing the host built is left behind.

use tutti_units::Losses;
use tutti_vst3::ErrorKind;
use tutti_vst3::bus::{Direction, MediaType};
use tutti_vst3::events::EventCapacity;
use tutti_vst3::module::Module;
use tutti_vst3::param_changes::ChangeCapacity;
use tutti_vst3::process::{OutChanges, OutEvents};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, UNKNOWN_CLASS, fault, kind};

use crate::blocks::{self, Io, METER, Opts, Synth};
use crate::fixture::{
    Bare, FRAMES, Lib, call_of, capacities, class, host, make, make_with, marker, rig, setup,
};

#[test]
fn a_negative_class_count_is_malformed() {
    let lib = Lib::new();
    lib.set_fault(fault::NEGATIVE_COUNT);
    let module = lib.open();
    let factory = module.factory(marker());
    let error = factory.class_infos().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(call_of(&error), "read a class");
    assert_eq!(
        factory.class_info(&class(GAIN_CLASS)).unwrap_err().kind(),
        ErrorKind::Malformed
    );
}

#[test]
fn a_class_the_factory_counts_and_then_refuses_ends_the_list_there() {
    let lib = Lib::new();
    lib.set_fault(fault::LAST_CLASS_FALSE);
    let module = lib.open();
    let factory = module.factory(marker());
    let mut classes = factory.class_infos().unwrap();
    assert_eq!(classes.len(), 4);
    for _ in 0..3 {
        classes.next().unwrap().unwrap();
    }
    let error = classes.next().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(call_of(&error), "read a class");
    assert_eq!(classes.len(), 0, "the refused class was the last one");
    assert!(classes.next().is_none());
    assert!(classes.next().is_none(), "fused");
    assert!(factory.class_info(&class(GAIN_CLASS)).is_ok());
    assert_eq!(
        factory
            .class_info(&class(UNKNOWN_CLASS))
            .unwrap_err()
            .kind(),
        ErrorKind::Refused,
        "a scan that reaches the refused class fails"
    );
}

#[test]
fn a_class_name_that_is_not_text_is_malformed() {
    let lib = Lib::new();
    lib.set_fault(fault::CLASS_NAME_SURROGATE);
    let module = lib.open();
    let factory = module.factory(marker());
    let mut classes = factory.class_infos().unwrap();
    let error = classes.next().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert!(
        classes.all(|c| c.is_ok()),
        "the walk goes on past the malformed class"
    );
}

#[test]
fn a_class_the_path_breaks_is_the_one_malformed_item_and_the_others_are_ok() {
    let lib = Lib::tagged("bad-class-");
    let module = lib.open();
    let factory = module.factory(marker());
    let items: Vec<_> = factory.class_infos().unwrap().collect();
    // A malformed item is that item's Err and the walk goes on, so every class is read.
    assert_eq!(items.len(), 4);
    assert!(items[0].is_ok() && items[1].is_ok() && items[3].is_ok());
    assert_eq!(items[2].as_ref().unwrap_err().kind(), ErrorKind::Malformed);
    assert_eq!(
        items[2].as_ref().unwrap_err().reason(),
        "read a class: a class's cardinality is negative"
    );
    // The reason is the whole text `Display` prints: the call, a colon and what happened.
    let error = items[2].as_ref().unwrap_err();
    assert_eq!(error.to_string(), error.reason());
    let mut walk = factory.class_infos().unwrap();
    assert_eq!(walk.len(), 4);
    walk.by_ref().take(3).for_each(drop);
    assert_eq!(walk.len(), 1, "the length is what is left to read");
    assert!(walk.next().unwrap().is_ok());
    assert!(walk.next().is_none() && walk.next().is_none(), "fused");
    let plain = Lib::new();
    let module = plain.open();
    assert!(
        module
            .factory(marker())
            .class_infos()
            .unwrap()
            .all(|c| c.is_ok()),
        "every class is valid unless the path asks otherwise"
    );
}

#[test]
fn a_null_factory_is_malformed_and_the_module_is_exited() {
    let lib = Lib::new();
    lib.set_fault(fault::FACTORY_NULL);
    let error = Module::open(marker(), &lib.bundle).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(call_of(&error), "open the module");
    let counts = lib.counts();
    assert_eq!(counts.module_entry, 1);
    assert_eq!(counts.module_exit, 1, "what was entered is exited");
}

#[test]
fn a_failing_module_entry_refuses_the_open_and_is_not_exited() {
    let lib = Lib::new();
    lib.set_fault(fault::ENTRY_FAILS);
    let error = Module::open(marker(), &lib.bundle).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(call_of(&error), "open the module");
    let counts = lib.counts();
    assert_eq!((counts.module_entry, counts.module_exit), (1, 0));
    // The slot is free again: with the fault gone the same path opens.
    lib.set_fault(0);
    let module = lib.open();
    assert_eq!(lib.counts().module_entry, 2);
    drop(module);
}

#[test]
fn a_failing_module_exit_is_recorded_and_harmless() {
    let lib = Lib::new();
    lib.set_fault(fault::EXIT_FAILS);
    drop(lib.open());
    // The exit runs when the last holder drops on the OS's main thread, else at the next main-thread call
    // (a test thread is the second): opening again is that call.
    let again = lib.open();
    let exits = lib.of_kind(kind::MODULE_EXIT);
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].a, 0, "the plugin's exit said false");
    assert_eq!(again.factory(marker()).class_infos().unwrap().len(), 4);
}

/// Whether this OS's loader requires the module's entry and exit hooks (Linux and macOS: both; Windows:
/// `InitDll` and `ExitDll` are optional).
const HOOKS_MANDATORY: bool = !cfg!(windows);

#[test]
fn a_library_without_the_factory_symbol_is_incompatible() {
    let bare = Bare::new(true, true, false);
    let error = Module::open(marker(), &bare.bundle).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Incompatible);
    assert_eq!(call_of(&error), "open the module");
    assert_eq!(
        bare.hooks_run(),
        ["entry", "exit"],
        "the entry hook ran, and the exit hook ran when no factory followed"
    );
}

#[test]
fn a_library_without_a_hook_the_os_requires_is_incompatible_and_one_without_an_optional_hook_goes_on()
 {
    // The factory exists in each library and answers null: a library that passes the hook check is therefore
    // `Malformed` at the factory, one that fails it `Incompatible`, so the two outcomes tell the checks apart.
    for (entry, exit) in [(false, true), (true, false), (false, false)] {
        let bare = Bare::new(entry, exit, true);
        let error = Module::open(marker(), &bare.bundle).unwrap_err();
        assert_eq!(call_of(&error), "open the module");
        let expected = if HOOKS_MANDATORY {
            ErrorKind::Incompatible
        } else {
            ErrorKind::Malformed
        };
        assert_eq!(error.kind(), expected, "entry {entry}, exit {exit}");
    }
    let bare = Bare::new(true, true, true);
    assert_eq!(
        Module::open(marker(), &bare.bundle).unwrap_err().kind(),
        ErrorKind::Malformed,
        "both hooks present: the factory's null answer is what fails"
    );
}

#[test]
fn a_path_that_is_not_a_module_is_io_or_incompatible() {
    let lib = Lib::new();
    let missing = lib.dir.join("missing.vst3");
    assert_eq!(
        Module::open(marker(), &missing).unwrap_err().kind(),
        ErrorKind::Io
    );
    let text = lib.dir.join("not-a-library.bin");
    std::fs::write(&text, b"not a library").unwrap();
    assert_eq!(
        Module::open(marker(), &text).unwrap_err().kind(),
        ErrorKind::Io
    );
}

#[test]
fn a_negative_bus_count_is_malformed_and_ends_every_walk_of_the_buses() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    lib.set_fault(fault::BUS_COUNT_NEGATIVE);
    let error = plugin
        .buses(MediaType::Audio, Direction::Input)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(
        plugin
            .bus_info(MediaType::Audio, Direction::Input, 0)
            .unwrap_err()
            .kind(),
        ErrorKind::Malformed
    );
    let mut configured = plugin.configure::<f32>(setup()).unwrap();
    assert_eq!(
        configured.activate_default_buses().unwrap_err().kind(),
        ErrorKind::Malformed
    );
    let (events, changes) = capacities();
    let failed = configured.activate(events, changes).unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Malformed);
    assert_eq!(
        call_of(failed.error()),
        "read a bus",
        "the failing read names itself"
    );
    lib.set_fault(0);
    let (_plugin, _processor) = failed.into_inner().activate(events, changes).unwrap();
}

#[test]
fn a_bus_name_that_is_not_text_is_malformed_for_that_bus_only() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    lib.set_fault(fault::BUS_NAME_SURROGATE);
    let mut outputs = plugin.buses(MediaType::Audio, Direction::Output).unwrap();
    let error = outputs.next().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(call_of(&error), "read a bus");
    assert!(outputs.next().is_none());
    assert!(
        plugin
            .bus_info(MediaType::Audio, Direction::Input, 0)
            .is_ok()
    );
}

#[test]
fn a_bus_whose_channel_count_disagrees_with_its_arrangement_cannot_be_activated() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS).configure::<f32>(setup()).unwrap();
    lib.set_fault(fault::BUS_CHANNEL_DISAGREES);
    let (events, changes) = capacities();
    let failed = plugin.activate(events, changes).unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Malformed);
    assert_eq!(call_of(failed.error()), "read a bus");
    assert!(
        lib.of_kind(kind::SET_ACTIVE).is_empty(),
        "the plugin was never activated"
    );
}

#[test]
fn a_negative_parameter_count_fails_the_create() {
    let lib = Lib::new();
    lib.set_fault(fault::PARAM_COUNT_NEGATIVE);
    let module = lib.open();
    let error = module
        .factory(marker())
        .create_plugin(&class(GAIN_CLASS), &host(), None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(call_of(&error), "read a parameter");
    assert_eq!(lib.counts().instances_alive, 0, "what was built is gone");
    let terminated = lib.of_kind(kind::TERMINATE).len();
    assert_eq!(
        terminated, 2,
        "the component and the controller were terminated"
    );
}

#[test]
fn a_parameter_id_the_header_rules_out_is_that_items_problem_not_the_plugins() {
    let lib = Lib::new();
    lib.set_fault(fault::PARAM_ID_HIGH);
    let mut plugin = make(&lib, GAIN_CLASS);
    // The plugin is made and works; the reserved id takes no edit and the others do.
    let (answer, _) = lib.host_call(
        tutti_vst3_test_plugin::host_call::PERFORM_EDIT,
        0x8000_000B,
        0.5,
    );
    assert_ne!(answer, 0, "an id VST 3 reserves is refused");
    let (answer, _) = lib.host_call(
        tutti_vst3_test_plugin::host_call::PERFORM_EDIT,
        i64::from(crate::blocks::GAIN),
        0.5,
    );
    assert_eq!(answer, 0);
    assert_eq!(plugin.take_edits().count(), 1);
}

#[test]
fn a_query_that_answers_ok_with_nothing_is_no_interface() {
    let lib = Lib::new();
    lib.set_fault(fault::QUERY_NULL_OK);
    let plugin = make_with(&lib, INSTRUMENT_CLASS, &host());
    assert!(!plugin.has_controller());
}

fn bad_output_events(bit: u64, refused: u64) {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    rig.lib.set_fault(bit);
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 256));
    let mut data: Vec<f32> = Vec::new();
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &[],
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut data,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    assert_eq!(
        out_events.len(),
        0,
        "fault {bit:#x}: nothing the plugin added was kept"
    );
    assert_eq!(
        rig.processor.counts().events_lost,
        Losses::refused(refused),
        "fault {bit:#x}"
    );
    assert_eq!(out_events.lost(), Losses::default());
    let adds = rig.lib.of_kind(kind::PROCESS_OUT_EVENT);
    assert!(
        adds.iter()
            .all(|r| r.a == i64::from(tutti_vst3_sys::Steinberg::kResultFalse))
    );
}

#[test]
fn an_output_event_the_plugin_adds_wrongly_is_refused_to_the_plugin_and_counted() {
    bad_output_events(fault::OUT_EVENT_BAD_BUS, 1);
    bad_output_events(fault::OUT_EVENT_BAD_OFFSET, 1);
    bad_output_events(fault::OUT_EVENT_BAD_CHANNEL, 1);
    bad_output_events(fault::OUT_EVENT_SYSEX_NULL, 1);
    bad_output_events(fault::OUT_EVENT_TEXT_NULL, 2);
}

fn bad_output_points(bit: u64) {
    let mut rig = rig::<f32>(GAIN_CLASS);
    rig.lib.set_fault(bit);
    let mut io = Io::<f32>::new(FRAMES);
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            out_changes: Some(&mut out),
            ..Opts::default()
        },
    )
    .unwrap();
    drop(audio);
    let mut seen = Vec::new();
    for (id, points) in out.iter() {
        seen.push((id.get(), points.len()));
    }
    assert_eq!(
        seen,
        [(METER, 1)],
        "fault {bit:#x}: only the meter's good point is kept"
    );
    assert_eq!(
        rig.processor.counts().changes_lost,
        Losses::refused(1),
        "fault {bit:#x}"
    );
    assert_eq!(out.lost(), Losses::default());
}

#[test]
fn an_output_point_the_plugin_adds_wrongly_is_refused_to_the_plugin_and_counted() {
    bad_output_points(fault::OUT_PARAM_TOO_BIG);
    bad_output_points(fault::OUT_PARAM_NAN);
    bad_output_points(fault::OUT_PARAM_BAD_OFFSET);
}

#[test]
fn a_bad_field_in_an_output_event_is_refused_and_counted_and_the_good_event_after_it_is_kept() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    rig.lib.set_fault(fault::OUT_EVENT_BAD_FIELDS);
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 256));
    let mut data: Vec<f32> = Vec::new();
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &[],
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut data,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    // A chord root of 200, an invalid note-expression type id and a NaN tuning are refused; the note-on stays.
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(3));
    assert_eq!(out_events.len(), 1);
    assert_eq!(out_events.iter().count(), 1, "iteration never ends early");
}

#[test]
fn output_events_are_not_refused_for_the_order_of_their_ppq_positions() {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    rig.lib.set_fault(fault::OUT_EVENT_PPQ_BACKWARDS);
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 256));
    let mut data: Vec<f32> = Vec::new();
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &[],
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut data,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    assert_eq!(rig.processor.counts().events_lost, Losses::default());
    assert_eq!(out_events.len(), 2);
}

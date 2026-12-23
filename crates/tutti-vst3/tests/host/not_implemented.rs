//! The readings the headers leave open (design §12), one test each: what `kNotImplemented` means for a call
//! the SDK's own base classes answer it for, and where a call is allowed.

use tutti_vst3::{Direction, ErrorKind, IoMode, MediaType};
use tutti_vst3_sys::Steinberg::{kNotImplemented, kResultFalse, kResultOk};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, Record, call, fault, kind};

use crate::blocks::{self, Io, Opts, main_in};
use crate::fixture::{
    FRAMES, Lib, MAX_BLOCK, Rig, call_of, capacities, class, host, make, marker, rig, setup,
};

fn create(lib: &Lib, class_bytes: [u8; 16], mode: Option<IoMode>) -> Result<(), tutti_vst3::Error> {
    let module = lib.open();
    let factory = module.factory(marker());
    let (host, class) = (host(), class(class_bytes));
    let plugin = match mode {
        Some(mode) => factory.create_plugin_with_io_mode(&host, &class, mode),
        None => factory.create_plugin(&host, &class),
    }?;
    drop(plugin);
    Ok(())
}

fn first_seq(records: &[Record], kind: u32) -> f64 {
    records
        .iter()
        .find(|r| r.kind == kind)
        .unwrap_or_else(|| panic!("no record {kind}"))
        .x
}

#[test]
fn set_io_mode_is_sent_only_when_asked_and_not_implemented_is_success() {
    for (mode, raw) in [
        (IoMode::Simple, 0),
        (IoMode::Advanced, 1),
        (IoMode::OfflineProcessing, 2),
    ] {
        let lib = Lib::new();
        create(&lib, GAIN_CLASS, Some(mode)).unwrap();
        let sent: Vec<_> = lib.of_kind(kind::SET_IO_MODE).iter().map(|r| r.a).collect();
        assert_eq!(sent, [raw]);
    }
    let lib = Lib::new();
    create(&lib, GAIN_CLASS, None).unwrap();
    assert!(
        lib.of_kind(kind::SET_IO_MODE).is_empty(),
        "no mode, no call"
    );
    lib.set_result(call::SET_IO_MODE, kNotImplemented);
    create(&lib, GAIN_CLASS, Some(IoMode::Advanced)).unwrap();
    lib.set_result(call::SET_IO_MODE, kResultFalse);
    let error = create(&lib, GAIN_CLASS, Some(IoMode::Advanced)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(call_of(&error), "create the plugin");
    assert_eq!(
        lib.counts().instances_alive,
        0,
        "the objects of the failed create are gone"
    );
}

#[test]
fn the_controller_class_is_asked_after_the_io_mode_and_before_initialize() {
    let lib = Lib::new();
    create(&lib, GAIN_CLASS, Some(IoMode::Advanced)).unwrap();
    let records = lib.records();
    let io = first_seq(&records, kind::SET_IO_MODE);
    let class = first_seq(&records, kind::GET_CONTROLLER_CLASS_ID);
    let init = first_seq(&records, kind::INITIALIZE);
    assert!(io < class && class < init, "{io} < {class} < {init}");
}

#[test]
fn the_controller_class_is_asked_before_initialize_and_not_implemented_means_no_separate_one() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    let records = lib.records();
    assert!(
        first_seq(&records, kind::GET_CONTROLLER_CLASS_ID) < first_seq(&records, kind::INITIALIZE),
        "getControllerClassId precedes initialize"
    );
    assert!(plugin.has_controller());
    drop(plugin);
    let lib = Lib::new();
    let plugin = make(&lib, INSTRUMENT_CLASS);
    let records = lib.records();
    let asked: Vec<_> = records
        .iter()
        .filter(|r| r.kind == kind::GET_CONTROLLER_CLASS_ID)
        .collect();
    assert_eq!(asked.len(), 2, "asked again once initialized");
    assert!(asked.iter().all(|r| r.b == i64::from(kNotImplemented)));
    assert!(asked[0].x < first_seq(&records, kind::INITIALIZE));
    assert!(asked[1].x > first_seq(&records, kind::INITIALIZE));
    assert!(
        records
            .iter()
            .filter(|r| r.kind == kind::INITIALIZE)
            .count()
            == 1,
        "one object, initialized once"
    );
    assert!(
        plugin.has_controller(),
        "the single component is its own controller"
    );
}

#[test]
fn a_single_component_found_through_a_null_answer_is_not_a_controller() {
    let lib = Lib::new();
    lib.set_fault(fault::QUERY_NULL_OK);
    let plugin = make(&lib, INSTRUMENT_CLASS);
    assert!(
        !plugin.has_controller(),
        "kResultOk with a null pointer is no interface"
    );
    // It is a plugin all the same.
    let plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    let (input, output) = capacities();
    let (plugin, _processor) = plugin.activate(input, output).unwrap();
    drop(plugin);
    assert_eq!(lib.counts().instances_alive, 0);
}

#[test]
fn buses_are_asked_and_activated_before_setup_processing() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS);
    assert_eq!(
        plugin
            .buses(MediaType::Audio, Direction::Input)
            .unwrap()
            .len(),
        2
    );
    assert!(
        plugin
            .bus_info(MediaType::Audio, Direction::Output, 0)
            .is_ok()
    );
    for active in [true, false, true] {
        if active {
            plugin.activate_bus(MediaType::Audio, Direction::Input, 0)
        } else {
            plugin.deactivate_bus(MediaType::Audio, Direction::Input, 0)
        }
        .unwrap();
    }
    let records = lib.records();
    assert_eq!(
        records
            .iter()
            .filter(|r| r.kind == kind::ACTIVATE_BUS)
            .count(),
        3
    );
    assert!(records.iter().all(|r| r.kind != kind::SETUP_PROCESSING));
    assert!(records.iter().all(|r| r.kind != kind::ILLEGAL));
}

#[test]
fn bus_queries_are_allowed_once_set_up_and_after_activation() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    assert_eq!(
        plugin
            .buses(MediaType::Audio, Direction::Output)
            .unwrap()
            .len(),
        1
    );
    let rig = rig::<f32>(GAIN_CLASS);
    assert_eq!(
        rig.plugin.bus_layout().audio(Direction::Output).len(),
        1,
        "the layout read at activation"
    );
    assert!(rig.lib.of_kind(kind::ILLEGAL).is_empty());
    assert!(lib.of_kind(kind::ILLEGAL).is_empty());
}

#[test]
fn a_restart_is_stop_deactivate_setup_activate_start_in_that_order() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();
    }
    let _ = lib.records();
    let plugin = plugin.deactivate().expect("deactivate").plugin;
    let plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    let (input, output) = capacities();
    let (mut plugin, mut processor) = plugin.activate(input, output).unwrap();
    plugin
        .enter_on_main_thread(&mut processor)
        .unwrap()
        .0
        .start_processing()
        .unwrap();
    let steps: Vec<(u32, i64)> = lib
        .records()
        .iter()
        .filter(|r| {
            r.kind == kind::SET_PROCESSING
                || r.kind == kind::SET_ACTIVE
                || r.kind == kind::SETUP_PROCESSING
        })
        .map(|r| {
            (
                r.kind,
                if r.kind == kind::SETUP_PROCESSING {
                    0
                } else {
                    r.a
                },
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            (kind::SET_PROCESSING, 0),
            (kind::SET_ACTIVE, 0),
            (kind::SETUP_PROCESSING, 0),
            (kind::SET_ACTIVE, 1),
            (kind::SET_PROCESSING, 1),
        ]
    );
    drop(plugin);
}

#[test]
fn set_processing_not_implemented_counts_as_done() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    lib.set_result(call::SET_PROCESSING, kNotImplemented);
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    audio.start_processing().unwrap();
    assert!(audio.is_processing());
    audio.stop_processing().unwrap();
    assert!(!audio.is_processing());
}

#[test]
fn a_process_call_may_come_from_another_thread_than_set_processing() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();
    }
    let thread = std::thread::spawn(move || {
        let mut processor = processor;
        let mut io = Io::<f32>::new(FRAMES);
        {
            let mut audio = processor.enter().unwrap();
            blocks::plain(&mut audio, &mut io).unwrap();
        }
        (processor, io)
    });
    let (mut processor, io) = thread.join().unwrap();
    assert_eq!(io.out(0, 3), main_in(0, 3));
    let records = lib.records();
    let start = records
        .iter()
        .find(|r| r.kind == kind::SET_PROCESSING)
        .unwrap();
    let process = records.iter().find(|r| r.kind == kind::PROCESS).unwrap();
    assert_ne!(start.thread, process.thread, "two threads");
    assert_eq!(
        start.thread,
        lib.current_thread(),
        "setProcessing ran on this thread"
    );
    assert!(records.iter().all(|r| r.kind != kind::ILLEGAL));
    plugin
        .enter_on_main_thread(&mut processor)
        .unwrap()
        .0
        .stop_processing()
        .unwrap();
}

#[test]
fn a_block_may_have_no_frames_or_the_largest_the_setup_allows() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    let mut empty = Io::<f32>::new(0);
    blocks::plain(&mut audio, &mut empty).unwrap();
    let mut full = Io::<f32>::new(MAX_BLOCK);
    blocks::plain(&mut audio, &mut full).unwrap();
    assert_eq!(full.out(1, MAX_BLOCK - 1), main_in(1, MAX_BLOCK - 1));
    drop(audio);
    let sizes: Vec<_> = rig.lib.of_kind(kind::PROCESS).iter().map(|r| r.a).collect();
    assert_eq!(sizes, [0, MAX_BLOCK as i64]);
}

#[test]
fn output_silence_flags_are_zero_when_the_plugin_is_called() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(FRAMES);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    // The first block ends flagged silent: the next block must not hand that flag back in.
    let silent = blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            main_silence: tutti_vst3::SilenceFlags::first_n(2),
            ..Opts::default()
        },
    )
    .unwrap();
    assert_eq!(silent.bits(), 0b11);
    let _ = rig.lib.records();
    blocks::plain(&mut audio, &mut io).unwrap();
    drop(audio);
    let outputs: Vec<_> = rig
        .lib
        .of_kind(kind::PROCESS_BUS)
        .into_iter()
        .filter(|r| r.a & 0xFF == 1)
        .collect();
    assert_eq!(outputs.len(), 1);
    assert_eq!(
        outputs[0].c, 0,
        "the host cleared the output flags before the call"
    );
}

#[test]
fn a_controller_class_the_plugin_names_only_after_initialize_is_still_a_separate_controller() {
    let lib = Lib::new();
    lib.set_fault(fault::CONTROLLER_CLASS_AFTER_INIT);
    let plugin = make(&lib, GAIN_CLASS);
    let records = lib.records();
    let asked: Vec<_> = records
        .iter()
        .filter(|r| r.kind == kind::GET_CONTROLLER_CLASS_ID)
        .collect();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].b, i64::from(kNotImplemented));
    assert_eq!(asked[1].b, i64::from(kResultOk));
    assert!(plugin.has_controller());
    assert_eq!(
        records.iter().filter(|r| r.kind == kind::CONNECT).count(),
        2,
        "the two halves are connected"
    );
    crate::lifecycle::assert_no_illegal(&records);
}

#[test]
fn a_controller_class_the_plugin_names_before_initialize_is_asked_once() {
    let lib = Lib::new();
    let _plugin = make(&lib, GAIN_CLASS);
    let records = lib.records();
    assert_eq!(
        records
            .iter()
            .filter(|r| r.kind == kind::GET_CONTROLLER_CLASS_ID)
            .count(),
        1
    );
}

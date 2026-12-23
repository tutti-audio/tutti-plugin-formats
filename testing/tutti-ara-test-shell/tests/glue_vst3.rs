//! `tutti_ara::vst3` against the VST 3 shell: the ARA classes, the factory that keeps its module alive, the bind
//! and the role views, with the C99 plug-in behind it logging what the binding sent.

mod support;

use std::path::PathBuf;

use tutti_ara::tutti_units::{SampleRate, Samples};
use tutti_ara::tutti_vst3::{Host, Inactive, Module, Plugin, ProcessSetup, SetUp};
use tutti_ara::vst3::{
    AraClass, EntryPoint, bind, entry_point, factories, factory, playback_renderer,
};
use tutti_ara::{
    DocumentController, ErrorKind, ExtensionInstance, HostServices, Initialized, Roles,
};
use tutti_buffers::MaxBlock;

use support::*;

const BUNDLE: &str = "AraShell";

/// The shell in a bundle of its own, loaded a second time for the doors.
struct Rig {
    _scratch: Scratch,
    bundle: PathBuf,
    doors: Doors,
}

fn binary_in(bundle: &std::path::Path) -> PathBuf {
    let contents = bundle.join("Contents");
    if cfg!(target_os = "macos") {
        contents.join("MacOS").join(BUNDLE)
    } else if cfg!(windows) {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64-win"
        } else {
            "x86_64-win"
        };
        contents.join(arch).join(format!("{BUNDLE}.vst3"))
    } else {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64-linux"
        } else {
            "x86_64-linux"
        };
        contents.join(arch).join(format!("{BUNDLE}.so"))
    }
}

impl Rig {
    fn new() -> Rig {
        let scratch = Scratch::new("vst3");
        let bundle = scratch.0.join(format!("{BUNDLE}.vst3"));
        let binary = binary_in(&bundle);
        std::fs::create_dir_all(binary.parent().expect("a directory")).expect("a bundle directory");
        #[cfg(target_os = "macos")]
        std::fs::write(
            bundle.join("Contents").join("Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
                 <key>CFBundleExecutable</key><string>{BUNDLE}</string>\n\
                 <key>CFBundleIdentifier</key><string>invalid.tutti.ara-shell</string>\n\
                 <key>CFBundlePackageType</key><string>BNDL</string>\n</dict></plist>\n"
            ),
        )
        .expect("an Info.plist");
        std::fs::copy(built_library(), &binary).expect("copy the shell");
        let doors = Doors::open(&binary);
        Rig {
            _scratch: scratch,
            bundle,
            doors,
        }
    }

    fn module(&self) -> Module {
        Module::open(main(), &self.bundle).expect("open the bundle")
    }

    fn class(&self, module: &Module) -> AraClass {
        factories(module, main())
            .expect("the classes")
            .classes()
            .last()
            .cloned()
            .expect("an ARA class")
    }

    fn plugin(&self, module: &Module, class: &AraClass) -> Plugin<Inactive> {
        let host = Host::new(main(), "ara-glue-tests").expect("a host");
        module
            .factory(main())
            .create_plugin(&class.audio_class(), &host, None)
            .expect("a plug-in")
    }

    fn init(&self, module: &Module) -> Initialized {
        initialize(
            &factories(module, main())
                .unwrap()
                .for_class(main(), &self.class(module))
                .expect("the factory"),
        )
    }
}

fn controller_with_model(init: &Initialized) -> DocumentController {
    let mut controller = controller(init, HostServices::builder(NoAudio).build());
    build_model(&mut controller);
    controller
}

#[test]
fn the_ara_classes_pair_the_main_factory_class_with_the_audio_class_of_its_name() {
    let rig = Rig::new();
    let module = rig.module();
    let list = factories(&module, main()).unwrap();
    let classes = list.classes();
    assert_eq!(classes.len(), 1);
    assert_eq!(classes[0].name(), "Test Plug-In");
    assert_ne!(classes[0].main_class(), classes[0].audio_class());
    let factory = factories(&module, main())
        .unwrap()
        .for_class(main(), &classes[0])
        .unwrap();
    assert_eq!(factory.info().factory_id(), FACTORY_ID);
    assert_eq!(factory.info().companion(), tutti_ara::Companion::Vst3);
}

#[test]
fn an_audio_class_of_another_name_is_no_pair() {
    let rig = Rig::new();
    rig.doors.set(b"ara_shell_set_vst3_mode\0", 2);
    let module = rig.module();
    assert!(factories(&module, main()).unwrap().is_empty());
}

#[test]
fn a_factory_keeps_the_module_alive_and_releases_its_object_first() {
    let rig = Rig::new();
    let module = rig.module();
    let init = rig.init(&module);
    let controller = controller_with_model(&init);
    rig.doors.clear_log();
    drop(module);
    let notes = |doors: &Doors| doors.lines("note");
    assert!(
        notes(&rig.doors).is_empty(),
        "the module is held by what was made from it: {:?}",
        rig.doors.log()
    );
    assert_eq!(controller.close(main()).map(|_| ()).map_err(|_| ()), Ok(()));
    assert!(
        notes(&rig.doors).is_empty(),
        "the initialization still holds the factory"
    );
    // The initialization is the last holder of the factory: it releases the main factory object, then the
    // module's last holder goes and the module exits.
    assert!(init.close(main()).is_ok());
    assert_eq!(
        notes(&rig.doors),
        ["note vst3 main factory released", "note vst3 module exit"]
    );
}

fn block_capacity() -> tutti_vst3::BlockCapacity {
    tutti_vst3::BlockCapacity::new(
        tutti_vst3::EventCapacity::new(4, 0),
        tutti_vst3::ChangeCapacity::new(4, 4),
    )
}

fn setup() -> ProcessSetup {
    ProcessSetup::new(
        MaxBlock::new(Samples::new(64)).unwrap(),
        SampleRate::new(48_000.0).unwrap(),
    )
}

#[test]
fn a_loaded_plug_in_gives_its_classs_factory_in_every_state() {
    let rig = Rig::new();
    let module = rig.module();
    let plugin = rig.plugin(&module, &rig.class(&module));
    let found = |factory: Option<tutti_ara::Factory>| {
        let factory = factory.expect("the class has an ARA pair");
        assert_eq!(factory.info().factory_id(), FACTORY_ID);
        assert_eq!(factory.info().companion(), tutti_ara::Companion::Vst3);
    };
    found(factory(main(), &plugin).unwrap());
    let plugin = plugin
        .setup_processing::<f32>(setup())
        .unwrap_or_else(|failed| panic!("setup_processing: {}", failed.error()));
    found(factory(main(), &plugin).unwrap());
    let (plugin, _processor) = plugin
        .activate(block_capacity(), tutti_vst3::BlockCapacity::default())
        .expect("activate");
    found(factory(main(), &plugin).unwrap());
}

#[test]
fn a_class_with_no_ara_pair_has_no_factory() {
    // 2: the main factory class pairs with no audio class. 4: a second audio class, beside the pair.
    for mode in [2, 4] {
        let rig = Rig::new();
        rig.doors.set(b"ara_shell_set_vst3_mode\0", mode);
        let module = rig.module();
        let host = Host::new(main(), "ara-glue-tests").expect("a host");
        let listed = module.factory(main());
        let last = listed
            .class_infos()
            .expect("the classes")
            .filter_map(Result::ok)
            .filter(|class| class.category == tutti_vst3::Category::AudioEffect)
            .last()
            .expect("an audio class");
        let plugin = listed
            .create_plugin(&last.id, &host, None)
            .expect("a plug-in");
        assert!(factory(main(), &plugin).unwrap().is_none(), "mode {mode}");
    }
}

#[test]
fn a_plug_ins_factory_keeps_the_module_loaded_after_the_plug_in() {
    let rig = Rig::new();
    let module = rig.module();
    let plugin = rig.plugin(&module, &rig.class(&module));
    let found = factory(main(), &plugin)
        .unwrap()
        .expect("the class has an ARA pair");
    rig.doors.clear_log();
    drop((plugin, module));
    let exited = || {
        rig.doors
            .lines("note")
            .contains(&"note vst3 module exit".to_owned())
    };
    assert!(!exited(), "{:?}", rig.doors.log());
    let init = initialize(&found);
    controller_with_model(&init).close(main()).expect("close");
    drop((init, found));
    assert!(exited(), "{:?}", rig.doors.log());
}

#[test]
fn a_kept_value_is_refused_for_the_other_formats_plug_in_of_the_same_instance_id() {
    let rig = Rig::new();
    // The CLAP plug-in comes from a copy of the shell of its own: the ARA factory of one image would be
    // initialized once for both formats.
    let copy = rig
        ._scratch
        .0
        .join(built_library().file_name().expect("a file name"));
    std::fs::copy(built_library(), &copy).expect("copy the shell");
    let _clap_doors = Doors::open(&copy);
    let entry = tutti_clap::Entry::open(&copy).expect("open the entry");
    let clap_host = tutti_clap::Host::new(main(), "tests", "0.0.1").expect("a host");
    let clap_plugin = || {
        entry
            .plugin_factory()
            .expect("a plugin factory")
            .create_plugin(&clap_host, "org.example.ara-test.clap", None)
            .expect("create the plugin")
    };
    let module = rig.module();
    let class = rig.class(&module);

    // Each format crate numbers its own instances: make the younger count catch up.
    let mut clap = clap_plugin();
    let mut vst = rig.plugin(&module, &class);
    while clap.id().get() < vst.id().get() {
        clap = clap_plugin();
    }
    while vst.id().get() < clap.id().get() {
        vst = rig.plugin(&module, &class);
    }
    assert_eq!(clap.id().get(), vst.id().get());

    let clap_init = initialize(
        &tutti_ara::clap::factory(&clap)
            .unwrap()
            .expect("the shell has ARA"),
    );
    let vst_init = rig.init(&module);
    let clap_controller = controller_with_model(&clap_init);
    let vst_controller = controller_with_model(&vst_init);
    let roles = Roles::PLAYBACK_RENDERER;
    let mut clap_bound =
        tutti_ara::clap::bind(&mut clap, &clap_controller, Roles::all(), roles).expect("bind");
    let mut vst_bound = bind(&mut vst, &vst_controller, Roles::all(), roles).expect("bind");
    assert_eq!(entry_point(&clap_bound), None);
    assert_eq!(entry_point(&vst_bound), Some(EntryPoint::WithRoles));

    let refused = |error: tutti_ara::Error| assert_eq!(error.kind(), ErrorKind::InvalidInput);
    refused(tutti_ara::clap::playback_renderer(&mut vst_bound, &mut clap).unwrap_err());
    refused(playback_renderer(&mut clap_bound, &mut vst).unwrap_err());
    tutti_ara::clap::playback_renderer(&mut clap_bound, &mut clap).expect("its own plug-in");
    playback_renderer(&mut vst_bound, &mut vst).expect("its own plug-in");

    let mut vst = vst
        .setup_processing::<f32>(setup())
        .unwrap_or_else(|failed| panic!("setup_processing: {}", failed.error()));
    refused(playback_renderer(&mut clap_bound, &mut vst).unwrap_err());
    playback_renderer(&mut vst_bound, &mut vst).expect("its own plug-in");
}

#[test]
fn a_bind_through_entry_point_2_sends_the_roles_and_pins_the_controller_until_the_plug_in_is_gone()
{
    let rig = Rig::new();
    let module = rig.module();
    let class = rig.class(&module);
    let init = initialize(
        &factories(&module, main())
            .unwrap()
            .for_class(main(), &class)
            .unwrap(),
    );
    let controller = controller_with_model(&init);
    let mut plugin = rig.plugin(&module, &class);
    rig.doors.clear_log();
    let assigned = Roles::PLAYBACK_RENDERER | Roles::EDITOR_RENDERER;
    let bound = bind(&mut plugin, &controller, Roles::all(), assigned).expect("bind");
    assert_eq!(bound.assigned(), assigned);
    assert_eq!(entry_point(&bound), Some(EntryPoint::WithRoles));
    let log = rig.doors.lines("bind");
    assert_eq!(
        (field(&log[0], "known"), field(&log[0], "assigned")),
        ("7".into(), "3".into())
    );
    let busy = controller.close(main()).unwrap_err();
    assert_eq!(busy.error().kind(), ErrorKind::Busy);
    let controller = busy.into_inner();
    rig.doors.clear_log();
    drop(bound);
    drop(plugin);
    let before = rig.doors.log();
    assert!(
        before.contains(&"note vst3 plugin destroyed".to_owned()),
        "{before:?}"
    );
    controller
        .close(main())
        .expect("the plug-in released the controller");
    let order = rig.doors.log();
    let destroyed = order
        .iter()
        .position(|l| l == "note vst3 plugin destroyed")
        .unwrap();
    let controller_destroyed = order
        .iter()
        .position(|l| l.starts_with("destroyDocumentController"))
        .unwrap();
    assert!(destroyed < controller_destroyed, "{order:?}");
}

#[test]
fn a_component_with_only_the_deprecated_entry_point_gets_all_three_roles() {
    let rig = Rig::new();
    rig.doors.set(b"ara_shell_set_vst3_mode\0", 1);
    let module = rig.module();
    let class = rig.class(&module);
    let init = initialize(
        &factories(&module, main())
            .unwrap()
            .for_class(main(), &class)
            .unwrap(),
    );
    let controller = controller_with_model(&init);
    let mut plugin = rig.plugin(&module, &class);
    rig.doors.clear_log();
    let bound = bind(
        &mut plugin,
        &controller,
        Roles::PLAYBACK_RENDERER,
        Roles::PLAYBACK_RENDERER,
    )
    .expect("bind");
    let log = rig.doors.lines("bind");
    assert_eq!(
        (field(&log[0], "known"), field(&log[0], "assigned")),
        ("0".into(), "0".into())
    );
    assert_eq!(
        bound.assigned(),
        Roles::all(),
        "\"all ARA 1.x hosts use all three roles\""
    );
    assert_eq!(entry_point(&bound), Some(EntryPoint::Deprecated));
}

#[test]
fn a_component_without_an_ara_entry_point_is_unsupported_and_not_called() {
    let rig = Rig::new();
    rig.doors.set(b"ara_shell_set_vst3_mode\0", 3);
    let module = rig.module();
    let class = rig.class(&module);
    let init = initialize(
        &factories(&module, main())
            .unwrap()
            .for_class(main(), &class)
            .unwrap(),
    );
    let controller = controller_with_model(&init);
    let mut plugin = rig.plugin(&module, &class);
    let error = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    assert!(rig.doors.lines("bind").is_empty());
    controller.close(main()).expect("nothing is held");
}

#[test]
fn a_second_bind_is_refused_and_the_plug_in_is_not_called_again() {
    let rig = Rig::new();
    let module = rig.module();
    let class = rig.class(&module);
    let init = initialize(
        &factories(&module, main())
            .unwrap()
            .for_class(main(), &class)
            .unwrap(),
    );
    let controller = controller_with_model(&init);
    let mut plugin = rig.plugin(&module, &class);
    let bound = bind(&mut plugin, &controller, Roles::all(), Roles::all()).expect("bind");
    let again = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(again.kind(), ErrorKind::InvalidInput);
    assert_eq!(rig.doors.lines("bind").len(), 1);
    drop((bound, plugin));
}

#[test]
fn an_answer_the_header_forbids_is_refused_and_gives_the_controller_back() {
    for (mode, kind) in [(1, ErrorKind::Refused), (3, ErrorKind::Malformed)] {
        let rig = Rig::new();
        let module = rig.module();
        let class = rig.class(&module);
        let init = initialize(
            &factories(&module, main())
                .unwrap()
                .for_class(main(), &class)
                .unwrap(),
        );
        let controller = controller_with_model(&init);
        let mut plugin = rig.plugin(&module, &class);
        rig.doors.set_bind_mode(mode);
        let error = bind(
            &mut plugin,
            &controller,
            Roles::all(),
            Roles::PLAYBACK_RENDERER,
        )
        .unwrap_err();
        assert_eq!(error.kind(), kind, "mode {mode}: {error}");
        controller
            .close(main())
            .unwrap_or_else(|_| panic!("mode {mode}: the failed bind holds the controller"));
    }
}

fn bound(
    rig: &Rig,
    module: &Module,
    init: &Initialized,
    roles: Roles,
) -> (DocumentController, Plugin<Inactive>, ExtensionInstance) {
    let controller = controller_with_model(init);
    let mut plugin = rig.plugin(module, &rig.class(module));
    let bound = bind(&mut plugin, &controller, Roles::all(), roles).expect("bind");
    (controller, plugin, bound)
}

#[test]
fn a_playback_renderer_over_a_plug_in_that_is_not_active_adds_and_removes_regions() {
    let rig = Rig::new();
    let module = rig.module();
    let init = rig.init(&module);
    let (mut controller, mut plugin, mut bound) =
        bound(&rig, &module, &init, Roles::PLAYBACK_RENDERER);
    rig.doors.clear_log();
    {
        let mut view = playback_renderer(&mut bound, &mut plugin).expect("the view");
        view.add_region(REGION).unwrap();
        let line = &rig.doors.lines("playbackRenderer.addPlaybackRegion")[0];
        assert_eq!(field(line, "region"), region_ref(0));
        assert_eq!(
            controller
                .edit()
                .unwrap()
                .destroy_playback_region(REGION)
                .unwrap_err()
                .kind(),
            ErrorKind::Busy
        );
        view.remove_region(REGION).unwrap();
    }
    // The same plug-in once set up: the view over the other state.
    let plugin = plugin
        .setup_processing::<f32>(ProcessSetup::new(
            MaxBlock::new(Samples::new(64)).unwrap(),
            SampleRate::new(48_000.0).unwrap(),
        ))
        .unwrap_or_else(|failed| panic!("setup_processing: {}", failed.error()));
    let mut plugin: Plugin<SetUp> = plugin;
    let mut view = playback_renderer(&mut bound, &mut plugin).expect("the view");
    view.add_region(SECOND_REGION).unwrap();
    assert_eq!(
        rig.doors.lines("playbackRenderer.addPlaybackRegion").len(),
        2
    );
    drop((bound, plugin));
}

#[test]
fn a_factory_dropped_off_the_main_thread_leaks_its_object_and_never_releases_it_there() {
    let rig = Rig::new();
    let module = rig.module();
    let class = rig.class(&module);
    let factory = factories(&module, main())
        .unwrap()
        .for_class(main(), &class)
        .expect("the factory");
    rig.doors.clear_log();
    std::thread::spawn(move || drop(factory))
        .join()
        .expect("the drop does not panic");
    assert!(
        rig.doors.lines("note").is_empty(),
        "the main factory object is released on the main thread only: {:?}",
        rig.doors.log()
    );
    // On the main thread the same drop releases it first.
    let factory = factories(&module, main())
        .unwrap()
        .for_class(main(), &class)
        .expect("the factory");
    drop(factory);
    assert_eq!(rig.doors.lines("note"), ["note vst3 main factory released"]);
}

#[test]
fn a_callback_from_inside_a_process_call_is_a_render_thread_call_without_the_app_entering_a_scope()
{
    let rig = Rig::new();
    let module = rig.module();
    let init = rig.init(&module);
    let mut controller = controller(
        &init,
        HostServices::builder(NoAudio).with_model_updates().build(),
    );
    build_model(&mut controller);
    let mut plugin = rig.plugin(&module, &rig.class(&module));
    let _bound = bind(
        &mut plugin,
        &controller,
        Roles::all(),
        Roles::PLAYBACK_RENDERER,
    )
    .expect("bind");
    let plugin = plugin
        .setup_processing::<f32>(ProcessSetup::new(
            MaxBlock::new(Samples::new(64)).unwrap(),
            SampleRate::new(48_000.0).unwrap(),
        ))
        .unwrap_or_else(|failed| panic!("setup_processing: {}", failed.error()));
    let plugin: Plugin<SetUp> = plugin;
    let (mut plugin, mut processor) = plugin
        .activate(
            tutti_vst3::BlockCapacity::new(
                tutti_vst3::EventCapacity::new(4, 0),
                tutti_vst3::ChangeCapacity::new(4, 4),
            ),
            tutti_vst3::BlockCapacity::default(),
        )
        .expect("activate");
    let block = |audio: &mut tutti_vst3::AudioThread<'_>| {
        audio.start_processing().expect("start");
        audio
            .start_processing()
            .unwrap()
            .process(tutti_vst3::Process::<f32>::new(Samples::new(64)))
            .expect("process");
        audio.stop_processing().expect("stop");
    };
    // The plug-in's notification from the main thread, outside any call, is accepted.
    rig.doors.notify_document_data();
    assert_eq!(controller.counts().wrong_thread_calls, 0);
    rig.doors.set_process_notifies(true);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert!(!tutti_rt_scope::RealtimeScope::is_inside());
                block(&mut processor.enter().expect("the audio thread"));
            })
            .join()
            .unwrap();
    });
    assert_eq!(
        controller.counts().wrong_thread_calls,
        1,
        "the notification from process was refused as a render thread's"
    );
    block(&mut plugin.enter_on_main_thread(&mut processor).unwrap().0);
    assert_eq!(controller.counts().wrong_thread_calls, 2);
    rig.doors.notify_document_data();
    assert_eq!(
        controller.counts().wrong_thread_calls,
        2,
        "a main-thread call is not marked"
    );
}

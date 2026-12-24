#[path = "../support/mod.rs"]
mod support;

use std::sync::mpsc;
use std::time::Duration;

use libtest_mimic::Trial;
use tutti_ara::au::{bind, factory, playback_renderer};
use tutti_ara::tutti_au::tutti_rt_main_thread::MainThreadMarker;
use tutti_ara::tutti_au::{
    AudioBufferMut, Component, ComponentId, FourCc, Host, Inactive, Plugin, Process,
};
use tutti_ara::tutti_units::{Frame, SampleRate, Samples};
use tutti_ara::{
    Companion, DocumentController, ErrorKind, ExtensionInstance, HostServices, Initialized, Roles,
};
use tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};

use support::*;

pub(crate) fn trials() -> Vec<Trial> {
    let trial = |(name, test): (&'static str, fn())| {
        Trial::test(name, move || {
            test();
            Ok(())
        })
    };
    [
        (
            "a_dropped_unit_refers_to_no_region_or_sequence",
            a_dropped_unit_refers_to_no_region_or_sequence as fn(),
        ),
        (
            "a_unit_gives_its_factory_in_every_state",
            a_unit_gives_its_factory_in_every_state as fn(),
        ),
        (
            "a_unit_without_ara_has_no_factory",
            a_unit_without_ara_has_no_factory as fn(),
        ),
        (
            "a_null_factory_is_malformed",
            a_null_factory_is_malformed as fn(),
        ),
        (
            "a_bind_sends_the_roles_and_pins_the_controller_while_the_unit_is_used",
            a_bind_sends_the_roles_and_pins_the_controller_while_the_unit_is_used as fn(),
        ),
        (
            "a_unit_with_only_the_deprecated_bind_gets_all_three_roles",
            a_unit_with_only_the_deprecated_bind_gets_all_three_roles as fn(),
        ),
        (
            "a_bind_that_cannot_be_is_refused_before_the_unit_is_asked",
            a_bind_that_cannot_be_is_refused_before_the_unit_is_asked as fn(),
        ),
        (
            "a_unit_that_was_activated_is_not_bound",
            a_unit_that_was_activated_is_not_bound as fn(),
        ),
        (
            "an_answer_the_header_forbids_is_refused_and_gives_the_controller_back",
            an_answer_the_header_forbids_is_refused_and_gives_the_controller_back as fn(),
        ),
        (
            "a_playback_renderer_adds_and_removes_the_regions_of_its_own_unit",
            a_playback_renderer_adds_and_removes_the_regions_of_its_own_unit as fn(),
        ),
        (
            "a_callback_from_inside_a_render_is_a_render_threads",
            a_callback_from_inside_a_render_is_a_render_threads as fn(),
        ),
    ]
    .map(trial)
    .into()
}

/// The shell in a file of its own, registered with the system in this process.
struct Rig {
    _scratch: Scratch,
    doors: Doors,
}

impl Rig {
    fn new() -> Rig {
        let scratch = Scratch::new("au");
        let path = scratch.0.join("ara_shell.dylib");
        std::fs::copy(built_library(), &path).expect("copy the shell");
        let doors = Doors::open(&path);
        doors.call(b"ara_shell_register_au\0");
        Rig {
            _scratch: scratch,
            doors,
        }
    }

    fn set_mode(&self, mode: i32) {
        self.doors.set(b"ara_shell_set_au_mode\0", mode);
    }

    fn plugin(&self) -> Plugin<Inactive> {
        instantiate(*b"aumf", *b"araT", *b"tuTT")
    }

    fn init(&self) -> Initialized {
        initialize(&factory(&self.plugin()).unwrap().expect("the shell has ARA"))
    }
}

fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("the tests run on the main thread")
}

fn instantiate(kind: [u8; 4], subtype: [u8; 4], manufacturer: [u8; 4]) -> Plugin<Inactive> {
    let component = Component::find(ComponentId {
        kind: FourCc::new(kind),
        subtype: FourCc::new(subtype),
        manufacturer: FourCc::new(manufacturer),
    })
    .expect("the unit is registered");
    let (wake, woken) = mpsc::channel();
    let host = Host::new(main_thread()).with_notify(move |_| {
        let _ = wake.send(());
    });
    let mut instantiation = component.instantiate(&host);
    woken
        .recv_timeout(Duration::from_secs(20))
        .expect("the system answers");
    instantiation
        .try_take()
        .expect("an answer after the wake")
        .expect("a unit")
}

fn controller_with_model(init: &Initialized) -> DocumentController {
    let mut controller = controller(init, HostServices::builder(NoAudio).build());
    build_model(&mut controller);
    controller
}

fn bound(
    rig: &Rig,
    init: &Initialized,
    roles: Roles,
) -> (DocumentController, Plugin<Inactive>, ExtensionInstance) {
    let controller = controller_with_model(init);
    let mut plugin = rig.plugin();
    let bound = bind(&mut plugin, &controller, Roles::all(), roles).expect("bind");
    (controller, plugin, bound)
}

fn activate(
    plugin: Plugin<Inactive>,
) -> (
    Plugin<tutti_ara::tutti_au::Active>,
    tutti_ara::tutti_au::Processor,
) {
    let rate = SampleRate::new(48_000.0).unwrap();
    let block = MaxBlock::new(Samples::new(64)).unwrap();
    plugin.activate(rate, block).expect("activate")
}

fn a_unit_gives_its_factory_in_every_state() {
    let rig = Rig::new();
    let found = |factory: Option<tutti_ara::Factory>| {
        let factory = factory.expect("the shell has ARA");
        assert_eq!(factory.info().factory_id(), FACTORY_ID);
        assert_eq!(factory.info().companion(), Companion::Au);
    };
    let plugin = rig.plugin();
    found(factory(&plugin).unwrap());
    let (plugin, _processor) = activate(plugin);
    found(factory(&plugin).unwrap());
}

fn a_unit_without_ara_has_no_factory() {
    let rig = Rig::new();
    // 2: it has no such property. 3: it has the number for something else.
    for mode in [2, 3] {
        rig.set_mode(mode);
        assert!(factory(&rig.plugin()).unwrap().is_none(), "mode {mode}");
    }
    let apples = instantiate(*b"aufx", *b"dely", *b"appl");
    assert!(factory(&apples).unwrap().is_none());
}

fn a_null_factory_is_malformed() {
    let rig = Rig::new();
    rig.set_mode(4);
    let error = factory(&rig.plugin()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
}

fn a_bind_sends_the_roles_and_pins_the_controller_while_the_unit_is_used() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = controller_with_model(&init);
    let mut plugin = rig.plugin();
    rig.doors.clear_log();
    let assigned = Roles::PLAYBACK_RENDERER | Roles::EDITOR_RENDERER;
    let bound = bind(&mut plugin, &controller, Roles::all(), assigned).expect("bind");
    assert_eq!(bound.assigned(), assigned);
    let log = rig.doors.lines("bind");
    assert_eq!(log.len(), 1);
    assert_eq!(
        (field(&log[0], "known"), field(&log[0], "assigned")),
        ("7".into(), "3".into())
    );
    let busy = controller.close(main()).unwrap_err();
    assert_eq!(busy.error().kind(), ErrorKind::Busy);
    let controller = busy.into_inner();
    // A parameter keeps the unit alive after its plugin.
    let parameters = plugin.parameters();
    assert!(!parameters.is_empty());
    drop((bound, plugin));
    let busy = controller.close(main()).unwrap_err();
    assert_eq!(busy.error().kind(), ErrorKind::Busy);
    let controller = busy.into_inner();
    drop(parameters);
    controller
        .close(main())
        .expect("the unit released the controller");
}

fn a_unit_with_only_the_deprecated_bind_gets_all_three_roles() {
    let rig = Rig::new();
    let init = rig.init();
    rig.set_mode(1);
    let controller = controller_with_model(&init);
    let mut plugin = rig.plugin();
    rig.doors.clear_log();
    let role = Roles::PLAYBACK_RENDERER;
    let bound = bind(&mut plugin, &controller, role, role).expect("bind");
    let log = rig.doors.lines("bind");
    assert_eq!(log.len(), 1);
    assert_eq!(
        (field(&log[0], "known"), field(&log[0], "assigned")),
        ("0".into(), "0".into())
    );
    assert_eq!(bound.assigned(), Roles::all());
}

/// What is refused before the unit is asked to bind leaves it able to be bound.
fn a_bind_that_cannot_be_is_refused_before_the_unit_is_asked() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = controller_with_model(&init);
    let mut plugin = rig.plugin();
    rig.doors.clear_log();

    rig.set_mode(2);
    let error = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
    rig.set_mode(0);

    let error = bind(
        &mut plugin,
        &controller,
        Roles::PLAYBACK_RENDERER,
        Roles::EDITOR_VIEW,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");

    rig.doors.set(b"ara_shell_set_factory_mismatch\0", 1);
    let error = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
    rig.doors.set(b"ara_shell_set_factory_mismatch\0", 0);

    assert!(rig.doors.lines("bind").is_empty());
    let bound = bind(&mut plugin, &controller, Roles::all(), Roles::all()).expect("bind");
    let again = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(again.kind(), ErrorKind::InvalidInput, "{again}");
    assert_eq!(rig.doors.lines("bind").len(), 1);
    drop((bound, plugin));
    controller.close(main()).expect("no failed bind holds it");
}

fn a_unit_that_was_activated_is_not_bound() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = controller_with_model(&init);
    let (plugin, _processor) = activate(rig.plugin());
    let mut plugin = plugin.deactivate();
    let error = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    assert!(rig.doors.lines("bind").is_empty());
}

fn an_answer_the_header_forbids_is_refused_and_gives_the_controller_back() {
    let rig = Rig::new();
    let init = rig.init();
    for (unit, extension, kind) in [
        (0, 1, ErrorKind::Refused),
        (0, 3, ErrorKind::Malformed),
        (5, 0, ErrorKind::Refused),
        (6, 0, ErrorKind::Malformed),
    ] {
        let controller = controller_with_model(&init);
        let mut plugin = rig.plugin();
        rig.set_mode(unit);
        rig.doors.set_bind_mode(extension);
        let role = Roles::PLAYBACK_RENDERER;
        let error = bind(&mut plugin, &controller, Roles::all(), role).unwrap_err();
        assert_eq!(error.kind(), kind, "{unit} {extension}: {error}");
        assert!(
            controller.close(main()).is_ok(),
            "{unit} {extension}: the failed bind holds the controller"
        );
        rig.set_mode(0);
        rig.doors.set_bind_mode(0);
    }
}

fn a_playback_renderer_adds_and_removes_the_regions_of_its_own_unit() {
    let rig = Rig::new();
    let init = rig.init();
    let (_controller, mut plugin, mut bound) = bound(&rig, &init, Roles::PLAYBACK_RENDERER);
    rig.doors.clear_log();
    let error = playback_renderer(&mut bound, &mut rig.plugin()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "another unit's");
    let mut view = playback_renderer(&mut bound, &mut plugin).expect("the view");
    view.add_region(REGION).unwrap();
    view.remove_region(REGION).unwrap();
    let line = &rig.doors.lines("playbackRenderer.addPlaybackRegion")[0];
    assert_eq!(field(line, "region"), region_ref(0));
    assert_eq!(
        rig.doors
            .lines("playbackRenderer.removePlaybackRegion")
            .len(),
        1
    );
}

fn a_callback_from_inside_a_render_is_a_render_threads() {
    let rig = Rig::new();
    let init = rig.init();
    let mut controller = controller(
        &init,
        HostServices::builder(NoAudio).with_model_updates().build(),
    );
    build_model(&mut controller);
    let mut plugin = rig.plugin();
    for mut bus in plugin.input_buses().iter() {
        bus.set_enabled(true);
    }
    let role = Roles::PLAYBACK_RENDERER;
    let _bound = bind(&mut plugin, &controller, Roles::all(), role).expect("bind");
    let (_plugin, mut processor) = activate(plugin);
    rig.doors.notify_document_data();
    assert_eq!(controller.counts().wrong_thread_calls, 0);
    rig.doors.set_process_notifies(true);
    let input = [0.0; 2 * 64];
    let mut output = [0.0; 2 * 64];
    let input = Planes::new(&input, ChannelCount::STEREO).unwrap();
    let output = PlanesMut::new(&mut output, ChannelCount::STEREO).unwrap();
    processor
        .process(
            Process::new(Samples::new(64), Frame::new(0))
                .audio_inputs(&[input])
                .audio_outputs(&mut [AudioBufferMut::from(output)]),
        )
        .expect("process");
    assert_eq!(controller.counts().wrong_thread_calls, 1);
}

/// The unit lives on for a moment after its last user, and the model may change meanwhile.
fn a_dropped_unit_refers_to_no_region_or_sequence() {
    let rig = Rig::new();
    let init = rig.init();
    let roles = Roles::PLAYBACK_RENDERER | Roles::EDITOR_RENDERER;
    for with_sequence in [false, true] {
        let (mut controller, mut plugin, mut bound) = bound(&rig, &init, roles);
        playback_renderer(&mut bound, &mut plugin)
            .expect("the view")
            .add_region(REGION)
            .unwrap();
        let mut editor = bound.editor_renderer().expect("the role");
        if with_sequence {
            editor.add_sequence(SEQUENCE).unwrap();
        } else {
            editor.add_region(REGION).unwrap();
        }
        rig.doors.clear_log();
        drop((bound, plugin));
        controller
            .edit()
            .unwrap()
            .destroy_playback_region(REGION)
            .expect("no unit names it");
        let log = rig.doors.log();
        let at = |start: &str| {
            log.iter()
                .position(|line| line.starts_with(start))
                .unwrap_or_else(|| panic!("no {start}: {log:?}"))
        };
        let destroyed = at("destroyPlaybackRegion");
        assert!(at("playbackRenderer.removePlaybackRegion") < destroyed);
        let editors = if with_sequence {
            "editorRenderer.removeRegionSequence"
        } else {
            "editorRenderer.removePlaybackRegion"
        };
        assert!(at(editors) < destroyed);
        assert!(!log.contains(&"note au unit closed".to_owned()), "{log:?}");
        controller.close(main()).expect("no unit uses it");
    }
}

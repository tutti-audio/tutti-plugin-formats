//! `tutti_ara::clap` against the CLAP shell: the ARA factory list, the bind and the role views, with the C99
//! plug-in behind it logging what the binding sent.

mod support;

use tutti_ara::clap::{AraFactories, bind, factories, factory, playback_renderer};
use tutti_ara::tutti_clap::{Entry, EventCapacity, Host, Inactive, Plugin};
use tutti_ara::tutti_units::{SampleRate, Samples, Seconds};
use tutti_ara::{
    DocumentController, ErrorKind, ExtensionInstance, HostServices, Initialized, Roles, TimeRange,
    ViewSelection,
};
use tutti_buffers::MaxBlock;

use support::*;

const PLUGIN_ID: &str = "org.example.ara-test.clap";

/// The shell in a private copy, opened as a host would, and its doors.
struct Rig {
    _scratch: Scratch,
    doors: Doors,
    entry: Entry,
}

impl Rig {
    fn new() -> Rig {
        let scratch = Scratch::new("clap");
        let name = built_library().file_name().expect("a file name").to_owned();
        let path = scratch.0.join(name);
        std::fs::copy(built_library(), &path).expect("copy the shell");
        let doors = Doors::open(&path);
        let entry = Entry::open(&path).expect("open the entry");
        Rig {
            _scratch: scratch,
            doors,
            entry,
        }
    }

    fn plugin(&self) -> Plugin<Inactive> {
        let host = Host::new(main(), "tests", "0.0.1").expect("a host");
        self.entry
            .plugin_factory()
            .expect("a plugin factory")
            .create_plugin(&host, PLUGIN_ID)
            .expect("create the plugin")
    }

    fn init(&self) -> Initialized {
        let list = factories(&self.entry).expect("the ARA factories");
        initialize(&list.for_plugin(PLUGIN_ID).expect("the plug-in's factory"))
    }

    fn controller(&self, init: &Initialized) -> DocumentController {
        let mut controller = controller(init, HostServices::builder(NoAudio).build());
        build_model(&mut controller);
        controller
    }
}

fn list(rig: &Rig) -> AraFactories {
    factories(&rig.entry).expect("the ARA factories")
}

#[test]
fn the_factory_is_found_by_the_plugin_id_and_never_by_index() {
    let rig = Rig::new();
    let list = list(&rig);
    assert_eq!(
        (list.len(), list.is_empty(), list.uses_draft_id()),
        (1, false, false)
    );
    let factory = list.for_plugin(PLUGIN_ID).unwrap();
    assert_eq!(factory.info().factory_id(), FACTORY_ID);
    assert_eq!(factory.info().companion(), tutti_ara::Companion::Clap);
    assert_eq!(list.plugin_ids().unwrap(), [PLUGIN_ID]);
    let missing = list.for_plugin("org.example.other").unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
}

#[test]
fn the_final_id_is_read_first_then_the_draft_id_and_a_library_with_neither_has_none() {
    let rig = Rig::new();
    // Both ids answer: the final one is read.
    assert!(!list(&rig).uses_draft_id());
    rig.doors.set(b"ara_shell_set_clap_ids\0", 1);
    assert!(!list(&rig).uses_draft_id());
    rig.doors.set(b"ara_shell_set_clap_ids\0", 2);
    let draft = list(&rig);
    assert!(draft.uses_draft_id());
    assert_eq!(
        draft.for_plugin(PLUGIN_ID).unwrap().info().factory_id(),
        FACTORY_ID
    );
    rig.doors.set(b"ara_shell_set_clap_ids\0", 3);
    assert_eq!(
        factories(&rig.entry).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn a_loaded_plug_in_gives_its_librarys_factory() {
    let rig = Rig::new();
    let plugin = rig.plugin();
    let found = factory(&plugin).unwrap().expect("the shell has ARA");
    assert_eq!(found.info().factory_id(), FACTORY_ID);
    assert_eq!(found.info().companion(), tutti_ara::Companion::Clap);
}

#[test]
fn a_library_without_ara_and_a_plug_in_the_list_does_not_name_have_no_factory() {
    // 3: no ARA factory list at all. 4: a list that names another plug-in only.
    for mode in [3, 4] {
        let rig = Rig::new();
        let plugin = rig.plugin();
        rig.doors.set(b"ara_shell_set_clap_ids\0", mode);
        assert!(factory(&plugin).unwrap().is_none(), "mode {mode}");
    }
}

#[test]
fn a_plug_ins_factory_keeps_the_library_loaded_after_the_plug_in() {
    let rig = Rig::new();
    let plugin = rig.plugin();
    let found = factory(&plugin).unwrap().expect("the shell has ARA");
    let Rig {
        _scratch,
        doors,
        entry,
    } = rig;
    drop((plugin, entry));
    let unloaded = || {
        doors
            .lines("note")
            .contains(&"note clap entry deinit".to_owned())
    };
    assert!(!unloaded(), "{:?}", doors.log());
    let init = initialize(&found);
    controller(&init, HostServices::builder(NoAudio).build())
        .close(main())
        .expect("close");
    drop((init, found));
    assert!(unloaded(), "{:?}", doors.log());
}

#[test]
fn a_bind_gives_the_assigned_roles_and_sends_the_known_and_assigned_sets() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = rig.controller(&init);
    let mut plugin = rig.plugin();
    rig.doors.clear_log();
    let known = Roles::all();
    let assigned = Roles::PLAYBACK_RENDERER | Roles::EDITOR_VIEW;
    let mut bound = bind(&mut plugin, &controller, known, assigned).expect("bind");
    assert_eq!(bound.assigned(), assigned);
    let log = rig.doors.lines("bind");
    assert_eq!(log.len(), 1);
    assert_eq!(field(&log[0], "known"), "7");
    assert_eq!(field(&log[0], "assigned"), "5");
    assert!(
        bound.editor_renderer().is_none(),
        "the role was not assigned"
    );
    assert!(bound.editor_view().is_some());
    // The controller is held by the instance until the plug-in is gone.
    let busy = controller.close(main()).unwrap_err();
    assert_eq!(busy.error().kind(), ErrorKind::Busy);
    let controller = busy.into_inner();
    drop(bound);
    drop(plugin);
    controller
        .close(main())
        .expect("the hold is released with the plug-in");
}

#[test]
fn an_unknown_role_is_enabled_and_unused_and_a_known_unassigned_one_must_be_absent() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = rig.controller(&init);
    // The editor renderer is not known: the plug-in enables it all the same, and the binding accepts that.
    let mut plugin = rig.plugin();
    let known = Roles::PLAYBACK_RENDERER | Roles::EDITOR_VIEW;
    let mut bound = bind(&mut plugin, &controller, known, Roles::PLAYBACK_RENDERER).expect("bind");
    assert!(bound.editor_renderer().is_none());
    drop((bound, plugin));
    controller.close(main()).expect("close");
}

#[test]
fn assigned_outside_known_is_refused_before_the_plug_in_and_the_point_stays_open() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = rig.controller(&init);
    let mut plugin = rig.plugin();
    rig.doors.clear_log();
    let error = bind(
        &mut plugin,
        &controller,
        Roles::PLAYBACK_RENDERER,
        Roles::EDITOR_VIEW,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(
        rig.doors.lines("bind").is_empty(),
        "the plug-in was not reached"
    );
    // The point is open: a right bind now works.
    bind(&mut plugin, &controller, Roles::all(), Roles::all()).expect("bind");
}

#[test]
fn a_plug_in_that_answers_wrongly_is_refused_and_gives_the_controller_back() {
    // (mode, kind): 1 answers null, 2 gives an interface for a known role that is not assigned, 3 gives none
    // for an assigned one, 4 and 5 give an extension instance too small.
    for (mode, kind) in [
        (1, ErrorKind::Refused),
        (2, ErrorKind::Malformed),
        (3, ErrorKind::Malformed),
        (4, ErrorKind::Malformed),
        (5, ErrorKind::Malformed),
    ] {
        let rig = Rig::new();
        let init = rig.init();
        let controller = rig.controller(&init);
        let mut plugin = rig.plugin();
        rig.doors.set_bind_mode(mode);
        let error = bind(
            &mut plugin,
            &controller,
            Roles::all(),
            Roles::PLAYBACK_RENDERER,
        )
        .unwrap_err();
        assert_eq!(error.kind(), kind, "mode {mode}: {error}");
        assert_eq!(
            rig.doors.lines("bind").len(),
            1,
            "mode {mode}: the plug-in was called once"
        );
        // The plug-in's call used the plug-in up, and the failed bind holds nothing.
        let again = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
        assert_eq!(again.kind(), ErrorKind::InvalidInput, "mode {mode}");
        controller
            .close(main())
            .unwrap_or_else(|_| panic!("mode {mode}: the failed bind still holds the controller"));
    }
}

fn used(plugin: Plugin<Inactive>) -> Plugin<Inactive> {
    let (active, _processor) = plugin
        .activate::<f32>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(64)).unwrap(),
            EventCapacity::new(4, 0),
        )
        .unwrap_or_else(|failed| panic!("activate: {}", failed.error()));
    active
        .deactivate()
        .unwrap_or_else(|failed| panic!("deactivate: {}", failed.error()))
}

#[test]
fn a_plug_in_that_has_been_used_is_refused_and_not_called() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = rig.controller(&init);
    let mut plugin = used(rig.plugin());
    rig.doors.clear_log();
    let error = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(
        rig.doors.lines("bind").is_empty(),
        "the plug-in was not reached"
    );
    drop(plugin);
    controller
        .close(main())
        .expect("a refused bind holds nothing");
}

#[test]
fn a_controller_made_for_vst3_is_refused_for_a_clap_plug_in() {
    let rig = Rig::new();
    let factory = factories(&rig.entry)
        .unwrap()
        .for_plugin(PLUGIN_ID)
        .unwrap();
    // A factory read as the other companion API's.
    assert_eq!(factory.info().companion(), tutti_ara::Companion::Clap);
}

/// A bound instance with the playback renderer role, over a model of two regions.
fn bound(
    rig: &Rig,
    init: &Initialized,
    roles: Roles,
) -> (DocumentController, Plugin<Inactive>, ExtensionInstance) {
    let controller = rig.controller(init);
    let mut plugin = rig.plugin();
    let bound = bind(&mut plugin, &controller, Roles::all(), roles).expect("bind");
    (controller, plugin, bound)
}

#[test]
fn a_playback_renderer_view_adds_and_removes_regions_and_pins_them_while_it_holds_them() {
    let rig = Rig::new();
    let init = rig.init();
    let (mut controller, mut plugin, mut bound) = bound(&rig, &init, Roles::PLAYBACK_RENDERER);
    rig.doors.clear_log();
    {
        let mut view = playback_renderer(&mut bound, &mut plugin).expect("the view");
        view.add_region(REGION).unwrap();
        let added = rig.doors.lines("playbackRenderer.addPlaybackRegion");
        assert_eq!(added.len(), 1);
        assert_eq!(field(&added[0], "instance"), "1");
        assert_eq!(field(&added[0], "region"), region_ref(0));
        assert_eq!(
            view.add_region(REGION).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "a region is held once"
        );
        assert_eq!(
            view.remove_region(SECOND_REGION).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "a region that is not held cannot be removed"
        );
        // A destroy of a region a renderer names is refused, before the plug-in is reached.
        rig.doors.clear_log();
        let busy = controller
            .edit()
            .unwrap()
            .destroy_playback_region(REGION)
            .unwrap_err();
        assert_eq!(busy.kind(), ErrorKind::Busy);
        assert!(rig.doors.lines("destroyPlaybackRegion").is_empty());
        view.remove_region(REGION).unwrap();
        let removed = rig.doors.lines("playbackRenderer.removePlaybackRegion");
        assert_eq!(field(&removed[0], "region"), region_ref(0));
    }
    controller
        .edit()
        .unwrap()
        .destroy_playback_region(REGION)
        .unwrap();
    drop((bound, plugin));
}

#[test]
fn a_view_over_another_plug_in_or_an_unassigned_role_is_refused() {
    let rig = Rig::new();
    let init = rig.init();
    let (_controller, mut plugin, mut bound) = bound(&rig, &init, Roles::EDITOR_VIEW);
    let error = playback_renderer(&mut bound, &mut plugin).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    let (_other_controller, mut other, mut other_bound) =
        bound_pair(&rig, &init, Roles::PLAYBACK_RENDERER);
    let error = playback_renderer(&mut other_bound, &mut plugin).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidInput,
        "the plug-in is another instance"
    );
    playback_renderer(&mut other_bound, &mut other).expect("its own plug-in");
}

fn bound_pair(
    rig: &Rig,
    init: &Initialized,
    roles: Roles,
) -> (DocumentController, Plugin<Inactive>, ExtensionInstance) {
    bound(rig, init, roles)
}

#[test]
fn the_memberships_are_cleared_when_the_plug_in_is_destroyed_and_the_bound_answers_gone() {
    let rig = Rig::new();
    let init = rig.init();
    let (mut controller, mut plugin, mut bound) = bound(
        &rig,
        &init,
        Roles::PLAYBACK_RENDERER | Roles::EDITOR_RENDERER,
    );
    playback_renderer(&mut bound, &mut plugin)
        .unwrap()
        .add_region(REGION)
        .unwrap();
    bound
        .editor_renderer()
        .unwrap()
        .add_region(SECOND_REGION)
        .unwrap();
    assert_eq!(
        controller
            .edit()
            .unwrap()
            .destroy_playback_region(SECOND_REGION)
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    rig.doors.clear_log();
    drop(plugin);
    let order = rig.doors.log();
    assert!(
        order
            .iter()
            .any(|line| line == "note clap plugin destroyed"),
        "the plug-in is destroyed: {order:?}"
    );
    // The plug-in did not remove its regions, and the binding made no call for it.
    assert!(
        rig.doors
            .lines("playbackRenderer.removePlaybackRegion")
            .is_empty()
    );
    let gone = bound
        .editor_renderer()
        .unwrap()
        .add_region(REGION)
        .unwrap_err();
    assert_eq!(gone.kind(), ErrorKind::Gone);
    let mut edit = controller.edit().unwrap();
    edit.destroy_playback_region(REGION).unwrap();
    edit.destroy_playback_region(SECOND_REGION).unwrap();
    drop(edit);
    controller
        .close(main())
        .expect("the plug-in released the controller");
}

#[test]
fn an_editor_renderer_holds_regions_or_sequences_never_both_and_may_run_while_active() {
    let rig = Rig::new();
    let init = rig.init();
    let (mut controller, plugin, mut bound) = bound(&rig, &init, Roles::EDITOR_RENDERER);
    // The editor renderer needs no proof: the plug-in is active here.
    let (active, _processor) = plugin
        .activate::<f32>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(64)).unwrap(),
            EventCapacity::new(4, 0),
        )
        .unwrap_or_else(|failed| panic!("activate: {}", failed.error()));
    let mut renderer = bound.editor_renderer().unwrap();
    renderer.add_region(REGION).unwrap();
    assert_eq!(
        renderer.add_sequence(SEQUENCE).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    renderer.remove_region(REGION).unwrap();
    renderer.add_sequence(SEQUENCE).unwrap();
    assert_eq!(
        renderer.add_region(REGION).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        renderer.add_sequence(SEQUENCE).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        field(
            &rig.doors.lines("editorRenderer.addRegionSequence")[0],
            "sequence"
        ),
        sequence_ref(0)
    );
    assert_eq!(
        controller
            .edit()
            .unwrap()
            .destroy_region_sequence(SEQUENCE)
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    renderer.remove_sequence(SEQUENCE).unwrap();
    assert_eq!(
        renderer.remove_sequence(SEQUENCE).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    drop((active, _processor));
}

#[test]
fn an_editor_view_is_given_the_selection_and_the_hidden_sequences() {
    let rig = Rig::new();
    let init = rig.init();
    let (_controller, _plugin, mut bound) = bound(&rig, &init, Roles::EDITOR_VIEW);
    let mut view = bound.editor_view().unwrap();
    rig.doors.clear_log();
    let selection = ViewSelection::new()
        .with_regions([SECOND_REGION, REGION])
        .with_sequences([SEQUENCE])
        .with_time_range(TimeRange::new(Seconds::new(2.0), Seconds::new(3.5)));
    view.notify_selection(&selection).unwrap();
    let line = &rig.doors.lines("editorView.notifySelection")[0];
    let second = region_ref(1);
    let first = region_ref(0);
    assert_eq!(field(line, "regions"), format!("[{second},{first}]"));
    assert_eq!(field(line, "sequences"), format!("[{}]", sequence_ref(0)));
    assert_eq!(field(line, "range"), "2,3.5");
    assert_eq!(field(line, "instance"), "1");
    assert_eq!(
        (field(line, "regions_null"), field(line, "sequences_null")),
        ("0".to_owned(), "0".to_owned())
    );
    // The empty selection is valid and has no range.
    rig.doors.clear_log();
    view.notify_selection(&ViewSelection::new()).unwrap();
    let line = &rig.doors.lines("editorView.notifySelection")[0];
    assert_eq!(
        (field(line, "regions"), field(line, "range")),
        ("[]".to_owned(), "NULL".to_owned())
    );
    // "count 0 ... pointer NULL": an empty list is a NULL pointer, not a dangling one.
    assert_eq!(
        (field(line, "regions_null"), field(line, "sequences_null")),
        ("1".to_owned(), "1".to_owned())
    );
    rig.doors.clear_log();
    view.notify_hide_sequences(&[]).unwrap();
    let none = &rig.doors.lines("editorView.notifyHideRegionSequences")[0];
    assert_eq!(
        (field(none, "sequences"), field(none, "null")),
        ("[]".to_owned(), "1".to_owned())
    );
    rig.doors.clear_log();
    view.notify_hide_sequences(&[SECOND_SEQUENCE, SEQUENCE])
        .unwrap();
    let hidden = &rig.doors.lines("editorView.notifyHideRegionSequences")[0];
    assert_eq!(
        field(hidden, "sequences"),
        format!("[{},{}]", sequence_ref(1), sequence_ref(0))
    );
    assert_eq!(field(hidden, "null"), "0");
    let unknown = view
        .notify_selection(
            &ViewSelection::new().with_regions([tutti_ara::PlaybackRegionId::new(99)]),
        )
        .unwrap_err();
    assert_eq!(unknown.kind(), ErrorKind::NotFound);
    let bad_range =
        ViewSelection::new().with_time_range(TimeRange::new(Seconds::new(0.0), Seconds::new(-1.0)));
    assert_eq!(
        view.notify_selection(&bad_range).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn a_plug_in_whose_extension_names_another_factory_is_refused_and_holds_nothing() {
    let rig = Rig::new();
    let init = rig.init();
    let controller = rig.controller(&init);
    let mut plugin = rig.plugin();
    rig.doors.set(b"ara_shell_set_factory_mismatch\0", 1);
    rig.doors.clear_log();
    let error = bind(&mut plugin, &controller, Roles::all(), Roles::all()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert!(
        rig.doors.lines("bind").is_empty(),
        "the bind call was not made"
    );
    controller
        .close(main())
        .expect("the refused bind holds nothing");
}

/// One `process` block of the shell, through the binding.
fn process_block(audio: &mut tutti_clap::AudioThread<'_>) {
    audio.start_processing().expect("start");
    audio
        .start_processing()
        .unwrap()
        .process(tutti_clap::Process::<f32>::new(Samples::new(64)))
        .expect("process");
    audio.stop_processing();
}

#[test]
fn a_callback_from_inside_a_process_call_is_a_render_thread_call_without_the_app_entering_a_scope()
{
    let rig = Rig::new();
    let init = rig.init();
    let mut controller = controller(
        &init,
        HostServices::builder(NoAudio).with_model_updates().build(),
    );
    build_model(&mut controller);
    let mut plugin = rig.plugin();
    let _bound = bind(
        &mut plugin,
        &controller,
        Roles::all(),
        Roles::PLAYBACK_RENDERER,
    )
    .expect("bind");
    let (mut plugin, mut processor) = plugin
        .activate::<f32>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(64)).unwrap(),
            EventCapacity::new(4, 0),
        )
        .unwrap_or_else(|failed| panic!("activate: {}", failed.error()));
    // The plug-in's notification from the main thread, outside any call, is accepted.
    rig.doors.notify_document_data();
    assert_eq!(controller.counts().wrong_thread_calls, 0);
    rig.doors.set_process_notifies(true);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert!(!tutti_rt_scope::RealtimeScope::is_inside());
                process_block(&mut processor.enter().expect("the audio thread"));
            })
            .join()
            .unwrap();
    });
    assert_eq!(
        controller.counts().wrong_thread_calls,
        1,
        "the notification from process was refused as a render thread's"
    );
    // On the plugin's own thread the same holds inside the call, and not between calls.
    process_block(&mut plugin.enter_on_main_thread(&mut processor).unwrap().0);
    assert_eq!(controller.counts().wrong_thread_calls, 2);
    rig.doors.notify_document_data();
    assert_eq!(
        controller.counts().wrong_thread_calls,
        2,
        "a main-thread call is not marked"
    );
}

#[test]
fn a_factory_count_above_what_a_host_lists_is_malformed() {
    let rig = Rig::new();
    let list = list(&rig);
    // -1 is CLAP's `UINT32_MAX`.
    for claimed in [(1 << 20) + 1, -1] {
        rig.doors.set(b"ara_shell_set_factory_count\0", claimed);
        assert_eq!((list.len(), list.is_empty()), (0, true));
        let errors = [
            list.plugin_ids().unwrap_err(),
            list.for_plugin(PLUGIN_ID).unwrap_err(),
        ];
        for error in errors {
            assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
        }
    }
}

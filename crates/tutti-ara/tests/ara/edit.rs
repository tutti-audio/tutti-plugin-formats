//! Edit cycles, the model calls and the lifetime rules.

use tutti_ara::{
    AudioModificationId, AudioModificationProperties, AudioSourceId, ContentTypeId, ErrorKind,
    ModificationTime, MusicalContextId, MusicalContextProperties, Note, PlaybackRegionId,
    PlaybackRegionProperties, PlaybackTime, RegionSequenceId, RegionSequenceProperties, TimeRange,
};
use tutti_units::Seconds;

use crate::rig::*;

fn range<D>(start: f64, duration: f64) -> TimeRange<D> {
    TimeRange::new(Seconds::new(start), Seconds::new(duration))
}

const CONTEXT: MusicalContextId = MusicalContextId::new(1);
const SEQUENCE: RegionSequenceId = RegionSequenceId::new(1);
const SOURCE: AudioSourceId = AudioSourceId::new(1);
const MODIFICATION: AudioModificationId = AudioModificationId::new(1);
const REGION: PlaybackRegionId = PlaybackRegionId::new(1);

/// A controller with one object of each kind, wired, and the log cleared.
fn graph(plug: &Plug) -> (tutti_ara::Initialized, tutti_ara::DocumentController) {
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().build());
    {
        let mut edit = controller.edit().unwrap();
        edit.create_musical_context(CONTEXT, &MusicalContextProperties::new().with_name("ctx"))
            .unwrap();
        edit.create_region_sequence(
            SEQUENCE,
            &RegionSequenceProperties::new(CONTEXT).with_name("seq"),
        )
        .unwrap();
        edit.create_audio_source(SOURCE, &source_properties("src"))
            .unwrap();
        edit.create_audio_modification(
            MODIFICATION,
            SOURCE,
            &AudioModificationProperties::new(pid("mod")),
        )
        .unwrap();
        edit.create_playback_region(
            REGION,
            MODIFICATION,
            &PlaybackRegionProperties::new(
                SEQUENCE,
                range::<ModificationTime>(0.0, 1.0),
                range::<PlaybackTime>(2.0, 1.0),
            ),
        )
        .unwrap();
    }
    unsafe { ara_test_log_clear() };
    (init, controller)
}

#[test]
fn the_edit_cycle_is_begin_calls_end_and_finish_notifies_after_it() {
    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().build());
    unsafe { ara_test_log_clear() };
    {
        let mut edit = controller.edit().unwrap();
        edit.create_musical_context(
            CONTEXT,
            &MusicalContextProperties::new()
                .with_name("ctx")
                .with_order_index(3),
        )
        .unwrap();
    }
    assert_eq!(
        names(),
        ["beginEditing", "createMusicalContext", "endEditing"]
    );
    let line = &lines("createMusicalContext")[0];
    assert_eq!(field(line, "name"), "ctx");
    assert_eq!(field(line, "order"), "3");

    unsafe { ara_test_log_clear() };
    let mut edit = controller.edit().unwrap();
    edit.update_document(&tutti_ara::DocumentProperties::new().with_name("renamed"))
        .unwrap();
    edit.finish();
    assert_eq!(
        names(),
        [
            "beginEditing",
            "updateDocumentProperties",
            "endEditing",
            "notifyModelUpdates"
        ]
    );
}

#[test]
fn an_object_that_does_not_exist_is_refused_before_the_plug_in_is_reached() {
    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().build());
    unsafe { ara_test_log_clear() };
    let mut edit = controller.edit().unwrap();
    let error = edit
        .create_region_sequence(SEQUENCE, &RegionSequenceProperties::new(CONTEXT))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    let error = edit.destroy_audio_source(SOURCE).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    edit.create_musical_context(CONTEXT, &MusicalContextProperties::new())
        .unwrap();
    let error = edit
        .create_musical_context(CONTEXT, &MusicalContextProperties::new())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    drop(edit);
    assert_eq!(
        names(),
        ["beginEditing", "createMusicalContext", "endEditing"]
    );
}

#[test]
fn destroying_an_object_with_dependents_is_busy_and_never_reaches_the_plug_in() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut edit = controller.edit().unwrap();
    for (what, result) in [
        ("context", edit.destroy_musical_context(CONTEXT)),
        ("sequence", edit.destroy_region_sequence(SEQUENCE)),
        ("source", edit.destroy_audio_source(SOURCE)),
        (
            "modification",
            edit.destroy_audio_modification(MODIFICATION),
        ),
    ] {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Busy, "{what}");
    }
    drop(edit);
    assert_eq!(
        names(),
        ["beginEditing", "endEditing"],
        "no destroy call was made"
    );

    // Dependents first, and the same calls then succeed.
    let mut edit = controller.edit().unwrap();
    edit.destroy_playback_region(REGION).unwrap();
    edit.destroy_audio_modification(MODIFICATION).unwrap();
    edit.destroy_audio_source(SOURCE).unwrap();
    edit.destroy_region_sequence(SEQUENCE).unwrap();
    edit.destroy_musical_context(CONTEXT).unwrap();
}

#[test]
fn moving_a_region_to_another_sequence_moves_the_dependency() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut edit = controller.edit().unwrap();
    let other = RegionSequenceId::new(2);
    edit.create_region_sequence(
        other,
        &RegionSequenceProperties::new(CONTEXT).with_order_index(1),
    )
    .unwrap();
    edit.update_playback_region(
        REGION,
        &PlaybackRegionProperties::new(
            other,
            range::<ModificationTime>(0.0, 1.0),
            range::<PlaybackTime>(2.0, 1.0),
        ),
    )
    .unwrap();
    edit.destroy_region_sequence(SEQUENCE).unwrap();
    assert_eq!(
        edit.destroy_region_sequence(other).unwrap_err().kind(),
        ErrorKind::Busy
    );
}

#[test]
fn leftover_objects_are_destroyed_leaf_first_inside_one_cycle_when_the_controller_closes() {
    let plug = plug();
    let (_init, controller) = graph(&plug);
    controller.close(plug.main).unwrap();
    assert_eq!(
        names(),
        [
            "beginEditing",
            "destroyPlaybackRegion",
            "destroyAudioModification",
            "destroyAudioSource",
            "destroyRegionSequence",
            "destroyMusicalContext",
            "endEditing",
            "destroyDocumentController",
        ]
    );
}

#[test]
fn dropping_the_controller_destroys_it_like_close_and_uninitializes_after_it() {
    let plug = plug();
    let (init, controller) = graph(&plug);
    drop(controller);
    assert_eq!(names().last().unwrap(), "destroyDocumentController");
    assert_eq!(
        unsafe { ara_test_uninit_count() },
        0,
        "the app still holds the initialization"
    );
    drop(init);
    assert_eq!(unsafe { ara_test_uninit_count() }, 1);
}

#[test]
fn a_forgotten_edit_is_busy_until_close_which_ends_the_cycle_first() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    std::mem::forget(controller.edit().unwrap());
    assert_eq!(controller.edit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(
        controller.notify_model_updates().unwrap_err().kind(),
        ErrorKind::Busy
    );
    assert_eq!(
        names(),
        ["beginEditing"],
        "the refusals never reached the plug-in"
    );
    controller.close(plug.main).unwrap();
    let names = names();
    assert_eq!(
        names[1], "endEditing",
        "close ends the pending cycle before it destroys anything"
    );
    assert_eq!(
        names.iter().filter(|n| *n == "beginEditing").count(),
        2,
        "leftovers get a cycle of their own"
    );
    assert_eq!(names.last().unwrap(), "destroyDocumentController");
}

#[test]
fn a_create_the_plug_in_answers_with_null_or_minus_one_is_malformed_and_leaves_nothing() {
    let plug = plug();
    for mode in [1, 2] {
        unsafe { ara_test_reset() };
        unsafe { ara_test_set_create_result(c"audio_source".as_ptr(), mode) };
        let init = plug.initialize();
        let mut controller = plug.controller(&init, builder().build());
        let mut edit = controller.edit().unwrap();
        let error = edit
            .create_audio_source(SOURCE, &source_properties("src"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
        // The id and the persistent id are free again.
        unsafe { ara_test_set_create_result(c"audio_source".as_ptr(), 0) };
        edit.create_audio_source(SOURCE, &source_properties("src"))
            .unwrap();
    }
}

#[test]
fn a_controller_the_plug_in_refuses_gives_the_services_back() {
    let plug = plug();
    let init = plug.initialize();
    unsafe { ara_test_set_create_result(c"controller".as_ptr(), 1) };
    let services = builder().with_model_updates().build();
    let failed = init
        .create_controller(plug.main, services, &tutti_ara::DocumentProperties::new())
        .unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Refused);
    let _services = failed.into_inner();
}

#[test]
fn a_controller_interface_cut_inside_the_mandatory_calls_is_malformed() {
    let plug = plug();
    let init = plug.initialize();
    let required = tutti_ara_sys::implemented_size::<tutti_ara_sys::ARADocumentControllerInterface>(
        "storeObjectsToArchive",
    );
    unsafe { ara_test_set_dc_struct_size(required - 4) };
    let failed = init
        .create_controller(
            plug.main,
            builder().build(),
            &tutti_ara::DocumentProperties::new(),
        )
        .unwrap_err();
    assert_eq!(
        failed.error().kind(),
        ErrorKind::Malformed,
        "{}",
        failed.error()
    );
    // The abandoned controller does not pin the initialization: the app's last hold ends it.
    drop(failed);
    assert_eq!(
        unsafe { ara_test_uninit_count() },
        0,
        "the app still holds it"
    );
    drop(init);
    assert_eq!(unsafe { ara_test_uninit_count() }, 1);
}

#[test]
fn deactivation_and_access_follow_the_order_the_header_gives() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut edit = controller.edit().unwrap();
    // A modification with a region is not deactivated, a source with an active modification neither.
    assert_eq!(
        edit.set_audio_modification_deactivated(MODIFICATION, true)
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    assert_eq!(
        edit.set_audio_source_deactivated(SOURCE, true)
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    edit.destroy_playback_region(REGION).unwrap();
    edit.set_audio_modification_deactivated(MODIFICATION, true)
        .unwrap();
    edit.set_audio_source_deactivated(SOURCE, true).unwrap();
    drop(edit);
    assert_eq!(
        controller.enable_samples_access(SOURCE).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let mut edit = controller.edit().unwrap();
    // The source comes back before its modification.
    assert_eq!(
        edit.set_audio_modification_deactivated(MODIFICATION, false)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    edit.set_audio_source_deactivated(SOURCE, false).unwrap();
    edit.set_audio_modification_deactivated(MODIFICATION, false)
        .unwrap();
}

#[test]
fn source_shape_changes_only_while_access_is_disabled() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let longer = tutti_ara::AudioSourceProperties::new(
        pid("src"),
        tutti_units::Samples::new(96_000),
        tutti_units::SampleRate::new(48_000.0).unwrap(),
        tutti_ara::tutti_buffers::ChannelCount::STEREO,
    );
    controller.enable_samples_access(SOURCE).unwrap();
    {
        let mut edit = controller.edit().unwrap();
        assert_eq!(
            edit.update_audio_source(SOURCE, &longer)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
    }
    controller.disable_samples_access(SOURCE).unwrap();
    let mut edit = controller.edit().unwrap();
    edit.update_audio_source(SOURCE, &longer).unwrap();
    drop(edit);
    let enables = lines("enableAudioSourceSamplesAccess");
    assert_eq!(
        enables
            .iter()
            .map(|l| field(l, "enable"))
            .collect::<Vec<_>>(),
        ["1", "0"]
    );
    assert_eq!(
        field(&lines("updateAudioSourceProperties")[0], "sampleCount"),
        "96000"
    );
}

#[test]
fn a_region_with_flags_the_factory_does_not_list_is_unsupported() {
    let plug = plug();
    unsafe { ara_test_set_transformation_flags(0) };
    let (_init, mut controller) = graph(&plug);
    let mut edit = controller.edit().unwrap();
    let properties = PlaybackRegionProperties::new(
        SEQUENCE,
        range::<ModificationTime>(0.0, 1.0),
        range::<PlaybackTime>(2.0, 1.0),
    )
    .with_transformation(tutti_ara::TransformationFlags::TIMESTRETCH);
    let error = edit
        .update_playback_region(REGION, &properties)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
}

#[test]
fn the_structs_the_host_fills_carry_the_size_of_the_fields_the_binding_writes() {
    use tutti_ara_sys as sys;
    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().build());
    let created = &lines("createDocumentController")[0];
    assert_eq!(
        field(created, "props_struct_size"),
        sys::implemented_size::<sys::ARADocumentProperties>("name").to_string()
    );
    assert_eq!(
        field(created, "host_struct_size"),
        sys::implemented_size::<sys::ARADocumentControllerHostInstance>(
            "playbackControllerInterface"
        )
        .to_string()
    );
    let mut edit = controller.edit().unwrap();
    edit.create_musical_context(CONTEXT, &MusicalContextProperties::new())
        .unwrap();
    edit.create_region_sequence(SEQUENCE, &RegionSequenceProperties::new(CONTEXT))
        .unwrap();
    edit.create_audio_source(SOURCE, &source_properties("src"))
        .unwrap();
    edit.create_audio_modification(
        MODIFICATION,
        SOURCE,
        &AudioModificationProperties::new(pid("mod")),
    )
    .unwrap();
    edit.create_playback_region(
        REGION,
        MODIFICATION,
        &PlaybackRegionProperties::new(
            SEQUENCE,
            range::<ModificationTime>(0.0, 1.0),
            range::<PlaybackTime>(0.0, 1.0),
        ),
    )
    .unwrap();
    drop(edit);
    let size = |name: &str| field(&lines(name)[0], "struct_size");
    assert_eq!(
        size("createMusicalContext"),
        sys::implemented_size::<sys::ARAMusicalContextProperties>("color").to_string()
    );
    assert_eq!(
        size("createRegionSequence"),
        sys::implemented_size::<sys::ARARegionSequenceProperties>("color").to_string()
    );
    assert_eq!(
        size("createAudioSource"),
        sys::implemented_size::<sys::ARAAudioSourceProperties>("channelArrangement").to_string()
    );
    assert_eq!(
        size("createAudioModification"),
        sys::implemented_size::<sys::ARAAudioModificationProperties>("persistentID").to_string()
    );
    assert_eq!(
        size("createPlaybackRegion"),
        sys::implemented_size::<sys::ARAPlaybackRegionProperties>("color").to_string()
    );
}

#[test]
fn a_clean_close_with_access_enabled_destroys_the_plug_ins_readers_first_and_counts_no_stale_ref() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    configure(&mut controller, "hold_readers 1\n");
    controller.enable_samples_access(SOURCE).unwrap();
    assert_eq!(
        unsafe { ara_test_held_readers() },
        1,
        "the plug-in made its reader"
    );
    let counts = controller.close(plug.main).unwrap();
    assert_eq!(unsafe { ara_test_held_readers() }, 0, "and destroyed it");
    assert_eq!(counts.stale_refs, 0, "{counts:?}");
    assert_eq!(counts.late_calls, 0);
    let names = names();
    let at = |name: &str| {
        names
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("{name}: {names:?}"))
    };
    assert!(
        at("enableAudioSourceSamplesAccess") < at("destroyAudioSource"),
        "access is disabled before the source is destroyed: {names:?}"
    );
}

#[test]
fn a_pending_dirty_record_of_an_object_the_host_destroys_is_dropped_and_a_live_one_stays() {
    use tutti_ara::{Event, ModelUpdate};

    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().with_model_updates().build());
    {
        let mut edit = controller.edit().unwrap();
        edit.create_musical_context(CONTEXT, &MusicalContextProperties::new())
            .unwrap();
        edit.create_region_sequence(SEQUENCE, &RegionSequenceProperties::new(CONTEXT))
            .unwrap();
        edit.create_audio_source(SOURCE, &source_properties("src"))
            .unwrap();
        edit.create_audio_modification(
            MODIFICATION,
            SOURCE,
            &AudioModificationProperties::new(pid("mod")),
        )
        .unwrap();
        edit.create_playback_region(
            REGION,
            MODIFICATION,
            &PlaybackRegionProperties::new(
                SEQUENCE,
                range::<ModificationTime>(0.0, 1.0),
                range::<PlaybackTime>(0.0, 1.0),
            ),
        )
        .unwrap();
    }
    configure(
        &mut controller,
        "notify source 1 0 0 0 0\nnotify region 1 0 0 0 0\n",
    );
    controller.notify_model_updates().unwrap();
    // The host destroys the region before it drains the events.
    {
        let mut edit = controller.edit().unwrap();
        edit.destroy_playback_region(REGION).unwrap();
    }
    let events: Vec<Event> = controller.events().collect();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(
        matches!(events[0], Event::ModelUpdate(ModelUpdate::AudioSource { id, .. }) if id == SOURCE)
    );
}

#[test]
fn an_edit_dropped_during_an_unwind_ends_its_cycle() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _edit = controller.edit().unwrap();
        panic!("the app failed inside an edit cycle");
    }));
    assert!(result.is_err());
    assert_eq!(names(), ["beginEditing", "endEditing"]);
    // The cycle is over: another one opens.
    controller.edit().unwrap().finish();
}

fn arrangement_source(
    id: &str,
    channels: u16,
    arrangement: tutti_ara::ChannelArrangement,
) -> tutti_ara::AudioSourceProperties<'_> {
    tutti_ara::AudioSourceProperties::new(
        pid(id),
        tutti_units::Samples::new(48_000),
        tutti_units::SampleRate::new(48_000.0).unwrap(),
        tutti_ara::tutti_buffers::ChannelCount::from_count(channels),
    )
    .with_channel_arrangement(arrangement)
}

#[test]
fn a_clap_ambisonic_arrangement_is_checked_and_reaches_the_plug_in_as_two_words() {
    use tutti_ara::{ChannelArrangement, ClapAmbisonic};
    // CLAP's ordering is FuMa 0 or ACN 1, its normalization MaxN 0, SN3D 1, N3D 2, SN2D 3 or N2D 4.
    for ordering in 0..4 {
        for normalization in 0..7 {
            assert_eq!(
                ClapAmbisonic::new(ordering, normalization).map(ClapAmbisonic::get),
                (ordering <= 1 && normalization <= 4).then_some((ordering, normalization)),
                "{ordering} {normalization}"
            );
        }
    }
    let plug = plug();
    let init = plug
        .factory(tutti_ara::Companion::Clap)
        .initialize(
            plug.main,
            tutti_ara::Generation::V2_3Final,
            tutti_ara::AssertMode::Count,
        )
        .unwrap();
    let mut controller = plug.controller(&init, builder().build());
    let mut edit = controller.edit().unwrap();
    // Order 1 ambisonics: (1 + 1)^2 = 4 channels, ACN ordering (1) and SN3D normalization (1).
    edit.create_audio_source(
        SOURCE,
        &arrangement_source(
            "ambi",
            4,
            ChannelArrangement::ClapAmbisonic(ClapAmbisonic::new(1, 1).unwrap()),
        ),
    )
    .unwrap();
    let created = &lines("createAudioSource")[0];
    // `kARAChannelArrangementCLAPAmbisonicInfo` is 5.
    assert_eq!(field(created, "arrangementType"), "5");
    let data = &lines("arrangementData")[0];
    assert_eq!(field(data, "ambisonic"), "1,1");
    assert_eq!(
        field(data, "aligned"),
        "1",
        "the plug-in reads aligned words"
    );
    // A CLAP channel map is `kARAChannelArrangementCLAPChannelMap`, 4: one byte per channel.
    edit.create_audio_source(
        AudioSourceId::new(2),
        &arrangement_source("map", 3, ChannelArrangement::ClapMap(vec![0, 1, 2])),
    )
    .unwrap();
    assert_eq!(
        field(&lines("createAudioSource")[1], "arrangementType"),
        "4"
    );
    assert_eq!(field(&lines("arrangementData")[1], "map"), "0,1,2");
}

#[test]
fn a_core_audio_layout_reaches_the_plug_in_as_a_tag_that_fits_the_source() {
    use tutti_ara::ChannelArrangement;
    // `kAudioChannelLayoutTag_MPEG_5_1_A`: the number 121 above, six channels below.
    const MPEG_5_1_A: u32 = (121 << 16) | 6;
    let plug = plug();
    let init = plug
        .factory(tutti_ara::Companion::Au)
        .initialize(
            plug.main,
            tutti_ara::Generation::V2_3Final,
            tutti_ara::AssertMode::Count,
        )
        .unwrap();
    let mut controller = plug.controller(&init, builder().build());
    let mut edit = controller.edit().unwrap();
    for (channels, tag) in [
        // Another number of channels, then the tags that say to look at the descriptions and at the bitmap.
        (2, MPEG_5_1_A),
        (6, 6),
        (6, (1 << 16) | 6),
    ] {
        let source = arrangement_source("layout", channels, ChannelArrangement::CoreAudio(tag));
        let error = edit.create_audio_source(SOURCE, &source).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{tag:#x}: {error}");
    }
    assert!(lines("createAudioSource").is_empty());
    let source = arrangement_source("layout", 6, ChannelArrangement::CoreAudio(MPEG_5_1_A));
    edit.create_audio_source(SOURCE, &source).unwrap();
    // `kARAChannelArrangementCoreAudioChannelLayout` is 2.
    let created = &lines("createAudioSource")[0];
    assert_eq!(field(created, "arrangementType"), "2");
    let data = &lines("arrangementData")[0];
    assert_eq!(field(data, "layout"), format!("{MPEG_5_1_A},0,0"));
    assert_eq!(field(data, "aligned"), "1");
}

#[test]
fn a_channel_arrangement_of_another_companion_api_is_refused_before_the_plug_in() {
    use tutti_ara::{ChannelArrangement, ClapAmbisonic};
    let plug = plug();
    let init = plug.initialize(); // a VST 3 controller
    let mut controller = plug.controller(&init, builder().build());
    let mut edit = controller.edit().unwrap();
    for (id, arrangement) in [
        (
            "ambi",
            ChannelArrangement::ClapAmbisonic(ClapAmbisonic::new(1, 1).unwrap()),
        ),
        ("map", ChannelArrangement::ClapMap(vec![0, 1, 2, 3])),
        ("layout", ChannelArrangement::CoreAudio((108 << 16) | 4)),
    ] {
        let error = edit
            .create_audio_source(SOURCE, &arrangement_source(id, 4, arrangement))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{id}: {error}");
    }
    assert!(lines("createAudioSource").is_empty());
    // A VST 3 speaker arrangement is the data type of this controller: kARAChannelArrangementVST3SpeakerArrangement.
    edit.create_audio_source(
        SOURCE,
        &arrangement_source("vst3", 2, ChannelArrangement::Vst3(0b11)),
    )
    .unwrap();
    assert_eq!(
        field(&lines("createAudioSource")[0], "arrangementType"),
        "1"
    );
    assert_eq!(field(&lines("arrangementData")[0], "vst3"), "3");
}

#[test]
fn the_controllers_get_factory_is_asked_once_and_must_name_the_factory_that_made_it() {
    let plug = plug();
    let init = plug.initialize();
    let _controller = plug.controller(&init, builder().build());
    assert_eq!(lines("getFactory"), ["getFactory"]);
}

/// A controller whose `getFactory` answers as `mode` says (see `ara_test_set_get_factory`) is refused.
fn get_factory_refused(mode: i32) {
    let plug = plug();
    let init = plug.initialize();
    unsafe { ara_test_set_get_factory(mode) };
    let failed = init
        .create_controller(
            plug.main,
            builder().build(),
            &tutti_ara::DocumentProperties::new(),
        )
        .unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Malformed);
}

#[test]
fn a_controller_whose_get_factory_answers_nothing_is_malformed() {
    get_factory_refused(1);
}

#[test]
fn a_controller_whose_get_factory_answers_another_factory_is_malformed() {
    get_factory_refused(2);
}

#[test]
fn a_color_outside_zero_to_one_or_nan_is_refused_before_the_plug_in_and_one_inside_is_sent_as_it_is()
 {
    use tutti_ara::rgb::Rgb;

    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().build());
    unsafe { ara_test_log_clear() };
    let mut edit = controller.edit().unwrap();
    for components in [
        [-0.1, 0.0, 0.0],
        [0.0, 1.1, 0.0],
        [0.0, 0.0, f32::NAN],
        [f32::INFINITY, 0.0, 0.0],
    ] {
        let color = {
            let [r, g, b] = components;
            Rgb { r, g, b }
        };
        let error = edit
            .create_musical_context(CONTEXT, &MusicalContextProperties::new().with_color(color))
            .unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::InvalidInput,
            "{components:?}: {error}"
        );
    }
    assert_eq!(names(), ["beginEditing"]);
    edit.create_musical_context(
        CONTEXT,
        &MusicalContextProperties::new().with_color(Rgb {
            r: 0.25,
            g: 0.5,
            b: 1.0,
        }),
    )
    .unwrap();
    drop(edit);
    assert_eq!(
        field(&lines("createMusicalContext")[0], "color"),
        "0.25,0.5,1"
    );
}

#[test]
fn nothing_is_read_from_a_deactivated_source_or_modification() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    configure(
        &mut controller,
        "content source 1 10 1 1 1 -1 0\ncontent modification 1 10 1 1 1 -1 0\n\
         algorithms 1\nalgorithm 0 auto Automatic\n",
    );
    // Confirmed while active: the reader is refused all the same.
    let of_source = controller.content::<Note, _>(SOURCE).unwrap();
    let of_modification = controller.content::<Note, _>(MODIFICATION).unwrap();
    assert!(of_source.is_some() && of_modification.is_some());
    let mut edit = controller.edit().unwrap();
    edit.destroy_playback_region(REGION).unwrap();
    edit.set_audio_modification_deactivated(MODIFICATION, true)
        .unwrap();
    edit.set_audio_source_deactivated(SOURCE, true).unwrap();
    drop(edit);
    let index = controller
        .processing_algorithms()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .0;
    unsafe { ara_test_log_clear() };
    let refused = [
        controller.content::<Note, _>(SOURCE).map(|_| ()),
        controller.content::<Note, _>(MODIFICATION).map(|_| ()),
        controller
            .content_reader(of_source.unwrap(), None)
            .map(|_| ()),
        controller
            .content_reader(of_modification.unwrap(), None)
            .map(|_| ()),
        controller.analysis_incomplete::<Note>(SOURCE).map(|_| ()),
        controller.request_analysis(SOURCE, &[ContentTypeId::Notes]),
        controller.edit().unwrap().request_algorithm(SOURCE, index),
    ];
    for result in refused {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidInput);
    }
    let names = names();
    assert_eq!(
        names
            .iter()
            .filter(|name| !name.ends_with("Editing") && *name != "getProcessingAlgorithmsCount")
            .collect::<Vec<_>>(),
        Vec::<&String>::new()
    );
}

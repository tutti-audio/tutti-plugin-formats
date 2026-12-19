//! The plugin side of the draft extensions: each call reaches the plugin as the header says, and the
//! binding's argument checks refuse before the plugin is called.

use tutti_clap::ErrorKind;
use tutti_clap::events::{Event, EventBody, NoteAddress, NoteId, PortIndex, RawEvent, space};
use tutti_clap::ext::audio_ports::{Direction, PortType};
use tutti_clap::ext::configurable_audio_ports::PortDetails;
use tutti_clap::ext::gui::{Embedding, WindowApi};
use tutti_clap::ext::mini_curve_display::{CurveData, CurveKind};
use tutti_clap::ext::params::{ParamInfo, ParamInfoFlags};
use tutti_clap::ext::project_location::{LocationKind, ProjectLocationElement, TrackKind};
use tutti_clap::ext::resource_directory::DirectoryAccess;
use tutti_clap::ext::triggers::{TriggerEvent, TriggerInfoFlags};
use tutti_clap::ext::tuning::TuningEvent;
use tutti_clap::ext::undo::UndoDeltaProperties;
use tutti_clap::host::{Host, HostExtensions};
use tutti_clap::id::Id;
use tutti_clap::process::OutEvents;
use tutti_clap::rgb::RGBA8;
use tutti_clap_test_plugin::drafts::{TRIGGER_COOKIE, ext, fault, kind, mode, op};
use tutti_clap_test_plugin::kind as base_kind;
use tutti_events::Events;
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{ParamId, Samples};

use crate::events::{at, block, event};
use crate::fixture::{FRAMES, INSTRUMENT, Lib, activate, host, make_with};
use crate::host_side::pack;
use crate::process::start;

fn rig() -> (Lib, tutti_clap::plugin::Plugin) {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    let plugin = make_with(&lib, &host(), INSTRUMENT, None);
    (lib, plugin)
}

fn param(id: u32, flags: ParamInfoFlags) -> ParamInfo {
    ParamInfo {
        id: ParamId::new(id),
        flags,
        cookie: None,
        name: "p".into(),
        module: String::new(),
        min_value: 0.0,
        max_value: 1.0,
        default_value: 0.0,
    }
}

fn only(lib: &Lib, kind: u32) -> tutti_clap_test_plugin::Record {
    let mut found = lib.of_kind(kind);
    assert_eq!(found.len(), 1, "one record of kind {kind}");
    found.remove(0)
}

#[test]
fn a_plugin_without_a_draft_has_no_view_of_it() {
    let lib = Lib::plain();
    lib.set_draft_exts(0);
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    assert!(plugin.octave_number().is_none());
    assert!(plugin.triggers().is_none());
    assert!(plugin.webview().is_none());
    assert!(plugin.flush_events().is_none());
    assert!(plugin.undo_context().is_none());
}

#[test]
fn extensible_ports_are_added_and_removed_as_asked_and_a_mismatch_never_reaches_the_plugin() {
    let (lib, mut plugin) = rig();
    let mut ports = plugin.extensible_audio_ports().unwrap();
    ports
        .add_port(
            Direction::Input,
            2,
            Some(PortType::Stereo),
            PortDetails::None,
        )
        .unwrap();
    let r = only(&lib, kind::D_ADD_PORT);
    assert_eq!((r.i[0], r.i[1], r.i[2], r.i[3]), (1, 2, pack(b"stereo"), 0));
    ports.remove_port(Direction::Output, 3).unwrap();
    let r = only(&lib, kind::D_REMOVE_PORT);
    assert_eq!((r.i[0], r.i[1]), (0, 3));
    // Details of another type: refused before the plugin.
    let mismatch = ports
        .add_port(
            Direction::Input,
            2,
            Some(PortType::Stereo),
            PortDetails::Surround(&[1, 2]),
        )
        .unwrap_err();
    assert_eq!(mismatch.kind(), ErrorKind::InvalidInput);
    assert!(lib.of_kind(kind::D_ADD_PORT).is_empty());
    lib.set_draft_fault(fault::PORTS_REFUSE);
    let refused = ports.remove_port(Direction::Input, 0).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Refused);
}

#[test]
fn flush_events_runs_inactive_and_on_the_audio_thread_and_delivers_the_events() {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let item = [at(
        0,
        event(EventBody::Tuning(TuningEvent {
            port_index: None,
            channel: MidiChannel::new(5),
            tuning_id: Id::new(3).unwrap(),
        })),
    )];
    let mut out = OutEvents::with_capacity(4, 0);
    plugin
        .flush_events()
        .unwrap()
        .flush(Events::new(&item, Samples::new(8)).unwrap(), &mut out)
        .unwrap();
    let records = lib.records();
    let r = records.iter().find(|r| r.kind == kind::D_FLUSH).unwrap();
    assert_eq!((r.i[0], r.i[1]), (1, 1));
    let seen = records.iter().find(|r| r.kind == kind::D_EVENT).unwrap();
    assert_eq!(
        (seen.i[0], seen.i[1], seen.i[2], seen.i[5], seen.i[6]),
        (2, 0, 3, -1, 5),
        "space 2, the tuning 3, every port, channel 5"
    );
    let (_plugin, mut processor) = activate(plugin);
    let mut audio = start(&mut processor, &lib);
    audio
        .flush_events()
        .unwrap()
        .flush(Events::new(&[], Samples::new(8)).unwrap(), &mut out)
        .unwrap();
    assert_eq!(only(&lib, kind::D_FLUSH).i[0], 0);
}

#[test]
fn the_gain_adjustment_is_read_on_the_audio_thread() {
    let (lib, plugin) = rig();
    let (_plugin, mut processor) = activate(plugin);
    let mut audio = start(&mut processor, &lib);
    let gain = audio.gain_adjustment_metering().unwrap().get();
    assert_eq!(gain, -3.5);
}

#[test]
fn the_octave_reaches_the_plugin_and_an_origin_is_none_when_the_plugin_has_none() {
    let (lib, mut plugin) = rig();
    plugin.octave_number().unwrap().set_note60_octave(-2);
    assert_eq!(only(&lib, kind::D_OCTAVE).i[0], -2);
    let mut origin = plugin.params_origin().unwrap();
    assert_eq!(
        origin.get(&param(5, ParamInfoFlags::empty())).unwrap(),
        Some(0.25)
    );
    assert_eq!(
        origin.get(&param(6, ParamInfoFlags::empty())).unwrap(),
        None
    );
}

#[test]
fn an_origin_keeps_the_rules_of_params_origin_h() {
    let (_lib, mut plugin) = rig();
    let mut origin = plugin.params_origin().unwrap();
    let stepped = |id, max| {
        let mut info = param(id, ParamInfoFlags::IS_STEPPED);
        info.max_value = max;
        info
    };
    let kind_of = |result: Result<Option<f64>, tutti_clap::Error>| result.unwrap_err().kind();
    assert_eq!(
        kind_of(origin.get(&param(
            5,
            ParamInfoFlags::IS_ENUM | ParamInfoFlags::IS_STEPPED
        ))),
        ErrorKind::InvalidInput,
        "the host does not ask for an enum parameter"
    );
    assert_eq!(
        kind_of(origin.get(&param(8, ParamInfoFlags::empty()))),
        ErrorKind::Refused,
        "7.5 is outside [0, 1]"
    );
    assert_eq!(
        kind_of(origin.get(&param(11, ParamInfoFlags::empty()))),
        ErrorKind::Refused,
        "NaN is no value"
    );
    assert_eq!(
        kind_of(origin.get(&stepped(9, 4.0))),
        ErrorKind::Refused,
        "0.5 is not an integer for a stepped parameter"
    );
    assert_eq!(origin.get(&stepped(10, 4.0)).unwrap(), Some(3.0));
    assert_eq!(
        origin.get(&param(12, ParamInfoFlags::empty())).unwrap(),
        Some(0.75),
        "a plain parameter takes any value in range"
    );
}

#[test]
fn the_project_location_is_the_path_the_app_gave_and_a_track_needs_its_kind() {
    let (lib, mut plugin) = rig();
    let project = ProjectLocationElement {
        kind: LocationKind::Project,
        track_kind: None,
        index: None,
        id: "p".into(),
        name: "Song".into(),
        color: None,
    };
    let track = ProjectLocationElement {
        kind: LocationKind::Track,
        track_kind: Some(TrackKind::AudioTrack),
        index: Some(4),
        id: "t4".into(),
        name: "Bass".into(),
        color: Some(RGBA8::new(1, 2, 3, 255)),
    };
    let mut location = plugin.project_location().unwrap();
    location.set(&[project.clone(), track.clone()]).unwrap();
    let records = lib.records();
    let count = records.iter().find(|r| r.kind == kind::D_LOCATION).unwrap();
    assert_eq!(count.i[0], 2);
    let elements: Vec<_> = records
        .iter()
        .filter(|r| r.kind == kind::D_LOCATION_ELEMENT)
        .collect();
    let (first, second) = (&elements[0], &elements[1]);
    assert_eq!(
        (first.i[0], first.i[1], first.i[2], first.i[4], first.i[5]),
        (0, 1, 0, pack(b"p"), pack(b"Song"))
    );
    assert_eq!(
        (
            second.i[0],
            second.i[1],
            second.i[2],
            second.i[3],
            second.i[6]
        ),
        (3, 3, 2, 4, 0xFF01_0203),
        "HAS_INDEX | HAS_COLOR, a track, an audio track, index 4, argb"
    );
    let bad = ProjectLocationElement {
        track_kind: None,
        ..track.clone()
    };
    assert_eq!(
        location.set(&[bad]).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let stray = ProjectLocationElement {
        track_kind: Some(TrackKind::MasterTrack),
        ..project
    };
    assert_eq!(
        location.set(&[stray]).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let long = ProjectLocationElement {
        name: "n".repeat(256),
        ..track
    };
    assert_eq!(
        location.set(&[long]).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(
        lib.of_kind(kind::D_LOCATION).is_empty(),
        "none of the three reached the plugin"
    );
}

#[test]
fn the_resource_directory_takes_an_absolute_path_and_lists_the_plugins_files() {
    let (lib, mut plugin) = rig();
    let mut dir = plugin.resource_directory().unwrap();
    // Absolute on the target OS: a drive-less "/res" is relative on Windows.
    let shared = if cfg!(windows) {
        r"C:\res\shared"
    } else {
        "/res/shared"
    };
    dir.set_directory(Some(std::path::Path::new(shared)), DirectoryAccess::Shared)
        .unwrap();
    let r = only(&lib, kind::D_RESOURCE_SET);
    assert_eq!((r.i[0], r.i[1]), (pack(shared.as_bytes()), 1));
    dir.set_directory(None, DirectoryAccess::Exclusive).unwrap();
    let r = only(&lib, kind::D_RESOURCE_SET);
    assert_eq!((r.i[0], r.i[1]), (-1, 0));
    let relative = dir
        .set_directory(Some(std::path::Path::new("res")), DirectoryAccess::Shared)
        .unwrap_err();
    assert_eq!(relative.kind(), ErrorKind::InvalidInput);
    assert!(lib.of_kind(kind::D_RESOURCE_SET).is_empty());
    dir.collect(true);
    assert_eq!(only(&lib, kind::D_RESOURCE_COLLECT).i[0], 1);
    let files = dir.files();
    assert_eq!(files.len(), 2);
    let paths: Vec<_> = files.collect::<Result<_, _>>().unwrap();
    assert_eq!(
        paths,
        [std::path::PathBuf::from("a/one.wav"), "b.wav".into()]
    );
}

#[test]
fn a_resource_path_that_leaves_the_directory_or_is_not_text_is_an_error_and_a_long_one_is_read() {
    let (lib, mut plugin) = rig();
    let mut dir = plugin.resource_directory().unwrap();
    for (fault, kind) in [
        (fault::FILE_TRAVERSAL, ErrorKind::Malformed),
        (fault::FILE_ABSOLUTE, ErrorKind::Malformed),
        (fault::FILE_NOT_UTF8, ErrorKind::Malformed),
    ] {
        lib.set_draft_fault(fault);
        let mut files = dir.files();
        assert!(files.next().unwrap().is_ok(), "the first file is fine");
        assert_eq!(files.next().unwrap().unwrap_err().kind(), kind);
        assert!(files.next().is_none());
        assert!(files.next().is_none(), "fused");
    }
    // The plugin has no third file: its -1 is a refusal, distinct from the two above.
    lib.set_draft_fault(0);
    let mut files = dir.files();
    files.next();
    files.next();
    assert!(files.next().is_none());
    lib.set_draft_fault(fault::FILE_LONG);
    let long = dir.files().nth(1).unwrap().unwrap();
    assert_eq!(long.to_str().unwrap(), "x".repeat(600));
}

#[test]
fn the_triggers_are_one_iterator_that_knows_its_length_and_names_a_refused_index() {
    let (lib, mut plugin) = rig();
    let mut triggers = plugin.triggers().unwrap();
    let all = triggers.iter();
    assert_eq!(all.len(), 2);
    let infos: Vec<_> = all.collect::<Result<_, _>>().unwrap();
    assert_eq!(infos[0].id, Id::new(10).unwrap());
    assert_eq!(
        infos[0].flags,
        TriggerInfoFlags::IS_AUTOMATABLE_PER_KEY | TriggerInfoFlags::IS_AUTOMATABLE_PER_CHANNEL
    );
    assert!(infos[0].cookie.is_some());
    assert_eq!(
        (infos[0].name.as_str(), infos[0].module.as_str()),
        ("Hit", "voice/hit")
    );
    assert_eq!((infos[1].id, infos[1].cookie), (Id::new(11).unwrap(), None));
    lib.set_draft_fault(fault::TRIGGER_REFUSES_SECOND);
    let mut results = triggers.iter();
    assert!(results.next().unwrap().is_ok());
    assert_eq!(results.len(), 1);
    assert_eq!(
        results.next().unwrap().unwrap_err().kind(),
        ErrorKind::Malformed
    );
    assert!(results.next().is_none());
    assert!(results.next().is_none(), "fused");
    lib.set_draft_fault(fault::TRIGGER_INVALID_ID);
    assert_eq!(
        triggers.iter().next().unwrap().unwrap_err().kind(),
        ErrorKind::Malformed
    );
}

fn trigger_address() -> NoteAddress {
    NoteAddress {
        note_id: NoteId::new(4),
        port_index: PortIndex::new(0),
        channel: MidiChannel::new(2),
        key: NoteNumber::new(61),
    }
}

#[test]
fn a_trigger_event_carries_its_cookie_until_a_rescan_all_ends_the_trigger_epoch() {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    let host: Host = host().offer(HostExtensions::TRIGGERS | HostExtensions::PARAMS);
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    let cookie = plugin
        .triggers()
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .unwrap()
        .cookie;
    let trigger = TriggerEvent {
        trigger_id: Id::new(10).unwrap(),
        cookie,
        address: trigger_address(),
    };
    let send = |plugin: &mut tutti_clap::plugin::Plugin, body: TriggerEvent| {
        let items = [at(
            1,
            Event {
                body: EventBody::Trigger(body),
                ..event(EventBody::Trigger(body))
            },
        )];
        let mut out = OutEvents::with_capacity(4, 0);
        plugin
            .flush_events()
            .unwrap()
            .flush(Events::new(&items, Samples::new(8)).unwrap(), &mut out)
            .unwrap();
        only(&lib, kind::D_EVENT)
    };
    let seen = send(&mut plugin, trigger);
    assert_eq!((seen.i[0], seen.i[1], seen.i[2]), (1, 0, 10));
    assert_eq!(
        seen.i[3], TRIGGER_COOKIE as i64,
        "the plugin's own cookie came back"
    );
    assert_eq!((seen.i[4], seen.i[5], seen.i[6], seen.i[7]), (4, 0, 2, 61));
    // A parameter rescan does not touch the trigger epoch.
    lib.host_call(1, tutti_clap_test_plugin::op::PARAMS_RESCAN, 2);
    assert_eq!(send(&mut plugin, trigger).i[3], TRIGGER_COOKIE as i64);
    // A rescan of the triggers' info does not either; ALL does.
    lib.host_call(1, op::TRIGGERS_RESCAN, 1);
    assert_eq!(send(&mut plugin, trigger).i[3], TRIGGER_COOKIE as i64);
    lib.host_call(1, op::TRIGGERS_RESCAN, 2);
    assert_eq!(
        send(&mut plugin, trigger).i[3],
        0,
        "the cookie of an ended epoch is null"
    );
    // A parameter cookie is no trigger cookie.
    let param = plugin
        .params()
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .unwrap()
        .cookie;
    assert_eq!(
        send(
            &mut plugin,
            TriggerEvent {
                cookie: param,
                ..trigger
            }
        )
        .i[3],
        0
    );
    // The scan after the rescan issues a cookie of the new epoch.
    let fresh = plugin
        .triggers()
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .unwrap()
        .cookie;
    assert_eq!(
        send(
            &mut plugin,
            TriggerEvent {
                cookie: fresh,
                ..trigger
            }
        )
        .i[3],
        TRIGGER_COOKIE as i64
    );
}

#[test]
fn the_draft_events_a_plugin_pushes_come_back_raw_and_decode_to_their_types() {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    let plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let (_plugin, mut processor) = activate(plugin);
    lib.set_draft_mode(mode::PUSH_DRAFT_OUT);
    let mut out = OutEvents::with_capacity(8, 256);
    let mut audio = start(&mut processor, &lib);
    block(&mut audio, FRAMES, &[], Some(&mut out)).unwrap();
    let results: Vec<_> = lib
        .of_kind(base_kind::PUSH_RESULT)
        .iter()
        .map(|r| r.i[0])
        .collect();
    assert_eq!(results, [1, 1]);
    let events: Vec<_> = out.iter().collect();
    assert_eq!(events.len(), 2);
    let EventBody::Raw(trigger) = events[0].value.body else {
        panic!("a raw trigger")
    };
    assert_eq!(
        (trigger.space_id(), trigger.type_id()),
        (space::TRIGGERS, 0)
    );
    let decoded = TriggerEvent::try_from(&trigger).unwrap();
    assert_eq!(decoded.trigger_id, Id::new(10).unwrap());
    assert_eq!(
        decoded.cookie, None,
        "the plugin's pointer is never exposed"
    );
    assert_eq!(decoded.address, trigger_address());
    let EventBody::Raw(tuning) = events[1].value.body else {
        panic!("a raw tuning")
    };
    assert_eq!(
        TuningEvent::try_from(&tuning).unwrap(),
        TuningEvent {
            port_index: None,
            channel: MidiChannel::new(5),
            tuning_id: Id::new(3).unwrap(),
        }
    );
    assert!(TuningEvent::try_from(&trigger).is_err(), "another space");
}

#[test]
fn a_draft_event_cannot_be_made_raw() {
    assert!(RawEvent::new(space::TRIGGERS, 0, &[0; 24]).is_none());
    assert!(RawEvent::new(space::TUNING, 0, &[0; 8]).is_none());
    assert!(RawEvent::new(7, 0, &[0; 8]).is_some());
}

#[test]
fn a_tuning_change_reaches_the_plugin() {
    let (lib, mut plugin) = rig();
    plugin.tuning().unwrap().changed();
    assert_eq!(lib.of_kind(kind::D_TUNING_CHANGED).len(), 1);
}

#[test]
fn undo_deltas_are_read_and_applied_and_the_context_needs_a_subscription() {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    let host = host().offer(HostExtensions::UNDO);
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    let mut delta = plugin.undo_delta().unwrap();
    assert_eq!(
        delta.delta_properties(),
        UndoDeltaProperties {
            has_delta: true,
            are_deltas_persistent: true,
            format_version: Some(Id::new(7).unwrap()),
        }
    );
    assert!(
        delta
            .can_use_delta_format_version(Id::new(7).unwrap())
            .unwrap()
    );
    assert!(
        !delta
            .can_use_delta_format_version(Id::new(8).unwrap())
            .unwrap()
    );
    delta.undo(Id::new(7).unwrap(), b"abcdefghij").unwrap();
    delta.redo(Id::new(7).unwrap(), b"").unwrap();
    let records = lib.of_kind(kind::D_UNDO_DELTA);
    assert_eq!(
        (records[0].i[0], records[0].i[1], records[0].i[2]),
        (0, 7, 10)
    );
    assert_eq!(records[0].i[3], pack(b"abcdefgh"));
    assert_eq!((records[1].i[0], records[1].i[2]), (1, 0));
    lib.set_draft_fault(fault::UNDO_REFUSES);
    assert_eq!(
        delta.undo(Id::new(7).unwrap(), b"x").unwrap_err().kind(),
        ErrorKind::Refused
    );
    let mut context = plugin.undo_context().unwrap();
    assert_eq!(
        context.set_can_undo(true).unwrap_err().kind(),
        ErrorKind::Refused
    );
    assert!(
        lib.of_kind(kind::D_UNDO_CONTEXT).is_empty(),
        "not subscribed, not called"
    );
    lib.host_call(1, op::UNDO_WANTS_CONTEXT, 1);
    context.set_can_undo(true).unwrap();
    context.set_redo_name(Some("Paint")).unwrap();
    context.set_undo_name(None).unwrap();
    let records = lib.of_kind(kind::D_UNDO_CONTEXT);
    assert_eq!((records[0].i[0], records[0].i[1]), (0, 1));
    assert_eq!((records[1].i[0], records[1].i[2]), (3, pack(b"Paint")));
    assert_eq!((records[2].i[0], records[2].i[2]), (2, -1));
    assert_eq!(
        context.set_redo_name(Some("a\0b")).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    lib.host_call(1, op::UNDO_WANTS_CONTEXT, 0);
    assert_eq!(
        context.set_can_redo(true).unwrap_err().kind(),
        ErrorKind::Refused
    );
}

#[test]
fn the_webview_gives_its_uri_whole_streams_a_resource_and_receives_messages() {
    let (lib, mut plugin) = rig();
    let mut view = plugin.webview().unwrap();
    assert_eq!(view.uri().as_deref(), Some("http://app.local/ui"));
    let asked = lib.of_kind(kind::D_WEBVIEW_URI);
    assert_eq!(
        asked.iter().map(|r| (r.i[0], r.i[1])).collect::<Vec<_>>(),
        [(0, 1), (20, 0)],
        "capacity 0 with a null buffer first, then exactly the length with the NUL"
    );
    lib.set_draft_fault(fault::URI_LENGTH_CHANGES);
    assert_eq!(
        view.uri(),
        None,
        "the second answer is longer than the buffer"
    );
    let mut mime = [0u8; 16];
    let mut data = Vec::new();
    assert_eq!(
        view.resource("/index.html", &mut mime, &mut data),
        Some("text/html")
    );
    assert_eq!(data, b"<b>hi</b>");
    let mut tiny = [0u8; 4];
    assert_eq!(
        view.resource("/index.html", &mut tiny, &mut Vec::new()),
        None
    );
    lib.records();
    assert_eq!(
        view.resource("index.html", &mut mime, &mut Vec::new()),
        None
    );
    assert!(
        lib.of_kind(kind::D_WEBVIEW_RESOURCE).is_empty(),
        "a relative path never reaches the plugin"
    );
    assert_eq!(view.resource("/missing", &mut mime, &mut Vec::new()), None);
    view.receive(b"hello world").unwrap();
    let r = only(&lib, kind::D_WEBVIEW_RECEIVE);
    assert_eq!((r.i[0], r.i[1]), (11, pack(b"hello wo")));
    lib.set_draft_fault(fault::WEBVIEW_REFUSES);
    assert_eq!(view.receive(b"x").unwrap_err().kind(), ErrorKind::Refused);
}

#[test]
fn the_mini_curve_is_rendered_only_while_observed_and_axis_names_are_one_iterator() {
    let (lib, mut plugin) = rig();
    let mut curve = plugin.mini_curve_display().unwrap();
    assert_eq!(curve.axis_names().len(), 2);
    let (mut a, mut b, mut c) = ([0u16; 4], [0u16; 3], [0u16; 2]);
    let mut curves = [
        CurveData {
            kind: CurveKind::Unspecified,
            values: &mut a,
        },
        CurveData {
            kind: CurveKind::Unspecified,
            values: &mut b,
        },
        CurveData {
            kind: CurveKind::Unspecified,
            values: &mut c,
        },
    ];
    let refused = curve.render(&mut curves).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::InvalidInput);
    assert!(
        lib.of_kind(kind::D_MINI_RENDER).is_empty(),
        "not observed, not called"
    );
    curve.set_observed(true);
    assert_eq!(only(&lib, kind::D_MINI_OBSERVED).i[0], 1);
    assert_eq!(
        curve.render(&mut curves).unwrap(),
        2,
        "the plugin has two curves"
    );
    assert_eq!(
        (curves[0].kind, curves[1].kind),
        (CurveKind::GainResponse, CurveKind::TimeSeries)
    );
    assert_eq!(a, [1, 2, 3, 4]);
    assert_eq!(b, [101, 102, 103]);
    assert_eq!(c, [0, 0], "the third was not rendered");
    let names = curve.axis_names();
    assert_eq!(names.len(), 2);
    let names: Vec<_> = names.collect::<Result<_, _>>().unwrap();
    assert_eq!((names[0].x.as_str(), names[0].y.as_str()), ("Hz", "dB"));
    assert_eq!((names[1].x.as_str(), names[1].y.as_str()), ("s", "amp"));
    lib.set_draft_fault(fault::AXIS_REFUSES_SECOND);
    let mut names = curve.axis_names();
    assert!(names.next().unwrap().is_ok());
    assert_eq!(
        names.next().unwrap().unwrap_err().kind(),
        ErrorKind::Refused
    );
    assert!(names.next().is_none());
    curve.set_observed(false);
    let mut one = [0u16; 1];
    let mut curves = [CurveData {
        kind: CurveKind::Unspecified,
        values: &mut one,
    }];
    assert!(curve.render(&mut curves).is_err(), "unobserved again");
}

#[test]
fn a_webview_gui_is_given_its_null_parent_and_other_guis_are_refused_it() {
    let (lib, mut plugin) = rig();
    let mut gui = plugin.gui().unwrap();
    gui.create(Some(WindowApi::Webview), Embedding::Embedded)
        .unwrap();
    assert_eq!(WindowApi::Webview.as_str(), "webview");
    assert!(!gui.set_scale(2.0).unwrap(), "a webview has logical sizes");
    gui.set_parent_webview().unwrap();
    let parents: Vec<_> = lib
        .of_kind(base_kind::GUI)
        .into_iter()
        .filter(|r| r.i[0] == tutti_clap_test_plugin::ui::gui_op::SET_PARENT)
        .collect();
    assert_eq!(parents.len(), 1);
    assert_eq!(
        (parents[0].i[1], parents[0].i[2]),
        (pack(b"webview"), 0),
        "the api, and a null pointer"
    );
    assert_eq!(
        gui.set_parent_webview().unwrap_err().kind(),
        ErrorKind::InvalidInput,
        "a second parent"
    );
    gui.destroy();
    assert_eq!(
        gui.create(Some(WindowApi::Webview), Embedding::Floating)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput,
        "a webview is embedded"
    );
    // The name "webview" is the webview, with the same rules.
    assert_eq!(WindowApi::from("webview"), WindowApi::Webview);
    gui.create(Some(WindowApi::from("webview")), Embedding::Embedded)
        .unwrap();
    assert!(!gui.set_scale(2.0).unwrap());
    gui.set_parent_webview().unwrap();
    gui.destroy();
    gui.create(Some(WindowApi::X11), Embedding::Embedded)
        .unwrap();
    assert_eq!(
        gui.set_parent_webview().unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

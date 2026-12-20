//! The draft extensions' host side: what a plugin's call becomes (a notice, a command, a count) and what the
//! host answers.

use tutti_clap::ErrorKind;
use tutti_clap::events::{SignatureNumber, TimeSignature};
use tutti_clap::ext::mini_curve_display::{CurveHints, CurveKind, MiniCurveChanged};
use tutti_clap::ext::resource_directory::{DirectoryAccess, DirectoryAccesses};
use tutti_clap::ext::transport_control::TransportRequest;
use tutti_clap::ext::triggers::{TriggerClear, TriggerRescan};
use tutti_clap::ext::tuning::{HostTuning, HostTuningPool, TuningInfo};
use tutti_clap::ext::undo::UndoEvent;
use tutti_clap::host::{Changed, HostEvent, HostExtensions, Hover, Requests};
use tutti_clap::id::Id;
use tutti_clap_test_plugin::drafts::{DRAFT_HOST_EXTS, ext, kind, mode, op};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_param::ParamId;
use tutti_units::{Beat, BeatDuration, Bpm, Losses, Samples};

use crate::events::block;
use crate::fixture::{FRAMES, INSTRUMENT, Lib, activate, host, make_with};
use crate::host_side::pack;
use crate::process::{start, start_here};

fn lib() -> Lib {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    lib
}

#[test]
fn a_draft_extension_is_offered_only_when_the_app_offered_it() {
    let lib = lib();
    let _plain = make_with(&lib, &host(), INSTRUMENT, None);
    for (index, name) in DRAFT_HOST_EXTS.iter().enumerate() {
        assert_eq!(
            lib.host_call(1, op::HAS_DRAFT_EXT, index as i64),
            0,
            "{name:?}"
        );
    }
    let all = HostExtensions::PARAM_HOVERED
        | HostExtensions::PARAMS_ORIGIN
        | HostExtensions::FLUSH_EVENTS
        | HostExtensions::TRANSPORT_CONTROL
        | HostExtensions::UNDO
        | HostExtensions::TRIGGERS
        | HostExtensions::MINI_CURVE_DISPLAY
        | HostExtensions::WEBVIEW;
    let lib = self::lib();
    let _plugin = make_with(&lib, &host().with_extensions(all), INSTRUMENT, None);
    let offered: Vec<i64> = (0..DRAFT_HOST_EXTS.len())
        .map(|i| lib.host_call(1, op::HAS_DRAFT_EXT, i as i64))
        .collect();
    // hovered, origin, flush, transport, undo, triggers, mini curve, then the three with their own builder.
    assert_eq!(offered, [1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 0]);
}

#[test]
fn a_hover_is_the_last_one_and_an_invalid_id_is_no_hover() {
    let lib = lib();
    let plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::PARAM_HOVERED),
        INSTRUMENT,
        None,
    );
    assert_eq!(plugin.take_notices().hovered, None);
    lib.host_call(1, op::PARAM_HOVERED, 7);
    lib.host_call(1, op::PARAM_HOVERED, 9);
    assert_eq!(
        plugin.take_notices().hovered,
        Some(Hover::Param(ParamId::new(9)))
    );
    lib.host_call(1, op::PARAM_HOVERED, i64::from(u32::MAX));
    assert_eq!(plugin.take_notices().hovered, Some(Hover::Nothing));
    assert_eq!(plugin.take_notices().hovered, None, "taken");
}

#[test]
fn params_origin_changed_and_a_flush_request_are_notices() {
    let lib = lib();
    let host = host().with_extensions(HostExtensions::PARAMS_ORIGIN | HostExtensions::FLUSH_EVENTS);
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.host_call(1, op::PARAMS_ORIGIN_CHANGED, 0);
    lib.host_call(1, op::FLUSH_REQUEST, 0);
    let notices = plugin.take_notices();
    assert!(notices.changed.contains(Changed::PARAMS_ORIGIN));
    assert!(notices.requests.contains(Requests::FLUSH_EVENTS));
    assert_eq!(plugin.take_notices().changed, Changed::empty());
}

fn transport(
    lib: &Lib,
    plugin: &mut tutti_clap::plugin::Plugin,
    operation: u32,
    arg: i64,
) -> TransportRequest {
    lib.host_call(1, operation, arg);
    match plugin.host_events().next() {
        Some(HostEvent::Transport(request)) => request,
        other => panic!("a transport request, got {other:?}"),
    }
}

#[test]
fn every_transport_request_queues_what_the_plugin_asked() {
    let lib = lib();
    let mut plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::TRANSPORT_CONTROL),
        INSTRUMENT,
        None,
    );
    let cases = [
        (op::TRANSPORT_START, 0, TransportRequest::Start),
        (op::TRANSPORT_STOP, 0, TransportRequest::Stop),
        (op::TRANSPORT_CONTINUE, 0, TransportRequest::Continue),
        (op::TRANSPORT_PAUSE, 0, TransportRequest::Pause),
        (op::TRANSPORT_TOGGLE_PLAY, 0, TransportRequest::TogglePlay),
        (
            op::TRANSPORT_JUMP,
            3 << 30,
            TransportRequest::Jump(Beat::new(1.5)),
        ),
        (
            op::TRANSPORT_LOOP_REGION,
            1 << 31,
            TransportRequest::LoopRegion {
                start: Beat::new(1.0),
                duration: BeatDuration::new(2.0),
            },
        ),
        (op::TRANSPORT_TOGGLE_LOOP, 0, TransportRequest::ToggleLoop),
        (
            op::TRANSPORT_ENABLE_LOOP,
            1,
            TransportRequest::EnableLoop(true),
        ),
        (op::TRANSPORT_RECORD, 0, TransportRequest::Record(false)),
        (
            op::TRANSPORT_TOGGLE_RECORD,
            0,
            TransportRequest::ToggleRecord,
        ),
        (
            op::TRANSPORT_TEMPO,
            12_345,
            TransportRequest::Tempo(Bpm::new(123.45).unwrap()),
        ),
        (
            op::TRANSPORT_TIME_SIGNATURE,
            7 << 16 | 8,
            TransportRequest::TimeSignature(TimeSignature::new(
                SignatureNumber::new(7).unwrap(),
                SignatureNumber::new(8).unwrap(),
            )),
        ),
    ];
    for (operation, arg, expected) in cases {
        assert_eq!(transport(&lib, &mut plugin, operation, arg), expected);
    }
    assert_eq!(plugin.host_events().next(), None);
}

#[test]
fn a_request_the_types_cannot_hold_is_dropped_and_counted_never_rounded_or_clamped() {
    let lib = lib();
    let mut plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::TRANSPORT_CONTROL),
        INSTRUMENT,
        None,
    );
    let edge = 1i64 << 53;
    // A position past 2^53 units; a loop that starts or is as long (twice the start) past it or that is
    // negative; a tempo of 0 or below; a time signature with a 0 number.
    let refused = [
        (op::TRANSPORT_JUMP, edge + 1),
        (op::TRANSPORT_JUMP, -edge - 1),
        (op::TRANSPORT_LOOP_REGION, edge / 2 + 1),
        (op::TRANSPORT_LOOP_REGION, -1),
        (op::TRANSPORT_TEMPO, 0),
        (op::TRANSPORT_TEMPO, -12_000),
        (op::TRANSPORT_TIME_SIGNATURE, 4),
        (op::TRANSPORT_TIME_SIGNATURE, 4 << 16),
    ];
    for (n, (operation, arg)) in refused.into_iter().enumerate() {
        lib.host_call(1, operation, arg);
        assert_eq!(plugin.host_events().next(), None, "{operation} {arg}");
        assert_eq!(
            plugin.counts().host_events_lost,
            Losses::lost(u64::try_from(n).unwrap() + 1),
            "{operation} {arg}"
        );
    }
    // The edges that fit are exact: 2^53 units is 2^22 beats.
    assert_eq!(
        transport(&lib, &mut plugin, op::TRANSPORT_JUMP, edge),
        TransportRequest::Jump(Beat::new(4_194_304.0))
    );
    assert_eq!(
        transport(&lib, &mut plugin, op::TRANSPORT_JUMP, -edge),
        TransportRequest::Jump(Beat::new(-4_194_304.0))
    );
    assert_eq!(
        transport(&lib, &mut plugin, op::TRANSPORT_LOOP_REGION, 0),
        TransportRequest::LoopRegion {
            start: Beat::new(0.0),
            duration: BeatDuration::new(0.0),
        },
        "an empty loop"
    );
}

#[test]
fn the_transport_queue_is_ordered_and_a_full_one_counts_what_it_refused() {
    let lib = lib();
    let host = host()
        .with_extensions(HostExtensions::TRANSPORT_CONTROL)
        .with_command_capacity(2);
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    for operation in [op::TRANSPORT_START, op::TRANSPORT_STOP, op::TRANSPORT_PAUSE] {
        lib.host_call(1, operation, 0);
    }
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(1));
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::Transport(TransportRequest::Start))
    );
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::Transport(TransportRequest::Stop))
    );
    assert_eq!(plugin.host_events().next(), None);
}

#[test]
fn undo_calls_become_ordered_events_and_a_bad_name_is_lost() {
    let lib = lib();
    let mut plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::UNDO),
        INSTRUMENT,
        None,
    );
    lib.host_call(1, op::UNDO_BEGIN, 0);
    lib.host_call(1, op::UNDO_CHANGE_MADE, 0);
    lib.host_call(1, op::UNDO_CHANGE_MADE, 1);
    lib.host_call(1, op::UNDO_CHANGE_MADE, 2);
    lib.host_call(1, op::UNDO_CHANGE_MADE, 3);
    lib.host_call(1, op::UNDO_CANCEL, 0);
    lib.host_call(1, op::UNDO_REQUEST_UNDO, 0);
    lib.host_call(1, op::UNDO_REQUEST_REDO, 0);
    lib.host_call(1, op::UNDO_WANTS_CONTEXT, 1);
    let mut events = Vec::new();
    for event in plugin.host_events() {
        events.push(event);
    }
    // `Delta` is what the plugin made, so a change is compared by its parts.
    #[derive(Debug, PartialEq)]
    enum Seen {
        Change(String, Option<(Vec<u8>, bool)>),
        Other(HostEvent),
    }
    let change = |name: &str, delta: Option<&[u8]>, can_undo| {
        Seen::Change(name.into(), delta.map(|bytes| (bytes.to_vec(), can_undo)))
    };
    let seen: Vec<Seen> = events
        .into_iter()
        .map(|event| match event {
            HostEvent::Undo(UndoEvent::ChangeMade { name, delta }) => {
                Seen::Change(name, delta.map(|d| (d.bytes, d.can_undo)))
            }
            other => Seen::Other(other),
        })
        .collect();
    assert_eq!(
        seen,
        [
            Seen::Other(HostEvent::Undo(UndoEvent::BeginChange)),
            change("Edit", Some(b"delta!"), true),
            change("Snapshot", None, false),
            change("Redo only", Some(b"delta!"), false),
            Seen::Other(HostEvent::Undo(UndoEvent::CancelChange)),
            Seen::Other(HostEvent::Undo(UndoEvent::RequestUndo)),
            Seen::Other(HostEvent::Undo(UndoEvent::RequestRedo)),
            Seen::Other(HostEvent::Undo(UndoEvent::WantsContextUpdates(true))),
        ],
        "the change with a name that is not UTF-8 is not among them"
    );
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(1));
}

#[test]
fn a_trigger_rescan_is_a_notice_and_a_clear_is_a_command() {
    let lib = lib();
    let mut plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::TRIGGERS),
        INSTRUMENT,
        None,
    );
    lib.host_call(1, op::TRIGGERS_RESCAN, 1);
    lib.host_call(1, op::TRIGGERS_RESCAN, 2);
    assert_eq!(
        plugin.take_notices().triggers,
        TriggerRescan::INFO | TriggerRescan::ALL
    );
    lib.host_call(1, op::TRIGGERS_CLEAR, 10 << 32 | 2);
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::TriggersClear {
            trigger_id: Id::new(10).unwrap(),
            flags: TriggerClear::AUTOMATIONS
        })
    );
}

#[test]
fn mini_curve_hints_are_per_kind_and_a_hint_not_set_is_refused() {
    let lib = lib();
    let mut plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::MINI_CURVE_DISPLAY),
        INSTRUMENT,
        None,
    );
    let hints = CurveHints::new(20.0, 20_000.0, -24.0, 24.0);
    plugin
        .set_curve_hints(CurveKind::GainResponse, Some(hints))
        .unwrap();
    let kind_code = 1; // CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_RESPONSE
    lib.host_call(1, op::MINI_GET_HINTS, kind_code);
    let records = lib.records();
    let x = records.iter().find(|r| r.kind == kind::D_HINTS).unwrap();
    let y = records.iter().find(|r| r.kind == kind::D_HINTS_Y).unwrap();
    assert_eq!((x.i[0], x.f), (1, [20.0, 20_000.0]));
    assert_eq!(y.f, [-24.0, 24.0]);
    // Another kind has none.
    lib.host_call(1, op::MINI_GET_HINTS, 5);
    assert_eq!(lib.of_kind(kind::D_HINTS)[0].i[0], 0);
    for bad in [
        CurveHints::new(2.0, 1.0, hints.y_min, hints.y_max),
        CurveHints::new(hints.x_min, hints.x_max, hints.y_min, f64::NAN),
    ] {
        let refused = plugin
            .set_curve_hints(CurveKind::GainResponse, Some(bad))
            .unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::InvalidInput);
    }
    plugin
        .set_curve_hints(CurveKind::GainResponse, None)
        .unwrap();
    lib.host_call(1, op::MINI_GET_HINTS, kind_code);
    assert_eq!(lib.of_kind(kind::D_HINTS)[0].i[0], 0, "cleared");
}

#[test]
fn mini_curve_changes_and_dynamic_are_notices() {
    let lib = lib();
    let plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::MINI_CURVE_DISPLAY),
        INSTRUMENT,
        None,
    );
    lib.host_call(1, op::MINI_CHANGED, 1);
    lib.host_call(1, op::MINI_CHANGED, 2);
    lib.host_call(1, op::MINI_SET_DYNAMIC, 1);
    let notices = plugin.take_notices();
    assert_eq!(
        notices.mini_curve,
        MiniCurveChanged::CURVE | MiniCurveChanged::AXIS_NAME
    );
    assert_eq!(notices.mini_curve_dynamic, Some(true));
    lib.host_call(1, op::MINI_SET_DYNAMIC, 0);
    assert_eq!(plugin.take_notices().mini_curve_dynamic, Some(false));
    assert_eq!(plugin.take_notices().mini_curve_dynamic, None);
}

#[test]
fn a_directory_request_is_served_when_the_app_serves_that_access() {
    let lib = lib();
    let host = host().with_resource_directories(DirectoryAccesses::SHARED);
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    assert_eq!(
        lib.host_call(1, op::RESOURCE_REQUEST, 1),
        1,
        "shared is served"
    );
    assert_eq!(
        lib.host_call(1, op::RESOURCE_REQUEST, 0),
        0,
        "exclusive is not"
    );
    lib.host_call(1, op::RESOURCE_RELEASE, 1);
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::RequestDirectory {
            access: DirectoryAccess::Shared
        })
    );
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::ReleaseDirectory {
            access: DirectoryAccess::Shared
        })
    );
    assert_eq!(plugin.host_events().next(), None);
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::ZERO,
        "the exclusive request was answered false, not lost"
    );
    lib.records();
}

#[test]
fn a_webview_message_is_queued_whole_and_a_zero_length_one_is_a_message() {
    let lib = lib();
    let mut plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::WEBVIEW),
        INSTRUMENT,
        None,
    );
    assert_eq!(
        lib.host_call(1, op::WEBVIEW_SEND, 5),
        0,
        "the plugin has no webview gui yet"
    );
    plugin
        .gui()
        .unwrap()
        .create(
            Some(tutti_clap::ext::gui::WindowApi::Webview),
            tutti_clap::ext::gui::Embedding::Embedded,
        )
        .unwrap();
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::ZERO,
        "a refusal before a webview is not a loss"
    );
    assert_eq!(lib.host_call(1, op::WEBVIEW_SEND, 5), 1);
    assert_eq!(lib.host_call(1, op::WEBVIEW_SEND, 0), 1);
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::WebviewMessage(vec![0xAB; 5]))
    );
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::WebviewMessage(Vec::new()))
    );
}

#[test]
fn a_message_past_the_hosts_byte_cap_is_refused_and_counted_and_copies_nothing() {
    let lib = lib();
    let host = host()
        .with_extensions(HostExtensions::WEBVIEW | HostExtensions::UNDO)
        .with_max_message_bytes(10);
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    plugin
        .gui()
        .unwrap()
        .create(
            Some(tutti_clap::ext::gui::WindowApi::Webview),
            tutti_clap::ext::gui::Embedding::Embedded,
        )
        .unwrap();
    assert_eq!(lib.host_call(1, op::WEBVIEW_SEND, 10), 1, "at the cap");
    assert_eq!(lib.host_call(1, op::WEBVIEW_SEND, 11), 0, "one past it");
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(1));
    // "Edit" and a 6-byte delta are 10 bytes; "Snapshot" is 8 and has none; a name past the cap is one too.
    assert_eq!(lib.host_call(1, op::UNDO_CHANGE_MADE, 0), 0);
    assert_eq!(lib.host_call(1, op::UNDO_CHANGE_MADE, 1), 0);
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::lost(1),
        "both fit"
    );
    let mut events = Vec::new();
    for event in plugin.host_events() {
        events.push(event);
    }
    assert_eq!(events.len(), 3, "{events:?}");
}

#[test]
fn an_undo_change_past_the_byte_cap_is_refused_whole() {
    let lib = lib();
    let mut plugin = make_with(&lib, &host_with_cap(7), INSTRUMENT, None);
    assert_eq!(
        lib.host_call(1, op::UNDO_CHANGE_MADE, 0),
        0,
        "name and delta"
    );
    assert_eq!(
        lib.host_call(1, op::UNDO_CHANGE_MADE, 1),
        0,
        "the name alone"
    );
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(2));
    assert!(plugin.host_events().next().is_none());
}

fn host_with_cap(bytes: usize) -> tutti_clap::host::Host {
    host()
        .with_extensions(HostExtensions::UNDO)
        .with_max_message_bytes(bytes)
}

#[test]
fn the_default_byte_cap_is_64_kib() {
    assert_eq!(tutti_clap::host::DEFAULT_MAX_MESSAGE_BYTES, 64 * 1024);
}

struct Tuning;

impl HostTuning for Tuning {
    fn relative(
        &self,
        id: Option<Id>,
        channel: Option<MidiChannel>,
        key: NoteNumber,
        offset: Samples,
    ) -> f64 {
        f64::from(id.map_or(0, Id::get))
            + channel.map_or(-1.0, |c| f64::from(c.get())) * 10.0
            + f64::from(key.get()) / 100.0
            + offset.get() as f64 / 1000.0
    }

    fn should_play(&self, id: Option<Id>, channel: Option<MidiChannel>, key: NoteNumber) -> bool {
        id == Some(Id::new(3).unwrap())
            && channel.map(MidiChannel::get) == Some(2)
            && key.get() == 60
    }
}

struct Pool(Vec<TuningInfo>);

impl HostTuningPool for Pool {
    fn tunings(&self) -> &[TuningInfo] {
        &self.0
    }
}

#[test]
fn a_tuning_name_is_checked_when_it_is_built() {
    let id = Id::new(1).unwrap();
    assert!(TuningInfo::new(id, "ok").is_ok());
    assert!(TuningInfo::new(id, "a\0b").is_err());
    assert!(TuningInfo::new(id, "x".repeat(256)).is_err());
    assert!(TuningInfo::new(id, "x".repeat(255)).is_ok());
}

#[test]
fn the_tuning_pool_is_answered_on_the_main_thread_and_the_audio_half_is_neutral_outside_process() {
    let lib = lib();
    let pool = Pool(
        (0..2)
            .map(|i| {
                let tuning =
                    TuningInfo::new(Id::new(i + 3).unwrap(), format!("Tuning {i}")).unwrap();
                if i == 1 { tuning.dynamic() } else { tuning }
            })
            .collect(),
    );
    let host = host().with_tuning(Tuning, pool);
    let _plugin = make_with(&lib, &host, INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::TUNING_COUNT, 0), 2);
    lib.records();
    lib.host_call(1, op::TUNING_INFO, 1);
    let r = &lib.of_kind(kind::D_TUNING_INFO)[0];
    assert_eq!(
        (r.i[0], r.i[1], r.i[2], r.i[3]),
        (1, 4, pack(b"Tuning 1"), 1)
    );
    lib.host_call(1, op::TUNING_INFO, 2);
    assert_eq!(
        lib.of_kind(kind::D_TUNING_INFO)[0].i[0],
        0,
        "no info past the app's answer"
    );
    // Called from the main thread, outside process: neutral, whatever the app would say.
    assert_eq!(lib.host_call(1, op::TUNING_RELATIVE, 2 << 8 | 60), 0);
    assert_eq!(lib.host_call(1, op::TUNING_SHOULD_PLAY, 2 << 8 | 60), 1);
}

#[test]
fn the_tuning_reaches_the_app_in_process_with_the_global_channel_and_is_neutral_out_of_range() {
    let lib = lib();
    let pool = Pool(Vec::new());
    let host = host().with_tuning(Tuning, pool);
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_mode(mode::TUNING_IN_PROCESS | mode::TUNING_EDGES);
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    let seen: Vec<_> = lib
        .of_kind(kind::D_TUNING_PROCESS)
        .iter()
        .map(|r| (r.i[0], r.f[0]))
        .collect();
    // The in-process call reaches the app: id 3, channel 2, key 60, 7 frames.
    assert_eq!(seen[0], (1, 3.0 + 20.0 + 0.6 + 0.007));
    // The global channel is the app's `None`: its answer here is `3 - 10 + 0.6`, and it does not play.
    assert_eq!(seen[1], (0, 3.0 - 10.0 + 0.6));
    // A channel past 15 and a key past 127 are the neutral answer: plays, no offset.
    assert_eq!(seen[2], (1, 0.0));
    assert_eq!(seen[3], (1, 0.0));
}

#[test]
fn an_empty_set_of_resource_directory_accesses_offers_nothing() {
    let lib = lib();
    let host = host().with_resource_directories(DirectoryAccesses::empty());
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::HAS_DRAFT_EXT, 7), 0, "not offered");
    assert_eq!(plugin.host_events().next(), None);
    assert_eq!(plugin.counts().host_events_lost, Losses::ZERO);
}

struct PanickingTuning;

impl HostTuning for PanickingTuning {
    fn relative(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber, _: Samples) -> f64 {
        panic!("the app's tuning panics")
    }

    fn should_play(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber) -> bool {
        panic!("the app's tuning panics")
    }
}

struct PanickingPool;

impl HostTuningPool for PanickingPool {
    fn tunings(&self) -> &[TuningInfo] {
        panic!("the app's pool panics")
    }
}

#[test]
fn a_panic_in_the_audio_tuning_is_counted_answers_neutral_and_is_not_freed_on_the_audio_thread() {
    std::panic::set_hook(Box::new(|_| {}));
    let lib = lib();
    let host = host().with_tuning(PanickingTuning, Pool(Vec::new()));
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_mode(mode::TUNING_IN_PROCESS);
    let (plugin, mut processor) = activate(plugin);
    let counts = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut audio = start(&mut processor, &lib);
                let (result, counts) = crate::alloc_count::count(|| {
                    let _scope = tutti_rt_scope::RealtimeScope::enter();
                    block(&mut audio, FRAMES, &[], None)
                });
                result.expect("a panic in the tuning does not fail the block");
                counts
            })
            .join()
            .unwrap()
    });
    // The plugin saw the neutral answers: it plays, with no offset.
    let seen: Vec<_> = lib
        .of_kind(kind::D_TUNING_PROCESS)
        .iter()
        .map(|r| (r.i[0], r.f[0]))
        .collect();
    assert_eq!(seen, [(1, 0.0)]);
    assert_eq!(processor.counts().panics, 2, "should_play and get_relative");
    // Only the unwinder's own record of each caught panic is freed there; the payloads are freed by the
    // drain below, which could not free them if the audio thread had.
    assert!(counts.frees <= 2, "{counts:?}");
    let (_, main) = crate::alloc_count::count(|| plugin.take_notices());
    assert!(main.frees >= 1, "take_notices frees the payloads: {main:?}");
}

#[test]
fn a_panic_in_the_tuning_pool_is_counted_and_answers_no_tunings() {
    std::panic::set_hook(Box::new(|_| {}));
    let lib = lib();
    let host = host().with_tuning(Tuning, PanickingPool);
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::TUNING_COUNT, 0), 0);
    lib.records();
    lib.host_call(1, op::TUNING_INFO, 0);
    assert_eq!(lib.of_kind(kind::D_TUNING_INFO)[0].i[0], 0, "no info");
    assert_eq!(plugin.counts().panics, 2);
}

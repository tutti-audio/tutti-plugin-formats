//! What a plugin asks of the host through the extensions: what is offered, the notices and commands it
//! raises, the thread rule, and the track the app tells it about.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tutti_buffers::ChannelCount;

use tutti_clap::{
    AudioPortsRescan, Changed, Direction, ErrorKind, EventCapacity, Host, HostEvent,
    HostExtensions, Inactive, NoteDialects, NotePortsRescan, Notices, OutEvents, ParamClear,
    ParamRescan, Plugin, PortType, Requests, SampleSize, TrackFlags, TrackInfo, rgb::RGBA8,
};
use tutti_clap_test_plugin::{HOST_EXTS, ext, fault, kind, mode, op};
use tutti_events::Events;
use tutti_param::ParamId;
use tutti_units::{Losses, Samples};

use crate::fixture::{INSTRUMENT, Lib, activate, host, make_with};
use crate::process::start_here;

fn has(lib: &Lib, index: usize) -> i64 {
    lib.host_call(1, op::HAS_EXT, index as i64)
}

fn elsewhere(lib: &Lib, operation: u32, arg: i64) -> i64 {
    std::thread::scope(|s| s.spawn(|| lib.host_call(1, operation, arg)).join().unwrap())
}

fn woken(count: &Arc<AtomicUsize>) -> Host {
    let count = Arc::clone(count);
    host().with_notify(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    })
}

pub(crate) fn everything() -> Host {
    host()
        .with_extensions(
            HostExtensions::PARAMS
                | HostExtensions::AUDIO_PORTS_CONFIG
                | HostExtensions::SURROUND
                | HostExtensions::AMBISONIC
                | HostExtensions::TRACK_INFO
                | HostExtensions::LATENCY
                | HostExtensions::TAIL
                | HostExtensions::STATE
                | HostExtensions::NOTE_NAME
                | HostExtensions::VOICE_INFO
                | HostExtensions::REMOTE_CONTROLS
                | HostExtensions::PRESET_LOAD,
        )
        .with_audio_ports(AudioPortsRescan::NAMES | AudioPortsRescan::FLAGS)
        .with_note_ports(NoteDialects::CLAP | NoteDialects::MIDI2)
}

#[test]
fn a_host_offers_only_the_extensions_the_app_declared() {
    let lib = Lib::plain();
    let _bare = make_with(&lib, &host(), INSTRUMENT, None);
    for (index, id) in HOST_EXTS.iter().enumerate() {
        assert_eq!(has(&lib, index), 0, "{id:?} is not offered");
    }
    let lib = Lib::plain();
    let _all = make_with(&lib, &everything(), INSTRUMENT, None);
    for (index, id) in HOST_EXTS.iter().enumerate() {
        assert_eq!(has(&lib, index), 1, "{id:?} is offered");
    }
    // One duty offers its extension under both its ids, and nothing else.
    let lib = Lib::plain();
    let _surround = make_with(
        &lib,
        &host().with_extensions(HostExtensions::SURROUND),
        INSTRUMENT,
        None,
    );
    let offered: Vec<_> = (0..HOST_EXTS.len())
        .filter(|&i| has(&lib, i) == 1)
        .map(|i| HOST_EXTS[i])
        .collect();
    assert_eq!(offered, [c"clap.surround/4", c"clap.surround.draft/4"]);
}

#[test]
fn offering_twice_adds_and_each_fact_builder_offers_its_extension() {
    let lib = Lib::plain();
    let host = host()
        .with_extensions(HostExtensions::PARAMS)
        .with_extensions(HostExtensions::AMBISONIC)
        .with_note_ports(NoteDialects::CLAP);
    let _plugin = make_with(&lib, &host, INSTRUMENT, None);
    let offered: Vec<_> = (0..HOST_EXTS.len())
        .filter(|&i| has(&lib, i) == 1)
        .map(|i| HOST_EXTS[i])
        .collect();
    assert_eq!(
        offered,
        [
            c"clap.params",
            c"clap.note-ports",
            c"clap.ambisonic/3",
            c"clap.ambisonic.draft/3"
        ]
    );
}

#[test]
fn a_params_rescan_is_a_notice_of_every_flag_asked_and_a_take_clears_it() {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    assert_eq!(plugin.take_notices(), Notices::default());
    lib.host_call(1, op::PARAMS_RESCAN, i64::from(ParamRescan::VALUES.bits()));
    lib.host_call(1, op::PARAMS_RESCAN, i64::from(ParamRescan::TEXT.bits()));
    let notices = plugin.take_notices();
    assert_eq!(notices.params, ParamRescan::VALUES | ParamRescan::TEXT);
    assert_eq!(notices.requests, Requests::empty());
    assert_eq!(plugin.take_notices().params, ParamRescan::empty());
}

#[test]
fn a_take_of_the_params_rescan_leaves_the_other_notices_and_the_wake() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let plugin = make_with(
        &lib,
        &woken(&wakes).with_extensions(HostExtensions::PARAMS),
        INSTRUMENT,
        None,
    );
    let rescan = |flags: ParamRescan| lib.host_call(1, op::PARAMS_RESCAN, i64::from(flags.bits()));
    elsewhere(&lib, op::PARAMS_REQUEST_FLUSH, 0);
    rescan(ParamRescan::VALUES);
    rescan(ParamRescan::TEXT);
    assert_eq!(
        plugin.take_params_rescan(),
        ParamRescan::VALUES | ParamRescan::TEXT
    );
    assert_eq!(plugin.take_params_rescan(), ParamRescan::empty());
    elsewhere(&lib, op::PARAMS_REQUEST_FLUSH, 0);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "no take of the notices yet"
    );
    rescan(ParamRescan::INFO);
    let notices = plugin.take_notices();
    assert_eq!(notices.requests, Requests::PARAMS_FLUSH);
    assert_eq!(notices.params, ParamRescan::INFO);
}

#[test]
fn a_flush_request_from_any_thread_is_a_request_and_wakes_the_app_once() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let plugin = make_with(
        &lib,
        &woken(&wakes).with_extensions(HostExtensions::PARAMS),
        INSTRUMENT,
        None,
    );
    elsewhere(&lib, op::PARAMS_REQUEST_FLUSH, 0);
    elsewhere(&lib, op::PARAMS_RESCAN, i64::from(ParamRescan::INFO.bits()));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    let notices = plugin.take_notices();
    assert_eq!(notices.requests, Requests::PARAMS_FLUSH);
    assert_eq!(notices.params, ParamRescan::INFO);
}

fn clear(id: u32, flags: ParamClear) -> i64 {
    (i64::from(id) << 32) | i64::from(flags.bits())
}

#[test]
fn params_clear_is_a_command_queued_in_order() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    lib.host_call(1, op::PARAMS_CLEAR, clear(7, ParamClear::ALL));
    lib.host_call(
        1,
        op::PARAMS_CLEAR,
        clear(9, ParamClear::AUTOMATIONS | ParamClear::MODULATIONS),
    );
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::ParamsClear {
            param_id: ParamId::new(7),
            flags: ParamClear::ALL
        })
    );
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::ParamsClear {
            param_id: ParamId::new(9),
            flags: ParamClear::AUTOMATIONS | ParamClear::MODULATIONS
        })
    );
    assert_eq!(plugin.host_events().next(), None);
    assert_eq!(plugin.counts().host_events_lost, Losses::ZERO);
}

#[test]
fn a_command_past_the_queues_capacity_is_counted_as_lost_and_never_waited_on() {
    let lib = Lib::plain();
    let host = everything().with_command_capacity(2);
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    for id in 0..5 {
        lib.host_call(1, op::PARAMS_CLEAR, clear(id, ParamClear::ALL));
    }
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(3));
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::lost(3),
        "a read does not reset it"
    );
    let kept: Vec<_> = std::iter::from_fn(|| plugin.host_events().next()).collect();
    assert_eq!(kept.len(), 2);
    assert!(
        matches!(&kept[0], HostEvent::ParamsClear { param_id, .. } if *param_id == ParamId::new(0)),
        "the oldest are kept"
    );
    // Room again once the app has read.
    lib.host_call(1, op::PARAMS_CLEAR, clear(8, ParamClear::ALL));
    assert!(plugin.host_events().next().is_some());
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(3));
}

#[test]
fn a_main_thread_command_from_another_thread_is_refused_and_counted_as_misthreaded() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    elsewhere(&lib, op::PARAMS_CLEAR, clear(7, ParamClear::ALL));
    assert_eq!(
        plugin.host_events().next(),
        None,
        "it never reached the queue"
    );
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::ZERO,
        "counted in one reading"
    );
}

/// The plugin's own thread holds the role through `enter_on_main_thread` while the app calls the plugin: a
/// `[main-thread]` host callback it makes then is the main thread's, and is not counted as misthreaded.
#[test]
fn a_main_thread_host_callback_during_an_app_call_under_enter_on_main_thread_is_not_misthreaded() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) =
        crate::fixture::activate(make_with(&lib, &everything(), INSTRUMENT, None));
    let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    lib.host_call(1, op::PARAMS_CLEAR, clear(7, ParamClear::ALL));
    assert!(half.host_events().next().is_some(), "the command was taken");
    assert_eq!(half.counts().wrong_thread_calls, 0);
    assert_eq!(half.counts().host_events_lost, Losses::ZERO);
    drop(audio);
}

#[test]
fn rescans_with_no_flag_raise_nothing_and_wake_nobody() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let plugin = make_with(
        &lib,
        &woken(&wakes).with_extensions(HostExtensions::PARAMS),
        INSTRUMENT,
        None,
    );
    elsewhere(&lib, op::AUDIO_PORTS_RESCAN, 0);
    elsewhere(&lib, op::NOTE_PORTS_RESCAN, 0);
    elsewhere(&lib, op::PARAMS_RESCAN, 0);
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    assert_eq!(plugin.take_notices(), Notices::default());
}

#[test]
fn a_rescan_flag_the_host_did_not_offer_is_forwarded_as_sent() {
    let lib = Lib::plain();
    let plugin = make_with(
        &lib,
        &host().with_audio_ports(AudioPortsRescan::NAMES),
        INSTRUMENT,
        None,
    );
    lib.host_call(
        1,
        op::AUDIO_PORTS_RESCAN,
        i64::from(AudioPortsRescan::LIST.bits()),
    );
    assert_eq!(plugin.take_notices().audio_ports, AudioPortsRescan::LIST);
}

#[test]
fn a_main_thread_call_made_from_inside_process_is_refused() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make_with(&lib, &everything(), INSTRUMENT, None));
    plugin
        .update_track_info(Some(TrackInfo::default()))
        .unwrap();
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    lib.set_mode(mode::TRACK_INFO_IN_PROCESS | mode::CLEAR_IN_PROCESS);
    crate::process::run_silent_block(&mut audio);
    drop(audio);
    let answers = lib.of_kind(kind::HOST_ANSWER);
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0].i[1], 0,
        "track_info.get from inside process, on the thread that holds the role, answers false"
    );
    assert_eq!(
        plugin.host_events().next(),
        None,
        "and params.clear queued nothing"
    );
    // The same calls on the main thread, outside process, are answered.
    lib.set_mode(0);
    assert_eq!(lib.host_call(1, op::TRACK_INFO_GET, 0), 1);
    lib.host_call(1, op::PARAMS_CLEAR, clear(7, ParamClear::ALL));
    assert!(plugin.host_events().next().is_some());
}

#[test]
fn audio_port_rescans_are_supported_exactly_as_far_as_the_app_offered() {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    let ask = |flag: AudioPortsRescan| {
        lib.host_call(
            1,
            op::AUDIO_PORTS_IS_RESCAN_FLAG_SUPPORTED,
            i64::from(flag.bits()),
        )
    };
    assert_eq!(ask(AudioPortsRescan::NAMES), 1);
    assert_eq!(ask(AudioPortsRescan::FLAGS), 1);
    assert_eq!(ask(AudioPortsRescan::LIST), 0);
    assert_eq!(
        ask(AudioPortsRescan::NAMES | AudioPortsRescan::LIST),
        0,
        "every bit must be supported"
    );
    assert_eq!(ask(AudioPortsRescan::empty()), 0);

    lib.host_call(
        1,
        op::AUDIO_PORTS_RESCAN,
        i64::from(AudioPortsRescan::NAMES.bits()),
    );
    lib.host_call(
        1,
        op::AUDIO_PORTS_RESCAN,
        i64::from(AudioPortsRescan::LIST.bits()),
    );
    assert_eq!(
        plugin.take_notices().audio_ports,
        AudioPortsRescan::NAMES | AudioPortsRescan::LIST,
        "the host records what was asked, supported or not"
    );
}

#[test]
fn note_port_dialects_are_the_apps_fact_and_rescans_are_notices() {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    assert_eq!(
        lib.host_call(1, op::NOTE_PORTS_SUPPORTED_DIALECTS, 0),
        i64::from((NoteDialects::CLAP | NoteDialects::MIDI2).bits())
    );
    lib.host_call(
        1,
        op::NOTE_PORTS_RESCAN,
        i64::from(NotePortsRescan::NAMES.bits()),
    );
    elsewhere(
        &lib,
        op::NOTE_PORTS_RESCAN,
        i64::from(NotePortsRescan::ALL.bits()),
    );
    assert_eq!(
        plugin.take_notices().note_ports,
        NotePortsRescan::ALL | NotePortsRescan::NAMES
    );
    assert_eq!(
        elsewhere(&lib, op::NOTE_PORTS_SUPPORTED_DIALECTS, 0),
        i64::from((NoteDialects::CLAP | NoteDialects::MIDI2).bits()),
        "a fact the app fixed is answered from any thread"
    );
}

#[test]
fn config_surround_and_ambisonic_changes_are_levels_that_or_together() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let plugin = make_with(
        &lib,
        &woken(&wakes).with_extensions(
            HostExtensions::AUDIO_PORTS_CONFIG
                | HostExtensions::SURROUND
                | HostExtensions::AMBISONIC,
        ),
        INSTRUMENT,
        None,
    );
    lib.host_call(1, op::SURROUND_CHANGED, 0);
    lib.host_call(1, op::SURROUND_CHANGED, 0);
    elsewhere(&lib, op::AMBISONIC_CHANGED, 0);
    elsewhere(&lib, op::AUDIO_PORTS_CONFIG_RESCAN, 0);
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake until the take");
    assert_eq!(
        plugin.take_notices().changed,
        Changed::SURROUND | Changed::AMBISONIC | Changed::AUDIO_PORTS_CONFIG
    );
    assert_eq!(plugin.take_notices().changed, Changed::empty());
}

fn track(name: &str) -> TrackInfo {
    TrackInfo::default()
        .with_name(name)
        .with_color(RGBA8 {
            r: 1,
            g: 2,
            b: 3,
            a: 255,
        })
        .with_audio(ChannelCount::STEREO, Some(PortType::Stereo))
        .with_flags(TrackFlags::BUS | TrackFlags::RETURN)
}

const HAS_NAME: i64 = 1;
const HAS_COLOR: i64 = 2;
const HAS_AUDIO: i64 = 4;
const FOR_RETURN: i64 = 8;
const FOR_BUS: i64 = 16;
const FOR_MASTER: i64 = 32;

pub(crate) fn pack(bytes: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    for (w, b) in word.iter_mut().zip(bytes) {
        *w = *b;
    }
    i64::from_le_bytes(word)
}

#[test]
fn the_track_given_at_creation_is_what_the_plugin_reads_in_init() {
    let lib = Lib::plain();
    let _plugin = make_with(&lib, &everything(), INSTRUMENT, Some(track("Bass")));
    let got = lib.of_kind(kind::TRACK_INFO_GOT);
    assert_eq!(got.len(), 1, "read once, in init");
    let r = &got[0];
    assert_eq!(r.i[0], 1);
    assert_eq!(
        r.i[1],
        HAS_NAME | HAS_COLOR | HAS_AUDIO | FOR_RETURN | FOR_BUS
    );
    assert_eq!(r.i[2], 2);
    assert_eq!(r.i[3], 0xFF01_0203);
    assert_eq!(r.i[4], pack(b"Bass"));
    assert_eq!(r.i[5], pack(b"stereo"));

    let lib = Lib::plain();
    let _none = make_with(&lib, &everything(), INSTRUMENT, None);
    assert_eq!(
        lib.of_kind(kind::TRACK_INFO_GOT)[0].i[0],
        0,
        "no track: get answers false"
    );
}

#[test]
fn the_flags_are_independent_bits_and_each_field_is_present_only_when_given() {
    let lib = Lib::plain();
    let bare = TrackInfo::default().with_flags(TrackFlags::MASTER);
    let _plugin = make_with(&lib, &everything(), INSTRUMENT, Some(bare));
    let r = &lib.of_kind(kind::TRACK_INFO_GOT)[0];
    assert_eq!(r.i[1], FOR_MASTER, "no HAS_* flag for what is None");
}

#[test]
fn update_track_info_stores_the_new_track_then_calls_the_plugins_changed() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, Some(track("Bass")));
    let _ = lib.records();
    plugin.update_track_info(Some(track("Lead"))).unwrap();
    let records = lib.records();
    let kinds: Vec<_> = records.iter().map(|r| r.kind).collect();
    assert_eq!(kinds, [kind::TRACK_INFO_CHANGED, kind::TRACK_INFO_GOT]);
    assert_eq!(
        records[1].i[4],
        pack(b"Lead"),
        "what changed() read from the host is the new track: stored before the call"
    );
    plugin.update_track_info(None).unwrap();
    let got = lib.of_kind(kind::TRACK_INFO_GOT);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].i[0], 0, "None answers false from the call on");
}

#[test]
fn a_plugin_without_track_info_is_not_called_but_the_track_is_stored() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    lib.set_exts(ext::ALL & !ext::TRACK_INFO, 0);
    let _ = lib.records();
    plugin.update_track_info(Some(track("Pad"))).unwrap();
    assert!(lib.of_kind(kind::TRACK_INFO_CHANGED).is_empty());
    assert_eq!(lib.host_call(1, op::TRACK_INFO_GET, 0), 1);
    assert_eq!(lib.of_kind(kind::TRACK_INFO_GOT)[0].i[4], pack(b"Pad"));
}

#[test]
fn a_track_that_cannot_be_given_to_a_plugin_is_refused_and_changes_nothing() {
    let lib = Lib::plain();
    let mut plugin: Plugin<Inactive> =
        make_with(&lib, &everything(), INSTRUMENT, Some(track("Bass")));
    let _ = lib.records();
    let bad = [
        track("a\0b"),
        track(&"x".repeat(256)),
        TrackInfo::default().with_audio(ChannelCount::STEREO, Some(PortType::from("a\0"))),
    ];
    for info in bad {
        let error = plugin.update_track_info(Some(info)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
    assert!(
        lib.of_kind(kind::TRACK_INFO_CHANGED).is_empty(),
        "the plugin was not told"
    );
    lib.host_call(1, op::TRACK_INFO_GET, 0);
    assert_eq!(
        lib.of_kind(kind::TRACK_INFO_GOT)[0].i[4],
        pack(b"Bass"),
        "the old track stands"
    );
    // The longest name that fits is 255 bytes.
    plugin
        .update_track_info(Some(track(&"x".repeat(255))))
        .unwrap();

    let lib = Lib::plain();
    let factory_error = lib
        .entry()
        .plugin_factory()
        .unwrap()
        .create_plugin_with_track_info(&everything(), INSTRUMENT, track("a\0b"))
        .unwrap_err();
    assert_eq!(factory_error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn track_info_from_another_thread_is_refused() {
    let lib = Lib::plain();
    let _plugin = make_with(&lib, &everything(), INSTRUMENT, Some(track("Bass")));
    let _ = lib.records();
    assert_eq!(elsewhere(&lib, op::TRACK_INFO_GET, 0), 0);
}

#[test]
fn a_host_string_with_a_nul_is_refused() {
    use crate::fixture::marker;

    let errors = [
        Host::new(marker(), "a\0b", "1").map(drop),
        Host::new(marker(), "a", "1\0").map(drop),
        host().with_vendor("v\0").map(drop),
        host().with_url("u\0").map(drop),
    ];
    for error in errors {
        assert_eq!(error.unwrap_err().kind(), ErrorKind::InvalidInput);
    }
}

/// On the plugin's own thread under `enter_on_main_thread`, every audio-thread call is an audio call, not
/// `process` alone: a `[main-thread]` callback the plugin makes inside one is refused and counted.
#[test]
fn a_main_thread_host_callback_inside_an_audio_call_under_enter_on_main_thread_is_refused() {
    let lib = Lib::plain();
    lib.set_fault(fault::CAN_ACTIVATE_WHILE_PROCESSING);
    #[cfg(feature = "unstable-drafts")]
    lib.set_draft_exts(tutti_clap_test_plugin::drafts::ext::ALL);
    let (mut plugin, mut processor) =
        crate::fixture::activate(make_with(&lib, &everything(), INSTRUMENT, None));
    let (mut audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    lib.set_mode(mode::CLEAR_IN_AUDIO_CALLS);
    let mut refused = 0;
    let mut expect_refused = |call: &str| {
        refused += 1;
        assert_eq!(half.counts().wrong_thread_calls, refused, "{call}");
        assert_eq!(half.host_events().next(), None, "{call}");
    };
    let mut out = OutEvents::with_capacity(EventCapacity::new(4, 0));
    let no_events = Events::new(&[], Samples::new(8)).unwrap();

    audio.params().unwrap().flush(no_events, &mut out).unwrap();
    expect_refused("params.flush");
    let _ = audio.tail().unwrap().get();
    expect_refused("tail.get");
    audio
        .audio_ports_activation()
        .unwrap()
        .set_active(Direction::Output, 0, false, SampleSize::F64)
        .unwrap();
    expect_refused("audio_ports_activation.set_active");
    #[cfg(feature = "unstable-drafts")]
    {
        audio
            .flush_events()
            .unwrap()
            .flush(no_events, &mut out)
            .unwrap();
        expect_refused("flush_events.flush");
        let _ = audio.gain_adjustment_metering().unwrap().get();
        expect_refused("gain_adjustment_metering.get");
    }

    // Between the audio calls the same thread is the main thread again.
    lib.host_call(1, op::PARAMS_CLEAR, clear(7, ParamClear::ALL));
    assert!(half.host_events().next().is_some());
    assert_eq!(half.counts().wrong_thread_calls, refused);
}

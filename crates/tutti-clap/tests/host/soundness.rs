//! The binding's own soundness rules, seen from the plugin: the guards on the plugin's tables, the counted
//! refusals for the wrong thread, an all-or-nothing `close` and the kept track-info strings.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use tutti_clap::ErrorKind;
use tutti_clap::ext::audio_ports::PortType;
use tutti_clap::ext::track_info::TrackInfo;
use tutti_clap::host::HostExtensions;
use tutti_clap::plugin::Processor;
use tutti_clap_test_plugin::op;
use tutti_units::Losses;

use crate::fixture::{INSTRUMENT, Lib, activate, host, make_with};
use crate::host_side::everything;

fn timers_host() -> tutti_clap::host::Host {
    host().with_extensions(HostExtensions::TIMER_SUPPORT | HostExtensions::POSIX_FD_SUPPORT)
}

#[test]
fn while_the_app_holds_the_timers_the_plugins_registrations_are_refused_and_counted() {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &timers_host(), INSTRUMENT, None);
    let kept = lib.host_call(1, op::TIMER_REGISTER, 33);
    assert!(kept >= 0);
    let _ = plugin.take_notices();
    {
        let timers = plugin.timers();
        assert_eq!(lib.host_call(1, op::TIMER_REGISTER, 10), -2, "refused");
        assert_eq!(lib.host_call(1, op::TIMER_UNREGISTER, kept), 0, "refused");
        assert_eq!(timers.len(), 1, "the table did not change under the guard");
        assert_eq!(i64::from(timers.as_slice()[0].id.get()), kept);
    }
    assert_eq!(plugin.counts().busy_calls, 2);
    assert_eq!(plugin.counts().host_events_lost, Losses::ZERO);
    assert_eq!(
        plugin.take_notices().changed,
        tutti_clap::host::Changed::empty(),
        "a refusal changed nothing"
    );
    let second = lib.host_call(1, op::TIMER_REGISTER, 10);
    assert!(second >= 0 && second != kept, "the guard is gone: {second}");
    assert_eq!(lib.host_call(1, op::TIMER_UNREGISTER, kept), 1);
    assert_eq!(plugin.timers().len(), 1);
    assert_eq!(plugin.counts().busy_calls, 2);
    assert_eq!(plugin.counts().host_events_lost, Losses::default());
}

#[cfg(unix)]
#[test]
fn while_the_app_holds_the_descriptors_the_plugins_changes_are_refused_and_counted() {
    use tutti_clap::ext::posix_fd_support::PosixFdFlags;

    let lib = Lib::plain();
    let plugin = make_with(&lib, &timers_host(), INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::FD_REGISTER, (5 << 8) | 1), 1);
    {
        let fds = plugin.fds();
        assert_eq!(lib.host_call(1, op::FD_REGISTER, (9 << 8) | 1), 0);
        assert_eq!(lib.host_call(1, op::FD_MODIFY, (5 << 8) | 2), 0);
        assert_eq!(lib.host_call(1, op::FD_UNREGISTER, 5 << 8), 0);
        assert_eq!(fds.as_slice(), [(5, PosixFdFlags::READ)]);
    }
    assert_eq!(plugin.counts().busy_calls, 3);
    assert_eq!(plugin.counts().host_events_lost, Losses::default());
    assert_eq!(lib.host_call(1, op::FD_MODIFY, (5 << 8) | 2), 1);
    assert_eq!(lib.host_call(1, op::FD_REGISTER, (9 << 8) | 1), 1);
    assert_eq!(plugin.fds().len(), 2);
}

#[test]
fn a_callback_on_the_wrong_thread_is_counted_apart_from_the_lost_commands() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make_with(&lib, &timers_host(), INSTRUMENT, None));
    assert_eq!(plugin.counts().wrong_thread_calls, 0);
    assert!(lib.host_call(1, op::TIMER_REGISTER, 10) >= 0);
    assert_eq!(
        plugin.counts().wrong_thread_calls,
        0,
        "a call on the main thread is none"
    );
    assert_eq!(lib.host_call_elsewhere(op::TIMER_REGISTER, 10), -2);
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    // posix-fd-support exists only on unix; elsewhere the plugin finds no extension to call.
    let fd = u64::from(cfg!(unix));
    #[cfg(unix)]
    {
        assert_eq!(lib.host_call_elsewhere(op::FD_REGISTER, (5 << 8) | 1), 0);
        assert_eq!(plugin.counts().wrong_thread_calls, 2);
    }
    {
        let audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        assert_eq!(
            audio.counts().wrong_thread_calls,
            0,
            "the main-thread refusals are not the audio side's"
        );
        assert!(
            lib.host_call(1, op::TIMER_REGISTER, 10) >= 0,
            "the main thread holding the audio-thread role between calls is the main thread"
        );
        assert_eq!(
            audio.counts().wrong_thread_calls,
            0,
            "the audio side counts none: the main-thread refusals are in the plugin's counts"
        );
    }
    assert_eq!(plugin.counts().wrong_thread_calls, 1 + fd);
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::default(),
        "a refusal for the thread is counted in `wrong_thread_calls` only"
    );
    assert_eq!(plugin.counts().busy_calls, 0);
}

#[test]
fn track_info_and_the_question_calls_count_a_wrong_thread_too() {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &everything(), INSTRUMENT, Some(TrackInfo::default()));
    assert_eq!(lib.host_call(1, op::TRACK_INFO_GET, 0), 1);
    assert_eq!(plugin.counts().wrong_thread_calls, 0);
    assert_eq!(lib.host_call_elsewhere(op::TRACK_INFO_GET, 0), 0);
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    assert_eq!(
        lib.host_call_elsewhere(op::IS_MAIN_THREAD, 0),
        0,
        "thread-check answers, and is no misuse"
    );
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
}

#[test]
fn while_the_app_holds_a_guard_the_other_main_thread_calls_are_refused_and_counted_the_same_way() {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &everything(), INSTRUMENT, Some(TrackInfo::default()));
    {
        let _timers = plugin.timers();
        assert_eq!(lib.host_call(1, op::TRACK_INFO_GET, 0), 0);
    }
    assert_eq!(plugin.counts().busy_calls, 1);
    assert_eq!(plugin.counts().wrong_thread_calls, 0);
    assert_eq!(plugin.counts().host_events_lost, Losses::default());
    assert_eq!(lib.host_call(1, op::TRACK_INFO_GET, 0), 1);
}

#[test]
fn a_port_type_pointer_the_plugin_kept_outlives_the_info_that_replaced_it() {
    let lib = Lib::plain();
    let track =
        |port_type: &str| TrackInfo::default().with_audio(2, Some(PortType::from(port_type)));
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, Some(track("vendor-A")));
    let pack = |text: &[u8]| {
        let mut word = [0u8; 8];
        word.copy_from_slice(text);
        i64::from_le_bytes(word)
    };
    assert_eq!(lib.host_call(1, op::TRACK_INFO_GET, 0), 1);
    assert_eq!(
        lib.host_call(1, op::TRACK_INFO_CACHED_PORT_TYPE, 0),
        pack(b"vendor-A")
    );
    plugin.update_track_info(Some(track("vendor-B"))).unwrap();
    plugin.update_track_info(None).unwrap();
    assert_eq!(
        lib.host_call(1, op::TRACK_INFO_CACHED_PORT_TYPE, 0),
        pack(b"vendor-A"),
        "the string the plugin may still point at is alive"
    );
}

#[test]
fn the_port_type_strings_a_plugin_may_hold_are_the_distinct_ones_and_capped() {
    let lib = Lib::plain();
    let track = |port_type: String| {
        TrackInfo::default().with_audio(2, Some(PortType::from(port_type.as_str())))
    };
    let mut plugin = make_with(
        &lib,
        &everything(),
        INSTRUMENT,
        Some(track("vendor-0".into())),
    );
    for _ in 0..1000 {
        plugin
            .update_track_info(Some(track("vendor-0".into())))
            .unwrap();
    }
    for n in 1..64 {
        plugin
            .update_track_info(Some(track(format!("vendor-{n}"))))
            .unwrap();
    }
    let refused = plugin
        .update_track_info(Some(track("vendor-64".into())))
        .unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::InvalidInput);
    plugin
        .update_track_info(Some(track("vendor-3".into())))
        .unwrap();
    assert_eq!(lib.host_call(1, op::TRACK_INFO_GET, 0), 1);
}

static CLOSING: Mutex<Option<Processor>> = Mutex::new(None);
static ENTER_DURING_DESTROY: AtomicU8 = AtomicU8::new(0);

/// What a thread that wants the role sees while `close` destroys the gui: 1 got it, 2 busy, 3 other.
extern "C" fn enter_while_destroying() {
    let mut slot = CLOSING.lock().unwrap();
    let seen = match slot.as_mut().unwrap().enter() {
        Ok(_) => 1,
        Err(e) if e.kind() == ErrorKind::Busy => 2,
        Err(_) => 3,
    };
    ENTER_DURING_DESTROY.store(seen, Ordering::SeqCst);
}

#[test]
fn close_keeps_the_role_from_the_probe_to_the_deactivation() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    crate::gui::embedded(&mut plugin);
    let (plugin, processor) = activate(plugin);
    *CLOSING.lock().unwrap() = Some(processor);
    lib.set_destroy_hook(Some(enter_while_destroying));
    plugin.close().expect("the role is free");
    lib.set_destroy_hook(None);
    assert_eq!(lib.gui_count_fn()(0), 1, "the gui was destroyed once");
    assert_eq!(
        ENTER_DURING_DESTROY.load(Ordering::SeqCst),
        2,
        "no thread can enter between the probe and the deactivation"
    );
    CLOSING.lock().unwrap().take();
}

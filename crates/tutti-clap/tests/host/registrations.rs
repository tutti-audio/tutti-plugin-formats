//! What the binding keeps for the app to drive: the plugin's timers and descriptors, and the event spaces it
//! answers.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tutti_clap::host::{Changed, HostExtensions};
use tutti_clap::id::Id;
use tutti_clap_test_plugin::{kind, op};

use crate::fixture::{INSTRUMENT, Lib, activate, host, make_with};

fn timers_host() -> tutti_clap::host::Host {
    host().with_extensions(HostExtensions::TIMER_SUPPORT | HostExtensions::POSIX_FD_SUPPORT)
}

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

#[test]
fn timers_are_kept_with_their_periods_and_each_change_raises_the_bit() {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &timers_host(), INSTRUMENT, None);
    assert!(plugin.timers().is_empty());
    let a = lib.host_call(1, op::TIMER_REGISTER, 33);
    let b = lib.host_call(1, op::TIMER_REGISTER, 1000);
    assert!(a >= 0 && b >= 0 && a != b, "ids {a} {b}");
    let timers: Vec<_> = plugin
        .timers()
        .iter()
        .map(|t| (t.id.get(), t.period))
        .collect();
    assert_eq!(timers, [(a as u32, ms(33)), (b as u32, ms(1000))]);
    assert_eq!(plugin.take_notices().changed, Changed::TIMERS);
    assert_eq!(plugin.take_notices().changed, Changed::empty());

    assert_eq!(lib.host_call(1, op::TIMER_UNREGISTER, a), 1);
    assert_eq!(plugin.timers().len(), 1);
    assert_eq!(plugin.timers().as_slice()[0].id.get(), b as u32);
    assert_eq!(plugin.take_notices().changed, Changed::TIMERS);
    assert_eq!(
        lib.host_call(1, op::TIMER_UNREGISTER, a),
        0,
        "an id that is not registered"
    );
    assert_eq!(lib.host_call(1, op::TIMER_UNREGISTER, 12345), 0);
    assert_eq!(
        plugin.take_notices().changed,
        Changed::empty(),
        "a refused call changed nothing"
    );
    let c = lib.host_call(1, op::TIMER_REGISTER, 10);
    assert!(c != a && c != b, "an id is not given twice");
}

#[test]
fn the_app_calls_on_timer_with_the_id_it_read() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &timers_host(), INSTRUMENT, None);
    lib.host_call(1, op::TIMER_REGISTER, 20);
    let id = plugin.timers().as_slice()[0].id;
    let _ = lib.records();
    plugin.timer_support().unwrap().on_timer(id);
    let fired = lib.of_kind(kind::TIMER);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].i[0], i64::from(id.get()));
}

#[test]
fn timers_are_main_thread_only_and_never_made_inside_process() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make_with(&lib, &timers_host(), INSTRUMENT, None));
    assert_eq!(
        lib.host_call_elsewhere(op::TIMER_REGISTER, 10),
        -2,
        "another thread is refused"
    );
    {
        let _audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        assert!(
            lib.host_call(1, op::TIMER_REGISTER, 10) >= 0,
            "the main thread holding the role between calls is the main thread"
        );
    }
    assert_eq!(plugin.timers().len(), 1);
    assert_eq!(
        plugin.counts().wrong_thread_calls,
        1,
        "only the other thread's call"
    );
}

#[test]
fn the_extensions_are_offered_only_when_the_app_took_the_duty() {
    let lib = Lib::plain();
    let _bare = make_with(&lib, &host(), INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::TIMER_REGISTER, 10), -1);
    assert_eq!(lib.host_call(1, op::FD_REGISTER, 5 << 8), -1);
}

#[cfg(unix)]
mod fds {
    use tutti_clap::ext::posix_fd_support::PosixFdFlags;

    use super::*;

    const READ: i64 = 1;
    const WRITE: i64 = 2;

    fn fd(fd: i64, flags: i64) -> i64 {
        (fd << 8) | flags
    }

    #[test]
    fn descriptors_are_kept_with_their_flags_and_each_change_raises_the_bit() {
        let lib = Lib::plain();
        let mut plugin = make_with(&lib, &timers_host(), INSTRUMENT, None);
        assert_eq!(plugin.fds().len(), 0);
        assert_eq!(lib.host_call(1, op::FD_REGISTER, fd(5, READ | WRITE)), 1);
        assert_eq!(lib.host_call(1, op::FD_REGISTER, fd(9, READ)), 1);
        assert_eq!(
            plugin.fds().as_slice().to_vec(),
            [
                (5, PosixFdFlags::READ | PosixFdFlags::WRITE),
                (9, PosixFdFlags::READ)
            ]
        );
        assert_eq!(plugin.take_notices().changed, Changed::FDS);
        assert_eq!(
            lib.host_call(1, op::FD_REGISTER, fd(5, READ)),
            0,
            "a descriptor is registered once"
        );
        assert_eq!(lib.host_call(1, op::FD_REGISTER, fd(-1, READ)), 0);
        assert_eq!(plugin.take_notices().changed, Changed::empty());

        assert_eq!(lib.host_call(1, op::FD_MODIFY, fd(5, READ)), 1);
        assert_eq!(
            plugin.fds().as_slice().first().copied(),
            Some((5, PosixFdFlags::READ))
        );
        assert_eq!(lib.host_call(1, op::FD_MODIFY, fd(7, READ)), 0, "unknown");
        assert_eq!(plugin.take_notices().changed, Changed::FDS);
        assert_eq!(lib.host_call(1, op::FD_UNREGISTER, fd(5, 0)), 1);
        assert_eq!(lib.host_call(1, op::FD_UNREGISTER, fd(5, 0)), 0, "unknown");
        assert_eq!(plugin.fds().as_slice().to_vec(), [(9, PosixFdFlags::READ)]);
        assert_eq!(plugin.take_notices().changed, Changed::FDS);

        let _ = lib.records();
        plugin
            .posix_fd_support()
            .unwrap()
            .on_fd(9, PosixFdFlags::READ | PosixFdFlags::ERROR);
        let fired = lib.of_kind(kind::FD);
        assert_eq!((fired[0].i[0], fired[0].i[1]), (9, 5));
    }

    #[test]
    fn descriptors_are_main_thread_only() {
        let lib = Lib::plain();
        let plugin = make_with(&lib, &timers_host(), INSTRUMENT, None);
        assert_eq!(lib.host_call_elsewhere(op::FD_REGISTER, fd(5, READ)), 0);
        assert_eq!(plugin.fds().len(), 0);
    }
}

#[test]
fn the_event_registry_answers_from_its_fixed_table_and_is_always_offered() {
    let lib = Lib::plain();
    let woken = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&woken);
    let plugin = make_with(
        &lib,
        &host().with_notify(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
        INSTRUMENT,
        None,
    );
    // The answer is bit 0, the space id above it.
    assert_eq!(
        lib.host_call(1, op::EVENT_REGISTRY_QUERY, 0),
        1,
        "`clap.core` is the core space 0"
    );
    let unknown = i64::from(u16::MAX) << 1;
    assert_eq!(
        lib.host_call(1, op::EVENT_REGISTRY_QUERY, 1),
        unknown,
        "an unknown name is false and the space is UINT16_MAX"
    );
    assert_eq!(
        lib.host_call(1, op::EVENT_REGISTRY_QUERY, 2),
        unknown,
        "so is a null name"
    );
    assert_eq!(
        lib.host_call_elsewhere(op::EVENT_REGISTRY_QUERY, 0),
        1,
        "the table is immutable: any thread"
    );
    assert_eq!(woken.load(Ordering::SeqCst), 0);
    assert_eq!(plugin.take_notices().changed, Changed::empty());
    let _ = Id::new(0);
}

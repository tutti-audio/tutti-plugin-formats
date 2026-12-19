//! `clap_host_timer_support` and `clap_host_posix_fd_support`: the registrations a plugin makes, kept for the
//! app to drive. The binding never runs a timer or polls a descriptor.

use std::time::Duration;

use clap_sys::ext::timer_support::clap_host_timer_support;
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;

use super::{HostBlock, block, raise_bits, try_main_state};
use crate::ext::timer_support::Timer;
use crate::host::Changed;
use crate::id::Id;
use crate::shared::Word;

pub(super) static TIMER_SUPPORT: clap_host_timer_support = clap_host_timer_support {
    register_timer: Some(register_timer),
    unregister_timer: Some(unregister_timer),
};

/// Counts a registration call the table could not take (another thread, or the app holds a guard of the
/// table) in `host_events_lost`, and answers `refusal`.
fn refused<R>(block: &HostBlock, refusal: R) -> R {
    block.shared.commands_lost.add(tutti_units::Losses::lost(1));
    refusal
}

/// Gives the plugin a timer id and keeps `(id, period)`; false when the id space is spent, the period is 0,
/// the output is null, the call is not on the main thread or the app holds a [`Timers`](crate::ext::timer_support::Timers)
/// guard.
///
/// A period of 0 is refused: CLAP lets the host raise a period it finds too short (timer-support.h), and
/// there is no period to raise 0 to.
unsafe extern "C" fn register_timer(
    host: *const clap_host,
    period_ms: u32,
    timer_id: *mut clap_id,
) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    if timer_id.is_null() || period_ms == 0 {
        return false;
    }
    let registered = block.shared.guarded(None, || {
        try_main_state(block, |state| {
            let id = Id::new(state.next_timer)?;
            state.next_timer += 1;
            state.timers.push(Timer {
                id,
                period: Duration::from_millis(u64::from(period_ms)),
            });
            Some(id)
        })
        .unwrap_or_else(|| refused(block, None))
    });
    let Some(id) = registered else {
        return false;
    };
    // SAFETY: the plugin passes a writable `clap_id`; null is refused above.
    unsafe { timer_id.write(id.get()) };
    raise_bits(block, Word::Changed, Changed::TIMERS.bits());
    true
}

/// Drops the timer; false for an id that is not registered, and for a call the table could not take.
unsafe extern "C" fn unregister_timer(host: *const clap_host, timer_id: clap_id) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    let removed = block.shared.guarded(false, || {
        try_main_state(block, |state| {
            match state.timers.iter().position(|t| t.id.get() == timer_id) {
                Some(at) => {
                    state.timers.remove(at);
                    true
                }
                None => false,
            }
        })
        .unwrap_or_else(|| refused(block, false))
    });
    if removed {
        raise_bits(block, Word::Changed, Changed::TIMERS.bits());
    }
    removed
}

#[cfg(unix)]
pub(super) use fds::POSIX_FD_SUPPORT;

#[cfg(unix)]
mod fds {
    use clap_sys::ext::posix_fd_support::clap_host_posix_fd_support;

    use super::{Changed, Word, block, clap_host, raise_bits, refused, try_main_state};
    use crate::ext::posix_fd_support::PosixFdFlags;

    pub(crate) static POSIX_FD_SUPPORT: clap_host_posix_fd_support = clap_host_posix_fd_support {
        register_fd: Some(register_fd),
        modify_fd: Some(modify_fd),
        unregister_fd: Some(unregister_fd),
    };

    /// Which change to the table a call makes.
    enum Change {
        Register,
        Modify,
        Unregister,
    }

    fn change(host: *const clap_host, fd: i32, flags: u32, change: Change) -> bool {
        // SAFETY: the plugin passes the `clap_host` it was given.
        let Some(block) = (unsafe { block(host) }) else {
            return false;
        };
        let done = block.shared.guarded(false, || {
            try_main_state(block, |state| {
                let at = state.fds.iter().position(|(known, _)| *known == fd);
                match (change, at) {
                    // A descriptor is registered once, and a negative one is no descriptor.
                    (Change::Register, None) if fd >= 0 => {
                        state.fds.push((fd, PosixFdFlags::from_bits_retain(flags)));
                        true
                    }
                    (Change::Modify, Some(at)) => {
                        state.fds[at].1 = PosixFdFlags::from_bits_retain(flags);
                        true
                    }
                    (Change::Unregister, Some(at)) => {
                        state.fds.remove(at);
                        true
                    }
                    _ => false,
                }
            })
            .unwrap_or_else(|| refused(block, false))
        });
        if done {
            raise_bits(block, Word::Changed, Changed::FDS.bits());
        }
        done
    }

    unsafe extern "C" fn register_fd(host: *const clap_host, fd: i32, flags: u32) -> bool {
        change(host, fd, flags, Change::Register)
    }

    unsafe extern "C" fn modify_fd(host: *const clap_host, fd: i32, flags: u32) -> bool {
        change(host, fd, flags, Change::Modify)
    }

    unsafe extern "C" fn unregister_fd(host: *const clap_host, fd: i32) -> bool {
        change(host, fd, 0, Change::Unregister)
    }
}

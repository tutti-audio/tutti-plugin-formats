//! What the plugin's callbacks raised for the app and it has not taken.

use std::sync::atomic::{AtomicBool, Ordering};

use tutti_rt_main_thread::MainThreadId;
use tutti_rt_request_flags::{AtomicRequestFlags, RequestFlag, RequestFlags};

use crate::cookie_epoch::Epoch;
use crate::ext::audio_ports::AudioPortsRescan;
use crate::ext::gui::{GuiClosed, GuiNotices, GuiSize};
use crate::ext::note_ports::NotePortsRescan;
use crate::ext::params::ParamRescan;
use crate::host::{Changed, Notices, Requests};
use crate::id::Id;
use crate::notifier::Notifier;

pub(crate) const RESTART: RequestFlag = RequestFlag::new(0).unwrap();
pub(crate) const PROCESS: RequestFlag = RequestFlag::new(1).unwrap();
pub(crate) const PARAMS_FLUSH: RequestFlag = RequestFlag::new(3).unwrap();
#[cfg(feature = "unstable-drafts")]
pub(crate) const FLUSH_EVENTS: RequestFlag = RequestFlag::new(4).unwrap();

/// The notice words that are ORed bit sets: each is one atomic, so a take reads each whole.
#[derive(Clone, Copy)]
pub(crate) enum Word {
    Changed = 0,
    AudioPorts = 1,
    NotePorts = 2,
    Params = 3,
    /// The page `remote_controls.suggest_page` named last, plus one; 0 for none. A latest value, not a set.
    SuggestPage = 4,
    /// The last `request_show` (2) or `request_hide` (1); 0 for none. A latest value.
    GuiVisible = 5,
    /// `gui.closed`: bit 0 for a call, bit 1 for a call that said the gui was destroyed.
    GuiClosed = 6,
    /// Draft `mini_curve_display.changed`: the flags, ORed.
    #[cfg(feature = "unstable-drafts")]
    MiniCurve = 7,
    /// Draft `triggers.rescan`: the flags, ORed.
    #[cfg(feature = "unstable-drafts")]
    Triggers = 8,
    /// Draft `mini_curve_display.set_dynamic`: 1 for static, 2 for dynamic; 0 for none. A latest value.
    #[cfg(feature = "unstable-drafts")]
    MiniCurveDynamic = 9,
}

/// How many `u32` notice words a [`Notifier`] holds.
const WORDS: usize = 10;

/// The wide word that holds the last requested gui size.
const WIDE_SIZE: usize = 0;
/// The wide word that holds the last `param_hovered.update`.
#[cfg(feature = "unstable-drafts")]
const WIDE_HOVERED: usize = 1;
/// A hovered parameter is packed with this bit set so that the parameter 0 is not "none".
#[cfg(feature = "unstable-drafts")]
const HOVERED_PRESENT: u64 = 1 << 62;

/// A size is packed with this bit set so that a size of 0 by 0 is not "none".
const SIZE_PRESENT: u64 = 1 << 62;
/// The largest side a packed size holds.
pub(crate) const SIZE_SIDE_MAX: u32 = i32::MAX as u32;

/// The notices of one instance, raised from any thread and taken by the app.
pub(crate) struct PendingNotices {
    /// The instance's main thread: a notice raised on another one wakes the app.
    main: MainThreadId,
    requests: AtomicRequestFlags,
    notifier: Notifier<WORDS>,
    /// `request_callback` was called and `on_main_thread` has not been since.
    callback_owed: AtomicBool,
}

impl PendingNotices {
    pub(crate) fn new(main: MainThreadId) -> Self {
        Self {
            main,
            requests: AtomicRequestFlags::new(),
            notifier: Notifier::new(),
            callback_owed: AtomicBool::new(false),
        }
    }

    /// Whether the app is to be woken for a notice raised now: a thread other than the main thread raised
    /// it and no wake is pending (one wake per take).
    fn wake_due(&self) -> bool {
        self.notifier.wake_due(!self.main.is_current())
    }

    /// Records a request; the caller must wake the app if this returns true (once per take).
    pub(crate) fn raise(&self, flag: RequestFlag) -> bool {
        self.requests.raise(flag);
        self.wake_due()
    }

    /// Records a `request_callback`; the caller must wake the app if this returns true (once per take).
    pub(crate) fn owe_callback(&self) -> bool {
        self.callback_owed.swap(true, Ordering::Release);
        self.wake_due()
    }

    /// `on_main_thread` is about to be called: a request made from now on is another one.
    pub(crate) fn callback_answered(&self) {
        self.callback_owed.swap(false, Ordering::Acquire);
    }

    /// Whether the app is to be woken for a callback owed when `on_main_thread` returns.
    pub(crate) fn callback_wake_due(&self) -> bool {
        self.callback_owed.load(Ordering::Acquire) && self.notifier.wake_due(true)
    }

    /// A rescan that may end a cookie epoch: ends `epoch` when `ends`, then ORs `flags` into `word`. The
    /// caller must wake the app if this returns true (once per take).
    pub(crate) fn rescan(&self, epoch: &Epoch, ends: bool, word: Word, flags: u32) -> bool {
        epoch.rescan(
            ends,
            &self.notifier,
            word as usize,
            flags,
            !self.main.is_current(),
        )
    }

    /// ORs `bits` into a notice word; the caller must wake the app if this returns true (once per take).
    pub(crate) fn raise_bits(&self, word: Word, bits: u32) -> bool {
        if bits == 0 {
            // Nothing was raised: nothing to wake for.
            return false;
        }
        self.notifier.or_bits(word as usize, bits);
        self.wake_due()
    }

    /// Replaces the latest value of notice word `word` with `value`; the caller must wake the app if this
    /// returns true (once per take).
    pub(crate) fn store_latest(&self, word: Word, value: u32) -> bool {
        self.notifier.store_word(word as usize, value);
        self.wake_due()
    }

    /// Replaces the latest requested gui size; `false` (nothing stored) when a side is above `i32::MAX`. The
    /// caller must wake the app if the second value is true (once per take).
    pub(crate) fn store_size(&self, size: GuiSize) -> Option<bool> {
        if size.width > SIZE_SIDE_MAX || size.height > SIZE_SIDE_MAX {
            return None;
        }
        let packed = SIZE_PRESENT | (u64::from(size.width) << 31) | u64::from(size.height);
        self.notifier.store_wide(WIDE_SIZE, packed);
        Some(self.wake_due())
    }

    /// Replaces the last `param_hovered.update`; the caller must wake the app if this returns true (once per
    /// take).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn store_hovered(&self, hovered: Option<u32>) -> bool {
        // `u32::MAX` (CLAP's invalid id) in the low word is "nothing hovered".
        let packed = HOVERED_PRESENT | u64::from(hovered.unwrap_or(u32::MAX));
        self.notifier.store_wide(WIDE_HOVERED, packed);
        self.wake_due()
    }

    /// Forgets what the plugin said of the gui that has now ended: a size it wanted, and that it was closed.
    pub(crate) fn forget_gui(&self) {
        self.notifier.take_wide(WIDE_SIZE);
        self.notifier.take_word(Word::GuiClosed as usize);
    }

    /// Everything raised since the last take, cleared; an owed callback is named and stays owed.
    pub(crate) fn take(&self) -> Notices {
        self.notifier.begin_take();
        let taken: RequestFlags = self.requests.take();
        let mut requests = Requests::empty();
        requests.set(Requests::RESTART, taken.contains(RESTART));
        requests.set(Requests::PROCESS, taken.contains(PROCESS));
        requests.set(
            Requests::CALLBACK,
            self.callback_owed.load(Ordering::Acquire),
        );
        requests.set(Requests::PARAMS_FLUSH, taken.contains(PARAMS_FLUSH));
        #[cfg(feature = "unstable-drafts")]
        requests.set(Requests::FLUSH_EVENTS, taken.contains(FLUSH_EVENTS));
        let word = |w: Word| self.notifier.take_word(w as usize);
        let packed = self.notifier.take_wide(WIDE_SIZE);
        let closed = word(Word::GuiClosed);
        let gui = GuiNotices {
            resize: (packed & SIZE_PRESENT != 0).then(|| GuiSize {
                width: ((packed >> 31) & u64::from(SIZE_SIDE_MAX)) as u32,
                height: (packed & u64::from(SIZE_SIDE_MAX)) as u32,
            }),
            visible: word(Word::GuiVisible).checked_sub(1).map(|v| v == 1),
            closed: (closed & 1 != 0).then_some(GuiClosed {
                was_destroyed: closed & 2 != 0,
            }),
        };
        #[cfg(feature = "unstable-drafts")]
        let hovered = {
            let packed = self.notifier.take_wide(WIDE_HOVERED);
            (packed & HOVERED_PRESENT != 0).then(|| {
                // The low word is a `clap_id`; CLAP's invalid id is "nothing hovered".
                match (packed & u64::from(u32::MAX)) as u32 {
                    u32::MAX => crate::host::Hover::Nothing,
                    id => crate::host::Hover::Param(tutti_param::ParamId::new(id)),
                }
            })
        };
        Notices {
            #[cfg(feature = "unstable-drafts")]
            hovered,
            #[cfg(feature = "unstable-drafts")]
            mini_curve: crate::ext::mini_curve_display::MiniCurveChanged::from_bits_retain(word(
                Word::MiniCurve,
            )),
            #[cfg(feature = "unstable-drafts")]
            triggers: crate::ext::triggers::TriggerRescan::from_bits_retain(word(Word::Triggers)),
            #[cfg(feature = "unstable-drafts")]
            mini_curve_dynamic: word(Word::MiniCurveDynamic).checked_sub(1).map(|v| v == 1),
            gui,
            requests,
            changed: Changed::from_bits_retain(word(Word::Changed)),
            audio_ports: AudioPortsRescan::from_bits_retain(word(Word::AudioPorts)),
            note_ports: NotePortsRescan::from_bits_retain(word(Word::NotePorts)),
            params: ParamRescan::from_bits_retain(word(Word::Params)),
            suggest_page: word(Word::SuggestPage).checked_sub(1).and_then(Id::new),
        }
    }
}

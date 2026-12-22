//! Private: the `clap_host` a plugin calls, and the host extensions the binding always offers.

#[cfg(feature = "unstable-drafts")]
mod drafts;
mod gui;
mod menu;
mod pool;
mod registrations;

use crate::error::{Error, ErrorKind};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::Arc;

use clap_sys::events::CLAP_CORE_EVENT_SPACE_ID;
use clap_sys::ext::ambisonic::{
    CLAP_EXT_AMBISONIC, CLAP_EXT_AMBISONIC_COMPAT, clap_host_ambisonic,
};
use clap_sys::ext::audio_ports::{
    CLAP_AUDIO_PORTS_RESCAN_LIST, CLAP_EXT_AUDIO_PORTS, clap_host_audio_ports,
};
use clap_sys::ext::audio_ports_config::{
    CLAP_EXT_AUDIO_PORTS_CONFIG, clap_host_audio_ports_config,
};
use clap_sys::ext::context_menu::{CLAP_EXT_CONTEXT_MENU, CLAP_EXT_CONTEXT_MENU_COMPAT};
use clap_sys::ext::event_registry::{CLAP_EXT_EVENT_REGISTRY, clap_host_event_registry};
use clap_sys::ext::gui::CLAP_EXT_GUI;
use clap_sys::ext::latency::{CLAP_EXT_LATENCY, clap_host_latency};
use clap_sys::ext::log::{
    CLAP_EXT_LOG, CLAP_LOG_DEBUG, CLAP_LOG_INFO, CLAP_LOG_WARNING, clap_host_log, clap_log_severity,
};
use clap_sys::ext::note_name::{CLAP_EXT_NOTE_NAME, clap_host_note_name};
use clap_sys::ext::note_ports::{CLAP_EXT_NOTE_PORTS, clap_host_note_ports};
use clap_sys::ext::params::{CLAP_EXT_PARAMS, CLAP_PARAM_RESCAN_ALL, clap_host_params};
use clap_sys::ext::preset_load::{
    CLAP_EXT_PRESET_LOAD, CLAP_EXT_PRESET_LOAD_COMPAT, clap_host_preset_load,
};
use clap_sys::ext::remote_controls::{
    CLAP_EXT_REMOTE_CONTROLS, CLAP_EXT_REMOTE_CONTROLS_COMPAT, clap_host_remote_controls,
};
use clap_sys::ext::state::{CLAP_EXT_STATE, clap_host_state};
use clap_sys::ext::surround::{CLAP_EXT_SURROUND, CLAP_EXT_SURROUND_COMPAT, clap_host_surround};
use clap_sys::ext::tail::{CLAP_EXT_TAIL, clap_host_tail};
use clap_sys::ext::thread_check::{CLAP_EXT_THREAD_CHECK, clap_host_thread_check};
use clap_sys::ext::thread_pool::CLAP_EXT_THREAD_POOL;
use clap_sys::ext::timer_support::CLAP_EXT_TIMER_SUPPORT;
use clap_sys::ext::track_info::{
    CLAP_EXT_TRACK_INFO, CLAP_EXT_TRACK_INFO_COMPAT, clap_host_track_info, clap_track_info,
};
use clap_sys::ext::voice_info::{CLAP_EXT_VOICE_INFO, clap_host_voice_info};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use tutti_param::ParamId;
use tutti_rt_log::{Level, Value};
use tutti_rt_request_flags::RequestFlag;
use tutti_units::Losses;

use crate::ext::audio_ports::AudioPortsRescan;
use crate::ext::context_menu::HostContextMenu;
use crate::ext::gui::HostGui;
use crate::ext::note_ports::NoteDialects;
use crate::ext::params::ParamClear;
use crate::ext::preset_load::{PresetLocationOwned, optional_c_text};
use crate::ext::thread_pool::HostThreadPool;
use crate::ext::timer_support::Timer;
use crate::ext::track_info::StoredTrackInfo;
use crate::host::{Changed, Host, HostEvent, HostExtensions, LogSeverity, Notify, PluginLog};
use crate::id::Id;
use crate::shared::{CALLBACK, PARAMS_FLUSH, PROCESS, RESTART, Shared, Word};

/// What the app fixed before the plugin was made: read from any thread, never written.
struct Facts {
    extensions: HostExtensions,
    max_message_bytes: usize,
    log_capacity: usize,
    audio_rescans: Option<AudioPortsRescan>,
    note_dialects: Option<NoteDialects>,
    thread_pool: Option<Arc<dyn HostThreadPool>>,
    #[cfg(feature = "unstable-drafts")]
    resource_directories: crate::ext::resource_directory::DirectoryAccesses,
    #[cfg(feature = "unstable-drafts")]
    tuning: Option<Arc<dyn crate::ext::tuning::HostTuning>>,
}

/// The app's tuning: the audio thread's half and the main thread's pool.
#[cfg(feature = "unstable-drafts")]
#[derive(Clone)]
pub(crate) struct TuningHost {
    audio: Arc<dyn crate::ext::tuning::HostTuning>,
    pool: Rc<RefCell<dyn crate::ext::tuning::HostTuningPool>>,
}

#[cfg(feature = "unstable-drafts")]
impl TuningHost {
    pub(crate) fn new(
        audio: impl crate::ext::tuning::HostTuning + 'static,
        pool: impl crate::ext::tuning::HostTuningPool + 'static,
    ) -> Self {
        Self {
            audio: Arc::new(audio),
            pool: Rc::new(RefCell::new(pool)),
        }
    }
}

/// The most distinct custom `audio_port_type` strings a plugin's track infos may have used: the header gives a
/// plugin's copy of the pointer no lifetime, so none is freed before the plugin is destroyed, and this bounds
/// what they hold.
pub(crate) const MAX_PORT_TYPES: usize = 64;

/// The state only the main thread touches: the callbacks reach it behind the thread check, so it takes no
/// lock.
pub(crate) struct MainState {
    queue: VecDeque<HostEvent>,
    capacity: usize,
    pub(crate) track_info: Option<StoredTrackInfo>,
    /// The distinct `audio_port_type` strings of every track info stored: a plugin may have kept a pointer
    /// into one, so they live as long as the host block. An equal string is stored once, and there are at most
    /// [`MAX_PORT_TYPES`].
    port_types: Vec<CString>,
    /// The timers the plugin registered, in registration order.
    pub(crate) timers: Vec<Timer>,
    /// The id the next timer gets.
    next_timer: u32,
    /// The mini-curve hints the app gave, by curve kind.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) curve_hints: [Option<crate::ext::mini_curve_display::CurveHints>; 6],
    /// The descriptors the plugin registered, in registration order.
    #[cfg(unix)]
    pub(crate) fds: Vec<(
        std::os::fd::RawFd,
        crate::ext::posix_fd_support::PosixFdFlags,
    )>,
}

impl MainState {
    pub(crate) fn new(capacity: usize, track_info: Option<StoredTrackInfo>) -> Self {
        let mut state = Self {
            queue: VecDeque::with_capacity(capacity),
            capacity,
            track_info: None,
            port_types: Vec::new(),
            timers: Vec::new(),
            next_timer: 0,
            #[cfg(feature = "unstable-drafts")]
            curve_hints: [None; 6],
            #[cfg(unix)]
            fds: Vec::new(),
        };
        let stored = state.store_track_info(track_info);
        debug_assert!(stored.is_ok(), "an empty table has room for a string");
        state
    }

    /// Replaces the stored track with `stored`, keeping its port-type string in the table: an equal string
    /// already there is pointed at instead, so the table grows by distinct strings only.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], with the stored track unchanged, when the string is new and the table
    /// holds [`MAX_PORT_TYPES`] already.
    pub(crate) fn store_track_info(
        &mut self,
        stored: Option<StoredTrackInfo>,
    ) -> Result<(), Error> {
        let Some(mut stored) = stored else {
            self.track_info = None;
            return Ok(());
        };
        if let Some(text) = stored.take_port_type() {
            let known = self.port_types.iter().position(|kept| *kept == text);
            let at = match known {
                Some(at) => at,
                None if self.port_types.len() < MAX_PORT_TYPES => {
                    self.port_types.push(text);
                    self.port_types.len() - 1
                }
                None => {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "update track info",
                        "the plugin has seen the most distinct port types it can keep",
                    ));
                }
            };
            stored.info.audio_port_type = self.port_types[at].as_ptr();
        }
        self.track_info = Some(stored);
        Ok(())
    }

    /// Queues a command; `false` when the queue is full (the caller counts the loss; nothing waits).
    fn push(&mut self, event: HostEvent) -> bool {
        let room = self.queue.len() < self.capacity;
        if room {
            self.queue.push_back(event);
        }
        room
    }

    pub(crate) fn pop(&mut self) -> Option<HostEvent> {
        self.queue.pop_front()
    }
}

/// What a plugin's `clap_host` points at: the C struct first, then what its callbacks reach.
///
/// The `Plugin` owns it and drops it after `destroy`; the `Processor` never holds one.
#[repr(C)]
pub(crate) struct HostBlock {
    clap: clap_host,
    pub(crate) shared: Arc<Shared>,
    notify: Option<Notify>,
    facts: Facts,
    /// Main-thread state: touched only by a callback that passed [`Shared::is_main_context`], and by the
    /// `Plugin` through `&mut self`.
    pub(crate) main: RefCell<MainState>,
    /// The app's main-thread traits, shared by every plugin of the host: each is touched only on the main
    /// thread, behind [`Shared::is_main_context`], and a re-entrant call finds it borrowed.
    gui: Option<Rc<RefCell<dyn HostGui>>>,
    context_menu: Option<Rc<RefCell<dyn HostContextMenu>>>,
    #[cfg(feature = "unstable-drafts")]
    tuning: Option<TuningHost>,
    #[cfg(feature = "unstable-drafts")]
    tuning_pool: Option<Rc<RefCell<dyn crate::ext::tuning::HostTuningPool>>>,
    _name: CString,
    _vendor: Option<CString>,
    _url: Option<CString>,
    _version: CString,
}

/// Owns a [`HostBlock`] through the raw pointer the plugin is given, so that pointer's provenance covers the
/// whole block and nothing re-borrows it mutably after it is handed out.
pub(crate) struct HostHandle(NonNull<HostBlock>);

impl HostHandle {
    pub(crate) fn new(host: &Host, shared: Arc<Shared>, main: MainState) -> HostHandle {
        let name = host.name.clone();
        let vendor = host.vendor.clone();
        let url = host.url.clone();
        let version = host.version.clone();
        let raw = Box::into_raw(Box::new(HostBlock {
            clap: clap_host {
                clap_version: clap_sys::version::CLAP_VERSION,
                host_data: ptr::null_mut(),
                name: name.as_ptr(),
                vendor: vendor.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                url: url.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                version: version.as_ptr(),
                get_extension: Some(get_extension),
                request_restart: Some(request_restart),
                request_process: Some(request_process),
                request_callback: Some(request_callback),
            },
            shared,
            notify: host.notify.clone(),
            facts: Facts {
                extensions: host.extensions,
                max_message_bytes: host.max_message_bytes(),
                log_capacity: host.log_capacity(),
                audio_rescans: host.audio_rescans,
                note_dialects: host.note_dialects,
                thread_pool: host.thread_pool.clone(),
                #[cfg(feature = "unstable-drafts")]
                resource_directories: host.resource_directories,
                #[cfg(feature = "unstable-drafts")]
                tuning: host.tuning.as_ref().map(|t| Arc::clone(&t.audio)),
            },
            main: RefCell::new(main),
            gui: host.gui.clone(),
            context_menu: host.context_menu.clone(),
            #[cfg(feature = "unstable-drafts")]
            tuning: host.tuning.clone(),
            #[cfg(feature = "unstable-drafts")]
            tuning_pool: host.tuning.as_ref().map(|t| Rc::clone(&t.pool)),
            _name: name,
            _vendor: vendor,
            _url: url,
            _version: version,
        }));
        // SAFETY: `raw` came from `Box::into_raw` just above and nothing else points at it yet; the
        // field is written through the raw pointer, whose provenance is the block's.
        unsafe { (&raw mut (*raw).clap.host_data).write(raw.cast()) };
        // SAFETY: `Box::into_raw` never returns null.
        HostHandle(unsafe { NonNull::new_unchecked(raw) })
    }

    /// The block the plugin's callbacks reach.
    pub(crate) fn block(&self) -> &HostBlock {
        // SAFETY: the pointer is the live block this handle owns until it is dropped; the callbacks only
        // read it through shared references.
        unsafe { self.0.as_ref() }
    }

    /// The `clap_host` to give the plugin; it is the block's first field, and the pointer is the block's.
    pub(crate) fn clap_host(&self) -> *const clap_host {
        self.0.as_ptr().cast_const().cast()
    }
}

impl Drop for HostHandle {
    fn drop(&mut self) {
        // SAFETY: the pointer is from `Box::into_raw` and is freed once, here; the plugin it was given to
        // is destroyed by now (the `Plugin` drops this after `destroy`).
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

/// The block behind a `clap_host` this crate gave a plugin.
///
/// # Safety
///
/// `host` is null or the pointer of a live block, which a plugin keeps until it is destroyed.
unsafe fn block<'a>(host: *const clap_host) -> Option<&'a HostBlock> {
    // SAFETY: `HostBlock` is `repr(C)` with the `clap_host` first, so the pointers are the same.
    unsafe { host.cast::<HostBlock>().as_ref() }
}

/// Wakes the app if `due` and it asked to be.
fn wake(block: &HostBlock, due: bool) {
    if due && let Some(notify) = &block.notify {
        notify(block.shared.id);
    }
}

fn raise(block: &HostBlock, flag: RequestFlag) {
    block
        .shared
        .guarded((), || wake(block, block.shared.raise(flag)));
}

/// ORs `bits` into a notice word, under the panic guard.
fn raise_bits(block: &HostBlock, word: Word, bits: u32) {
    block
        .shared
        .guarded((), || wake(block, block.shared.raise_bits(word, bits)));
}

/// Runs `body` on the main-thread state; `None` when the call is not on the instance's main thread (or holds
/// the audio-thread role through `enter`), which is counted in `wrong_thread_calls`, or when the state is borrowed
/// (a re-entrant call, or the app holds a `Timers` or `Fds` guard), which is counted in
/// `busy_calls`: the one guard of that state. A refusal is counted here and nowhere else.
fn try_main_state<R>(block: &HostBlock, body: impl FnOnce(&mut MainState) -> R) -> Option<R> {
    if !block.shared.require_main_context() {
        return None;
    }
    let Ok(mut state) = block.main.try_borrow_mut() else {
        block.shared.refuse_borrowed();
        return None;
    };
    Some(body(&mut state))
}

/// [`try_main_state`] under the panic guard, answering `refusal` for a call it refused.
fn main_state<R: Copy>(block: &HostBlock, refusal: R, body: impl FnOnce(&mut MainState) -> R) -> R {
    block
        .shared
        .guarded(refusal, || try_main_state(block, body).unwrap_or(refusal))
}

/// Runs `body` on an app trait object of the main thread, or answers `refusal` when the call is not on the
/// instance's main thread, or the trait is running already (a re-entrant call): the one guard of those
/// objects.
fn app_trait<T: ?Sized, R: Copy>(
    block: &HostBlock,
    slot: &Option<Rc<RefCell<T>>>,
    refusal: R,
    body: impl FnOnce(&mut T) -> R,
) -> R {
    if !block.shared.require_main_context() {
        return refusal;
    }
    let Some(object) = slot else {
        return refusal;
    };
    match object.try_borrow_mut() {
        Ok(mut object) => body(&mut object),
        Err(_) => {
            block.shared.refuse_borrowed();
            refusal
        }
    }
}

unsafe extern "C" fn request_restart(host: *const clap_host) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        raise(block, RESTART);
    }
}

unsafe extern "C" fn request_process(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise(block, PROCESS);
    }
}

unsafe extern "C" fn request_callback(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise(block, CALLBACK);
    }
}

static PARAMS: clap_host_params = clap_host_params {
    rescan: Some(params_rescan),
    clear: Some(params_clear),
    request_flush: Some(params_request_flush),
};

static AUDIO_PORTS: clap_host_audio_ports = clap_host_audio_ports {
    is_rescan_flag_supported: Some(audio_ports_is_rescan_flag_supported),
    rescan: Some(audio_ports_rescan),
};

static AUDIO_PORTS_CONFIG: clap_host_audio_ports_config = clap_host_audio_ports_config {
    rescan: Some(audio_ports_config_rescan),
};

static NOTE_PORTS: clap_host_note_ports = clap_host_note_ports {
    supported_dialects: Some(note_ports_supported_dialects),
    rescan: Some(note_ports_rescan),
};

static SURROUND: clap_host_surround = clap_host_surround {
    changed: Some(surround_changed),
};

static AMBISONIC: clap_host_ambisonic = clap_host_ambisonic {
    changed: Some(ambisonic_changed),
};

static TRACK_INFO: clap_host_track_info = clap_host_track_info {
    get: Some(track_info_get),
};

unsafe extern "C" fn params_rescan(host: *const clap_host, flags: u32) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    // A wait-free level, accepted from any thread. The epoch moves first, so whoever reads the notice finds
    // the cookies already invalid. It moves even while the plugin is active: a null cookie is always safe.
    block.shared.guarded((), || {
        wake(
            block,
            block
                .shared
                .rescan_params(flags & CLAP_PARAM_RESCAN_ALL != 0, flags),
        );
    });
}

unsafe extern "C" fn params_clear(host: *const clap_host, param_id: clap_id, flags: u32) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    queue_command_sized(block, 0, || {
        Some(HostEvent::ParamsClear {
            param_id: ParamId::new(param_id),
            flags: ParamClear::from_bits_retain(flags),
        })
    });
}

unsafe extern "C" fn params_request_flush(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise(block, PARAMS_FLUSH);
    }
}

unsafe extern "C" fn audio_ports_is_rescan_flag_supported(
    host: *const clap_host,
    flag: u32,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.shared.guarded(false, || {
        block
            .facts
            .audio_rescans
            .is_some_and(|supported| flag != 0 && supported.bits() & flag == flag)
    })
}

unsafe extern "C" fn audio_ports_rescan(host: *const clap_host, flags: u32) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        // A new port list starts with every port active. `[main-thread]`: from another thread the plugin's
        // call changes nothing here.
        if flags & CLAP_AUDIO_PORTS_RESCAN_LIST != 0 && block.shared.is_main_context() {
            block.shared.ports_off.lock().clear();
        }
        raise_bits(block, Word::AudioPorts, flags);
    }
}

unsafe extern "C" fn audio_ports_config_rescan(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::AUDIO_PORTS_CONFIG.bits());
    }
}

unsafe extern "C" fn note_ports_supported_dialects(host: *const clap_host) -> u32 {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return 0;
    };
    block
        .shared
        .guarded(0, || block.facts.note_dialects.map_or(0, |d| d.bits()))
}

unsafe extern "C" fn note_ports_rescan(host: *const clap_host, flags: u32) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::NotePorts, flags);
    }
}

unsafe extern "C" fn surround_changed(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::SURROUND.bits());
    }
}

unsafe extern "C" fn ambisonic_changed(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::AMBISONIC.bits());
    }
}

/// `track_info.get`: copies the stored track into the plugin's struct. Its `audio_port_type` points into the
/// binding's stored track, which (replaced or not) stays alive until the plugin is destroyed, since the header
/// gives the pointer no lifetime.
unsafe extern "C" fn track_info_get(host: *const clap_host, info: *mut clap_track_info) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    main_state(block, false, |state| {
        let Some(stored) = &state.track_info else {
            return false;
        };
        // SAFETY: the plugin passes a writable `clap_track_info`; null is refused.
        match unsafe { info.as_mut() } {
            Some(out) => {
                *out = stored.info;
                true
            }
            None => false,
        }
    })
}

static LATENCY: clap_host_latency = clap_host_latency {
    changed: Some(latency_changed),
};

static TAIL: clap_host_tail = clap_host_tail {
    changed: Some(tail_changed),
};

static STATE: clap_host_state = clap_host_state {
    mark_dirty: Some(state_mark_dirty),
};

static NOTE_NAME: clap_host_note_name = clap_host_note_name {
    changed: Some(note_name_changed),
};

static VOICE_INFO: clap_host_voice_info = clap_host_voice_info {
    changed: Some(voice_info_changed),
};

static REMOTE_CONTROLS: clap_host_remote_controls = clap_host_remote_controls {
    changed: Some(remote_controls_changed),
    suggest_page: Some(remote_controls_suggest_page),
};

static PRESET_LOAD: clap_host_preset_load = clap_host_preset_load {
    on_error: Some(preset_load_on_error),
    loaded: Some(preset_load_loaded),
};

unsafe extern "C" fn latency_changed(host: *const clap_host) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::LATENCY.bits());
    }
}

/// `[audio-thread]`: a level, wait-free, with no allocation.
unsafe extern "C" fn tail_changed(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::TAIL.bits());
    }
}

unsafe extern "C" fn state_mark_dirty(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::STATE_DIRTY.bits());
    }
}

unsafe extern "C" fn note_name_changed(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::NOTE_NAME.bits());
    }
}

unsafe extern "C" fn voice_info_changed(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::VOICE_INFO.bits());
    }
}

unsafe extern "C" fn remote_controls_changed(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::REMOTE_CONTROLS.bits());
    }
}

/// A latest value, not a set: the page named last wins. A `CLAP_INVALID_ID` is no page and raises nothing.
unsafe extern "C" fn remote_controls_suggest_page(host: *const clap_host, page_id: clap_id) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    if let Some(page) = Id::new(page_id) {
        // The id is at most `u32::MAX - 1`, so one more fits (and 0 stays "none").
        let packed = page.get() + 1;
        block.shared.guarded((), || {
            wake(block, block.shared.store_latest(Word::SuggestPage, packed));
        });
    }
}

/// Queues a command a callback built, or counts it lost: one the binding cannot read (a location kind CLAP does not define, a string that is not UTF-8), or
/// one the full queue refuses. A call made where main-thread state is out of reach is counted in
/// `wrong_thread_calls` or `busy_calls`, not here.
#[cfg(feature = "unstable-drafts")]
fn queue_command(block: &HostBlock, make: impl FnOnce() -> Option<HostEvent>) -> bool {
    queue_command_sized(block, 0, make)
}

/// `queue_command` for a command that copies `bytes` of plugin data: refused, and counted lost, when the
/// copy is past the host's [`Host::with_max_message_bytes`](Host::with_max_message_bytes), before `make`
/// copies anything.
fn queue_command_sized(
    block: &HostBlock,
    bytes: usize,
    make: impl FnOnce() -> Option<HostEvent>,
) -> bool {
    if bytes > block.facts.max_message_bytes {
        block.shared.commands_lost.add(Losses::lost(1));
        return false;
    }
    // `None` is a call refused for its thread or a borrowed state, counted by `try_main_state`.
    let outcome = block.shared.guarded(None, || {
        try_main_state(block, |state| make().is_some_and(|event| state.push(event)))
    });
    if outcome == Some(false) {
        block.shared.commands_lost.add(Losses::lost(1));
    }
    outcome == Some(true)
}

unsafe extern "C" fn preset_load_on_error(
    host: *const clap_host,
    location_kind: u32,
    location: *const c_char,
    load_key: *const c_char,
    os_error: i32,
    msg: *const c_char,
) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    // SAFETY: the plugin passes null or NUL-terminated strings.
    let bytes = unsafe { text_bytes(&[location, load_key, msg], block.facts.max_message_bytes) };
    queue_command_sized(block, bytes, || {
        // SAFETY: the plugin passes null or NUL-terminated strings.
        unsafe {
            Some(HostEvent::PresetError {
                location: PresetLocationOwned::from_c(location_kind, location)?,
                load_key: optional_c_text(load_key),
                os_error,
                message: optional_c_text(msg),
            })
        }
    });
}

unsafe extern "C" fn preset_load_loaded(
    host: *const clap_host,
    location_kind: u32,
    location: *const c_char,
    load_key: *const c_char,
) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    // SAFETY: the plugin passes null or NUL-terminated strings.
    let bytes = unsafe { text_bytes(&[location, load_key], block.facts.max_message_bytes) };
    queue_command_sized(block, bytes, || {
        // SAFETY: the plugin passes null or NUL-terminated strings.
        unsafe {
            Some(HostEvent::PresetLoaded {
                location: PresetLocationOwned::from_c(location_kind, location)?,
                load_key: optional_c_text(load_key),
            })
        }
    });
}

static THREAD_CHECK: clap_host_thread_check = clap_host_thread_check {
    is_main_thread: Some(is_main_thread),
    is_audio_thread: Some(is_audio_thread),
};

static LOG: clap_host_log = clap_host_log { log: Some(log) };

unsafe extern "C" fn get_extension(host: *const clap_host, id: *const c_char) -> *const c_void {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return ptr::null();
    };
    block.shared.guarded(ptr::null(), || {
        if id.is_null() {
            return ptr::null();
        }
        // SAFETY: the plugin passes a NUL-terminated id.
        let id = unsafe { CStr::from_ptr(id) };
        let offered = |flag: HostExtensions| block.facts.extensions.contains(flag);
        if id == CLAP_EXT_THREAD_CHECK {
            ptr::from_ref(&THREAD_CHECK).cast()
        } else if id == CLAP_EXT_LOG {
            ptr::from_ref(&LOG).cast()
        } else if id == CLAP_EXT_PARAMS && offered(HostExtensions::PARAMS) {
            ptr::from_ref(&PARAMS).cast()
        } else if id == CLAP_EXT_AUDIO_PORTS && block.facts.audio_rescans.is_some() {
            ptr::from_ref(&AUDIO_PORTS).cast()
        } else if id == CLAP_EXT_AUDIO_PORTS_CONFIG && offered(HostExtensions::AUDIO_PORTS_CONFIG) {
            ptr::from_ref(&AUDIO_PORTS_CONFIG).cast()
        } else if id == CLAP_EXT_NOTE_PORTS && block.facts.note_dialects.is_some() {
            ptr::from_ref(&NOTE_PORTS).cast()
        } else if (id == CLAP_EXT_SURROUND || id == CLAP_EXT_SURROUND_COMPAT)
            && offered(HostExtensions::SURROUND)
        {
            ptr::from_ref(&SURROUND).cast()
        } else if (id == CLAP_EXT_AMBISONIC || id == CLAP_EXT_AMBISONIC_COMPAT)
            && offered(HostExtensions::AMBISONIC)
        {
            ptr::from_ref(&AMBISONIC).cast()
        } else if (id == CLAP_EXT_TRACK_INFO || id == CLAP_EXT_TRACK_INFO_COMPAT)
            && offered(HostExtensions::TRACK_INFO)
        {
            ptr::from_ref(&TRACK_INFO).cast()
        } else if id == CLAP_EXT_LATENCY && offered(HostExtensions::LATENCY) {
            ptr::from_ref(&LATENCY).cast()
        } else if id == CLAP_EXT_TAIL && offered(HostExtensions::TAIL) {
            ptr::from_ref(&TAIL).cast()
        } else if id == CLAP_EXT_STATE && offered(HostExtensions::STATE) {
            ptr::from_ref(&STATE).cast()
        } else if id == CLAP_EXT_NOTE_NAME && offered(HostExtensions::NOTE_NAME) {
            ptr::from_ref(&NOTE_NAME).cast()
        } else if id == CLAP_EXT_VOICE_INFO && offered(HostExtensions::VOICE_INFO) {
            ptr::from_ref(&VOICE_INFO).cast()
        } else if (id == CLAP_EXT_REMOTE_CONTROLS || id == CLAP_EXT_REMOTE_CONTROLS_COMPAT)
            && offered(HostExtensions::REMOTE_CONTROLS)
        {
            ptr::from_ref(&REMOTE_CONTROLS).cast()
        } else if (id == CLAP_EXT_PRESET_LOAD || id == CLAP_EXT_PRESET_LOAD_COMPAT)
            && offered(HostExtensions::PRESET_LOAD)
        {
            ptr::from_ref(&PRESET_LOAD).cast()
        } else if id == CLAP_EXT_EVENT_REGISTRY {
            ptr::from_ref(&EVENT_REGISTRY).cast()
        } else if id == CLAP_EXT_GUI && block.gui.is_some() {
            ptr::from_ref(&gui::GUI).cast()
        } else if (id == CLAP_EXT_CONTEXT_MENU || id == CLAP_EXT_CONTEXT_MENU_COMPAT)
            && block.context_menu.is_some()
        {
            ptr::from_ref(&menu::CONTEXT_MENU).cast()
        } else if id == CLAP_EXT_THREAD_POOL && block.facts.thread_pool.is_some() {
            ptr::from_ref(&pool::THREAD_POOL).cast()
        } else if id == CLAP_EXT_TIMER_SUPPORT && offered(HostExtensions::TIMER_SUPPORT) {
            ptr::from_ref(&registrations::TIMER_SUPPORT).cast()
        } else {
            #[cfg(feature = "unstable-drafts")]
            {
                let draft = drafts::extension(block, id);
                if !draft.is_null() {
                    return draft;
                }
            }
            fd_support(block, id)
        }
    })
}

#[cfg(unix)]
fn fd_support(block: &HostBlock, id: &CStr) -> *const c_void {
    if id == clap_sys::ext::posix_fd_support::CLAP_EXT_POSIX_FD_SUPPORT
        && block
            .facts
            .extensions
            .contains(HostExtensions::POSIX_FD_SUPPORT)
    {
        ptr::from_ref(&registrations::POSIX_FD_SUPPORT).cast()
    } else {
        ptr::null()
    }
}

#[cfg(not(unix))]
fn fd_support(_: &HostBlock, _: &CStr) -> *const c_void {
    ptr::null()
}

/// The event spaces the binding knows by name: `"clap.core"` is its own name for space 0, since CLAP names no
/// string for `CLAP_CORE_EVENT_SPACE_ID` (events.h).
const EVENT_SPACES: [(&CStr, u16); 1] = [(c"clap.core", CLAP_CORE_EVENT_SPACE_ID)];

static EVENT_REGISTRY: clap_host_event_registry = clap_host_event_registry {
    query: Some(event_registry_query),
};

/// `event_registry.query`: answers from the fixed table of [`EVENT_SPACES`]; any other name is false and
/// `*space_id` is `UINT16_MAX` (event-registry.h). It needs no thread check: the table is immutable.
unsafe extern "C" fn event_registry_query(
    host: *const clap_host,
    space_name: *const c_char,
    space_id: *mut u16,
) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.shared.guarded(false, || {
        // SAFETY: the plugin passes a writable `uint16_t`, or null, which is refused.
        let Some(out) = (unsafe { space_id.as_mut() }) else {
            return false;
        };
        *out = u16::MAX;
        if space_name.is_null() {
            return false;
        }
        // SAFETY: the plugin passes a NUL-terminated name.
        let name = unsafe { CStr::from_ptr(space_name) };
        #[cfg(feature = "unstable-drafts")]
        let known = EVENT_SPACES.iter().chain(drafts::EVENT_SPACES.iter());
        #[cfg(not(feature = "unstable-drafts"))]
        let known = EVENT_SPACES.iter();
        match known.into_iter().find(|(known, _)| *known == name) {
            Some((_, id)) => {
                *out = *id;
                true
            }
            None => false,
        }
    })
}

unsafe extern "C" fn is_main_thread(host: *const clap_host) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block
        .shared
        .guarded(false, || block.shared.main.is_current())
}

unsafe extern "C" fn is_audio_thread(host: *const clap_host) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block
        .shared
        .guarded(false, || block.shared.is_audio_thread())
}

const TARGET: &str = "tutti_clap::plugin";

/// The most bytes of a message the realtime log path reads: the scan for the NUL and for UTF-8 is bounded.
const REALTIME_LOG_BYTES: usize = 1024;

/// The total length of the C strings `texts` (null counts 0), each scanned up to `cap + 1` bytes: more than
/// `cap` in all means the command is past the cap.
///
/// # Safety
///
/// Each text is null or NUL-terminated.
pub(super) unsafe fn text_bytes(texts: &[*const c_char], cap: usize) -> usize {
    texts
        .iter()
        .filter(|text| !text.is_null())
        // SAFETY: by the caller's contract.
        .map(|&text| unsafe { bounded_text(text, cap.saturating_add(1)) }.len())
        .fold(0, usize::saturating_add)
}

/// The bytes of the C string at `text`, up to its NUL or `cap` of them.
///
/// # Safety
///
/// `text` points at a NUL-terminated string, so a read that stops at the NUL stays inside it.
pub(super) unsafe fn bounded_text<'a>(text: *const c_char, cap: usize) -> &'a [u8] {
    let mut len = 0;
    // SAFETY: each read is at an offset below the NUL, which the caller guarantees exists.
    while len < cap && unsafe { text.add(len).read() } != 0 {
        len += 1;
    }
    // SAFETY: the `len` bytes before it were just read.
    unsafe { std::slice::from_raw_parts(text.cast::<u8>(), len) }
}

fn level_of(severity: clap_log_severity) -> Level {
    match severity {
        CLAP_LOG_DEBUG => Level::DEBUG,
        CLAP_LOG_INFO => Level::INFO,
        CLAP_LOG_WARNING => Level::WARN,
        // ERROR, FATAL, HOST_MISBEHAVING, PLUGIN_MISBEHAVING and anything else: `severity` keeps CLAP's value.
        _ => Level::ERROR,
    }
}

/// A plugin's log message as text: strings from a plugin are never repaired, so a message that is not UTF-8
/// is dropped whole, on the realtime path and off it. A message the realtime scan cut at its cap (`cut`) may
/// end inside a character, which the cap did and not the plugin: it keeps its valid prefix.
fn log_text(bytes: &[u8], cut: bool) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(e) if cut && e.error_len().is_none() => {
            std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

unsafe extern "C" fn log(host: *const clap_host, severity: clap_log_severity, msg: *const c_char) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    block.shared.guarded((), || {
        if block.shared.is_realtime() {
            realtime_log(block, severity, msg);
        } else {
            queue_log(block, severity, msg);
        }
    });
}

/// A message from a thread inside `process`: into the thread's realtime log, which never allocates.
fn realtime_log(block: &HostBlock, severity: clap_log_severity, msg: *const c_char) {
    if msg.is_null() {
        return;
    }
    let level = level_of(severity);
    // SAFETY: the plugin passes a NUL-terminated message; the scan stops at the NUL or the cap.
    let bytes = unsafe { bounded_text(msg, REALTIME_LOG_BYTES) };
    let Some(text) = log_text(bytes, bytes.len() == REALTIME_LOG_BYTES) else {
        return;
    };
    if tutti_rt_log::enabled(level) {
        tutti_rt_log::log(
            tutti_rt_log::Record::new(level, TARGET, "plugin log")
                .with_fields([
                    ("instance", Value::from(block.shared.id.get())),
                    ("severity", Value::from(severity)),
                ])
                .with_text(text),
        );
    }
}

/// A message from any other thread: queued for [`Plugin::plugin_logs`](crate::Plugin::plugin_logs), or counted.
fn queue_log(block: &HostBlock, severity: clap_log_severity, msg: *const c_char) {
    let refused = || block.shared.logs_lost.add(Losses::refused(1));
    let lost = || block.shared.logs_lost.add(Losses::lost(1));
    if msg.is_null() {
        return refused();
    }
    let most = block.facts.max_message_bytes;
    // SAFETY: the plugin passes a NUL-terminated message; the scan stops at the NUL or one byte past the most.
    let bytes = unsafe { bounded_text(msg, most.saturating_add(1)) };
    if bytes.len() > most {
        return lost();
    }
    let Some(text) = log_text(bytes, false) else {
        return refused();
    };
    let mut queue = block.shared.logs.lock();
    if queue.len() < block.facts.log_capacity {
        queue.push_back(PluginLog {
            severity: LogSeverity::from_clap(severity),
            text: text.to_owned(),
        });
    } else {
        lost();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bounded_text` over a NUL-terminated buffer.
    fn scan(text: &CStr, cap: usize) -> &[u8] {
        // SAFETY: a `CStr` is NUL-terminated.
        unsafe { bounded_text(text.as_ptr(), cap) }
    }

    #[test]
    fn a_bounded_scan_stops_at_the_nul_or_the_cap_and_never_reads_past_either() {
        let text = c"hello";
        assert_eq!(scan(text, 1024), b"hello");
        assert_eq!(scan(text, 3), b"hel");
        assert_eq!(scan(text, 0), b"");
        let long = CString::new(vec![b'a'; 5000]).unwrap();
        assert_eq!(scan(&long, REALTIME_LOG_BYTES).len(), REALTIME_LOG_BYTES);
    }

    #[test]
    fn the_byte_total_of_texts_counts_one_past_the_cap_and_skips_null() {
        let (a, b) = (c"abcd", c"efghij");
        let texts = [a.as_ptr(), ptr::null(), b.as_ptr()];
        let total = |cap| {
            // SAFETY: each text is null or a NUL-terminated literal.
            unsafe { text_bytes(&texts, cap) }
        };
        assert_eq!(total(100), 10);
        assert_eq!(total(4), 4 + 5, "each scan stops one past the cap");
    }
}

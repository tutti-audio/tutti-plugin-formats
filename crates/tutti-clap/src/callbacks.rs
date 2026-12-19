//! Private: the `clap_host` a plugin calls, and the host extensions the binding always offers.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use clap_sys::ext::ambisonic::{
    CLAP_EXT_AMBISONIC, CLAP_EXT_AMBISONIC_COMPAT, clap_host_ambisonic,
};
use clap_sys::ext::audio_ports::{CLAP_EXT_AUDIO_PORTS, clap_host_audio_ports};
use clap_sys::ext::audio_ports_config::{
    CLAP_EXT_AUDIO_PORTS_CONFIG, clap_host_audio_ports_config,
};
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
use clap_sys::ext::track_info::{
    CLAP_EXT_TRACK_INFO, CLAP_EXT_TRACK_INFO_COMPAT, clap_host_track_info, clap_track_info,
};
use clap_sys::ext::voice_info::{CLAP_EXT_VOICE_INFO, clap_host_voice_info};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use tracing::Level;
use tutti_rt_log::Value;
use tutti_rt_request_flags::RequestFlag;
use tutti_units::{Losses, ParamId};

use crate::ext::audio_ports::AudioPortsRescan;
use crate::ext::note_ports::NoteDialects;
use crate::ext::params::ParamClear;
use crate::ext::preset_load::{PresetLocationOwned, optional_c_text};
use crate::ext::track_info::StoredTrackInfo;
use crate::host::{Changed, Host, HostEvent, HostExtensions, Notify};
use crate::id::Id;
use crate::shared::{CALLBACK, PARAMS_FLUSH, PROCESS, RESTART, Shared, Word};

/// What the app fixed before the plugin was made: read from any thread, never written.
struct Facts {
    extensions: HostExtensions,
    audio_rescans: Option<AudioPortsRescan>,
    note_dialects: Option<NoteDialects>,
}

/// The state only the main thread touches: the callbacks reach it behind the thread check, so it takes no
/// lock.
pub(crate) struct MainState {
    queue: VecDeque<HostEvent>,
    capacity: usize,
    pub(crate) track_info: Option<StoredTrackInfo>,
}

impl MainState {
    pub(crate) fn new(capacity: usize, track_info: Option<StoredTrackInfo>) -> Self {
        Self {
            queue: VecDeque::with_capacity(capacity),
            capacity,
            track_info,
        }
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
                audio_rescans: host.audio_rescans,
                note_dialects: host.note_dialects,
            },
            main: RefCell::new(main),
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

/// Runs `body` on the main-thread state, or answers `refusal` when the call is not on the instance's main
/// thread (or holds the audio-thread role through `enter`): the one guard of that state.
fn main_state<R: Copy>(block: &HostBlock, refusal: R, body: impl FnOnce(&mut MainState) -> R) -> R {
    block.shared.guarded(refusal, || {
        if !block.shared.is_main_context() {
            return refusal;
        }
        match block.main.try_borrow_mut() {
            Ok(mut state) => body(&mut state),
            Err(_) => refusal,
        }
    })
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
    if flags & CLAP_PARAM_RESCAN_ALL != 0 {
        block.shared.epoch.fetch_add(1, Ordering::AcqRel);
    }
    raise_bits(block, Word::Params, flags);
}

unsafe extern "C" fn params_clear(host: *const clap_host, param_id: clap_id, flags: u32) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    let queued = main_state(block, false, |state| {
        state.push(HostEvent::ParamsClear {
            param_id: ParamId::new(param_id),
            flags: ParamClear::from_bits_retain(flags),
        })
    });
    if !queued {
        // A command the queue could not take, or one made where main-thread state is out of reach (another
        // thread, inside `process`, re-entrant), is lost.
        block.shared.commands_lost.add(Losses::lost(1));
    }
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
/// binding's stored track and is valid during this call only (the header gives it no longer lifetime).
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

/// Queues a command a preset callback built, or counts it lost: a call made where main-thread state is out of
/// reach, one the binding cannot read (a location kind CLAP does not define, a string that is not UTF-8), or
/// one the full queue refuses.
fn queue_preset(block: &HostBlock, make: impl FnOnce() -> Option<HostEvent>) {
    let queued = main_state(block, false, |state| {
        make().is_some_and(|event| state.push(event))
    });
    if !queued {
        block.shared.commands_lost.add(Losses::lost(1));
    }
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
    queue_preset(block, || {
        // SAFETY: the plugin passes null or NUL-terminated strings.
        unsafe {
            Some(HostEvent::PresetError {
                location: PresetLocationOwned::from_c(location_kind, location)?,
                load_key: optional_c_text(load_key)?,
                os_error,
                message: optional_c_text(msg)?.unwrap_or_default(),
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
    queue_preset(block, || {
        // SAFETY: the plugin passes null or NUL-terminated strings.
        unsafe {
            Some(HostEvent::PresetLoaded {
                location: PresetLocationOwned::from_c(location_kind, location)?,
                load_key: optional_c_text(load_key)?,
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
        } else {
            ptr::null()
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

fn level_of(severity: clap_log_severity) -> Level {
    match severity {
        CLAP_LOG_DEBUG => Level::DEBUG,
        CLAP_LOG_INFO => Level::INFO,
        CLAP_LOG_WARNING => Level::WARN,
        // ERROR, FATAL, HOST_MISBEHAVING, PLUGIN_MISBEHAVING and anything else: `severity` keeps CLAP's value.
        _ => Level::ERROR,
    }
}

unsafe extern "C" fn log(host: *const clap_host, severity: clap_log_severity, msg: *const c_char) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    block.shared.guarded((), || {
        if msg.is_null() {
            return;
        }
        // SAFETY: the plugin passes a NUL-terminated message.
        let bytes = unsafe { CStr::from_ptr(msg) }.to_bytes();
        let level = level_of(severity);
        let instance = block.shared.id.get();
        if block.shared.is_realtime() {
            // No allocation and no repair: a message that is not UTF-8 is cut where it stops being.
            let text = match std::str::from_utf8(bytes) {
                Ok(text) => text,
                Err(e) => bytes
                    .get(..e.valid_up_to())
                    .and_then(|valid| std::str::from_utf8(valid).ok())
                    .unwrap_or(""),
            };
            if tutti_rt_log::enabled(level) {
                tutti_rt_log::log(
                    tutti_rt_log::Record::new(level, TARGET, "plugin log")
                        .with_fields([
                            ("instance", Value::from(instance)),
                            ("severity", Value::from(severity)),
                        ])
                        .with_text(text),
                );
            }
        } else {
            let text = String::from_utf8_lossy(bytes);
            macro_rules! emit {
                ($level:expr) => {
                    tracing::event!(target: "tutti_clap::plugin", $level, instance, severity, "{text}")
                };
            }
            match level {
                Level::DEBUG => emit!(Level::DEBUG),
                Level::INFO => emit!(Level::INFO),
                Level::WARN => emit!(Level::WARN),
                _ => emit!(Level::ERROR),
            }
        }
    });
}

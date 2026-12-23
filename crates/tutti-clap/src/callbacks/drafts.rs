//! The draft host extensions the binding offers: `clap_host_*` of `ext/draft`.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::atomic::Ordering;

use clap_sys::ext::draft::background_progress::{
    CLAP_EXT_BACKGROUND_PROGRESS, clap_host_background_progress,
};
use clap_sys::ext::draft::flush_events::{CLAP_EXT_FLUSH_EVENTS, clap_host_flush_events};
use clap_sys::ext::draft::mini_curve_display::{
    CLAP_EXT_MINI_CURVE_DISPLAY, clap_host_mini_curve_display, clap_mini_curve_display_curve_hints,
};
use clap_sys::ext::draft::param_hovered::{CLAP_EXT_PARAM_HOVERED, clap_host_param_hovered};
use clap_sys::ext::draft::params_origin::{CLAP_EXT_PARAMS_ORIGIN, clap_host_params_origin};
use clap_sys::ext::draft::resource_directory::{
    CLAP_EXT_RESOURCE_DIRECTORY, clap_host_resource_directory,
};
use clap_sys::ext::draft::scratch_memory::{CLAP_EXT_SCRATCH_MEMORY, clap_host_scratch_memory};
use clap_sys::ext::draft::transport_control::{
    CLAP_EXT_TRANSPORT_CONTROL, clap_host_transport_control,
};
use clap_sys::ext::draft::triggers::{
    CLAP_EXT_TRIGGERS, CLAP_TRIGGER_RESCAN_ALL, clap_host_triggers,
};
use clap_sys::ext::draft::tuning::{CLAP_EXT_TUNING, clap_host_tuning, clap_tuning_info};
use clap_sys::ext::draft::undo::{CLAP_EXT_UNDO, clap_host_undo};
use clap_sys::ext::draft::webview::{CLAP_EXT_WEBVIEW, clap_host_webview};
use clap_sys::fixedpoint::clap_beattime;
use clap_sys::host::clap_host;
use clap_sys::id::{CLAP_INVALID_ID, clap_id};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{Bpm, Samples};

use super::{
    HostBlock, app_trait, block, bounded_text, main_state, queue_command, queue_command_sized,
    raise, raise_bits, text_bytes, wake,
};
use crate::codec::{beat_exact, beat_length_exact};
use crate::events::{SignatureNumber, TimeSignature};
use crate::ext::mini_curve_display::CurveHints;
use crate::ext::resource_directory::DirectoryAccess;
use crate::ext::transport_control::TransportRequest;
use crate::ext::triggers::TriggerClear;
use crate::ext::undo::{Delta, UndoEvent};
use crate::ext::write_field;
use crate::host::{Changed, HostEvent, HostExtensions};
use crate::host_state::{FLUSH_EVENTS, HostState, Word};
use crate::id::Id;

/// The extension a draft id names, or null: the binding offers each only when the app took its duty.
pub(super) fn extension(block: &HostBlock, id: &CStr) -> *const c_void {
    let offered = |flag: HostExtensions| block.facts.extensions.contains(flag);
    if id == CLAP_EXT_BACKGROUND_PROGRESS {
        ptr::from_ref(&BACKGROUND_PROGRESS).cast()
    } else if id == CLAP_EXT_PARAM_HOVERED && offered(HostExtensions::PARAM_HOVERED) {
        ptr::from_ref(&PARAM_HOVERED).cast()
    } else if id == CLAP_EXT_PARAMS_ORIGIN && offered(HostExtensions::PARAMS_ORIGIN) {
        ptr::from_ref(&PARAMS_ORIGIN).cast()
    } else if id == CLAP_EXT_FLUSH_EVENTS && offered(HostExtensions::FLUSH_EVENTS) {
        ptr::from_ref(&FLUSH_EVENTS_HOST).cast()
    } else if id == CLAP_EXT_TRANSPORT_CONTROL && offered(HostExtensions::TRANSPORT_CONTROL) {
        ptr::from_ref(&TRANSPORT_CONTROL).cast()
    } else if id == CLAP_EXT_UNDO && offered(HostExtensions::UNDO) {
        ptr::from_ref(&UNDO).cast()
    } else if id == CLAP_EXT_TRIGGERS && offered(HostExtensions::TRIGGERS) {
        ptr::from_ref(&TRIGGERS).cast()
    } else if id == CLAP_EXT_MINI_CURVE_DISPLAY && offered(HostExtensions::MINI_CURVE_DISPLAY) {
        ptr::from_ref(&MINI_CURVE_DISPLAY).cast()
    } else if id == CLAP_EXT_RESOURCE_DIRECTORY && !block.facts.resource_directories.is_empty() {
        ptr::from_ref(&RESOURCE_DIRECTORY).cast()
    } else if id == CLAP_EXT_SCRATCH_MEMORY && block.host_state.drafts.scratch.is_some() {
        ptr::from_ref(&SCRATCH_MEMORY).cast()
    } else if id == CLAP_EXT_WEBVIEW && offered(HostExtensions::WEBVIEW) {
        ptr::from_ref(&WEBVIEW).cast()
    } else if id == CLAP_EXT_TUNING && block.tuning.is_some() {
        ptr::from_ref(&TUNING).cast()
    } else {
        ptr::null()
    }
}

/// The names of the draft event spaces the host's `event_registry` answers.
pub(super) const EVENT_SPACES: [(&CStr, u16); 2] = [
    (c"clap.triggers/1", crate::events::EVENT_SPACE_TRIGGERS),
    (c"clap.tuning/2", crate::events::EVENT_SPACE_TUNING),
];

// ---- background-progress ----

static BACKGROUND_PROGRESS: clap_host_background_progress = clap_host_background_progress {
    is_canceled: Some(is_canceled),
    progress: Some(progress),
};

/// `[background-thread]`: false when no job of the instance is running.
unsafe extern "C" fn is_canceled(host: *const clap_host) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        // A background call is never on a realtime path: refused there, with no lock and no `Arc` clone.
        if block.host_state.threads.is_realtime() || block.host_state.threads.is_audio_thread() {
            return block.host_state.refusals.refuse_thread();
        }
        block
            .host_state
            .drafts
            .jobs
            .current()
            .is_some_and(|job| job.is_canceled())
    })
}

unsafe extern "C" fn progress(host: *const clap_host, progress: f64, msg: *const c_char) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    block.host_state.guarded((), || {
        if block.host_state.threads.is_realtime() || block.host_state.threads.is_audio_thread() {
            block.host_state.refusals.refuse_thread();
            return;
        }
        let Some(job) = block.host_state.drafts.jobs.current() else {
            return;
        };
        let cap = block.facts.max_command_bytes;
        let message = if msg.is_null() {
            None
        } else {
            // SAFETY: the plugin passes a NUL-terminated message; the scan is bounded by the cap.
            let bytes = unsafe { bounded_text(msg, cap.saturating_add(1)) };
            // A message past the cap is dropped, not copied.
            (bytes.len() <= cap)
                .then(|| std::str::from_utf8(bytes).ok().map(str::to_owned))
                .flatten()
        };
        job.report(progress, message);
    });
}

// ---- param-hovered, params-origin, flush-events ----

static PARAM_HOVERED: clap_host_param_hovered = clap_host_param_hovered {
    update: Some(param_hovered_update),
};

/// A latest value; `CLAP_INVALID_ID` is "nothing hovered".
unsafe extern "C" fn param_hovered_update(host: *const clap_host, hovered: clap_id) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    let hovered = (hovered != CLAP_INVALID_ID).then_some(hovered);
    block.host_state.guarded((), || {
        wake(block, block.host_state.notices.store_hovered(hovered));
    });
}

static PARAMS_ORIGIN: clap_host_params_origin = clap_host_params_origin {
    changed: Some(params_origin_changed),
};

unsafe extern "C" fn params_origin_changed(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::PARAMS_ORIGIN.bits());
    }
}

static FLUSH_EVENTS_HOST: clap_host_flush_events = clap_host_flush_events {
    request_flush: Some(flush_events_request_flush),
};

unsafe extern "C" fn flush_events_request_flush(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise(block, FLUSH_EVENTS);
    }
}

// ---- transport-control ----

static TRANSPORT_CONTROL: clap_host_transport_control = clap_host_transport_control {
    request_start: Some(request_start),
    request_stop: Some(request_stop),
    request_continue: Some(request_continue),
    request_pause: Some(request_pause),
    request_toggle_play: Some(request_toggle_play),
    request_jump: Some(request_jump),
    request_loop_region: Some(request_loop_region),
    request_toggle_loop: Some(request_toggle_loop),
    request_enable_loop: Some(request_enable_loop),
    request_record: Some(request_record),
    request_toggle_record: Some(request_toggle_record),
    request_tempo: Some(request_tempo),
    request_time_signature: Some(request_time_signature),
};

/// Queues a transport request, or counts it lost when the call is where main-thread state is out of reach,
/// the queue is full, or `make` finds the arguments out of CLAP's range.
fn transport(host: *const clap_host, make: impl FnOnce() -> Option<TransportRequest>) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        queue_command(block, || make().map(HostEvent::Transport));
    }
}

unsafe extern "C" fn request_start(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Start));
}

unsafe extern "C" fn request_stop(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Stop));
}

unsafe extern "C" fn request_continue(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Continue));
}

unsafe extern "C" fn request_pause(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Pause));
}

unsafe extern "C" fn request_toggle_play(host: *const clap_host) {
    transport(host, || Some(TransportRequest::TogglePlay));
}

unsafe extern "C" fn request_toggle_loop(host: *const clap_host) {
    transport(host, || Some(TransportRequest::ToggleLoop));
}

unsafe extern "C" fn request_toggle_record(host: *const clap_host) {
    transport(host, || Some(TransportRequest::ToggleRecord));
}

unsafe extern "C" fn request_jump(host: *const clap_host, position: clap_beattime) {
    transport(host, || beat_exact(position).map(TransportRequest::Jump));
}

unsafe extern "C" fn request_loop_region(
    host: *const clap_host,
    start: clap_beattime,
    duration: clap_beattime,
) {
    transport(host, || {
        Some(TransportRequest::LoopRegion {
            start: beat_exact(start)?,
            duration: beat_length_exact(duration)?,
        })
    });
}

unsafe extern "C" fn request_enable_loop(host: *const clap_host, enabled: bool) {
    transport(host, || Some(TransportRequest::EnableLoop(enabled)));
}

unsafe extern "C" fn request_record(host: *const clap_host, recording: bool) {
    transport(host, || Some(TransportRequest::Record(recording)));
}

unsafe extern "C" fn request_tempo(host: *const clap_host, tempo: f64) {
    transport(host, || Bpm::new(tempo).map(TransportRequest::Tempo));
}

unsafe extern "C" fn request_time_signature(host: *const clap_host, num: u16, denom: u16) {
    transport(host, || {
        Some(TransportRequest::TimeSignature(TimeSignature::new(
            SignatureNumber::new(num)?,
            SignatureNumber::new(denom)?,
        )))
    });
}

// ---- undo ----

static UNDO: clap_host_undo = clap_host_undo {
    begin_change: Some(begin_change),
    cancel_change: Some(cancel_change),
    change_made: Some(change_made),
    request_undo: Some(request_undo),
    request_redo: Some(request_redo),
    set_wants_context_updates: Some(set_wants_context_updates),
};

fn undo(host: *const clap_host, bytes: usize, make: impl FnOnce() -> Option<UndoEvent>) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        queue_command_sized(block, bytes, || make().map(HostEvent::Undo));
    }
}

unsafe extern "C" fn begin_change(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::BeginChange));
}

unsafe extern "C" fn cancel_change(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::CancelChange));
}

unsafe extern "C" fn request_undo(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::RequestUndo));
}

unsafe extern "C" fn request_redo(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::RequestRedo));
}

unsafe extern "C" fn change_made(
    host: *const clap_host,
    name: *const c_char,
    delta: *const c_void,
    delta_size: usize,
    delta_can_undo: bool,
) {
    // The name and the delta are copied: past the host's cap the call is refused and counted.
    let bytes = if name.is_null() || host.is_null() {
        0
    } else {
        // SAFETY: the plugin passes the `clap_host` it was given, and a NUL-terminated name.
        let cap = unsafe { block(host) }.map_or(0, |block| block.facts.max_command_bytes);
        // SAFETY: as above.
        unsafe { text_bytes(&[name], cap) }.saturating_add(delta_size)
    };
    undo(host, bytes, || {
        if name.is_null() {
            return None;
        }
        // SAFETY: the plugin passes a NUL-terminated name.
        let name = unsafe { CStr::from_ptr(name) }.to_str().ok()?.to_owned();
        let delta = if delta.is_null() || delta_size == 0 {
            None
        } else {
            Some(Delta {
                // SAFETY: the plugin passes `delta_size` readable bytes at `delta`.
                bytes: unsafe { std::slice::from_raw_parts(delta.cast::<u8>(), delta_size) }
                    .to_vec(),
                can_undo: delta_can_undo,
            })
        };
        Some(UndoEvent::ChangeMade { name, delta })
    });
}

/// The subscription is a level the binding keeps itself (the plugin's context calls need it at once); the
/// change is also queued, in order with the other undo events.
unsafe extern "C" fn set_wants_context_updates(host: *const clap_host, subscribed: bool) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        block
            .host_state
            .drafts
            .undo_subscribed
            .store(subscribed, Ordering::Release);
    }
    undo(host, 0, || Some(UndoEvent::WantsContextUpdates(subscribed)));
}

// ---- triggers ----

static TRIGGERS: clap_host_triggers = clap_host_triggers {
    rescan: Some(triggers_rescan),
    clear: Some(triggers_clear),
};

unsafe extern "C" fn triggers_rescan(host: *const clap_host, flags: u32) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    // The epoch moves first, so whoever reads the notice finds the cookies already invalid.
    block.host_state.guarded((), || {
        wake(
            block,
            block.host_state.drafts.rescan_triggers(
                &block.host_state.notices,
                flags & CLAP_TRIGGER_RESCAN_ALL != 0,
                flags,
            ),
        );
    });
}

unsafe extern "C" fn triggers_clear(host: *const clap_host, trigger_id: clap_id, flags: u32) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        queue_command(block, || {
            Some(HostEvent::TriggersClear {
                trigger_id: Id::new(trigger_id)?,
                flags: TriggerClear::from_bits_retain(flags),
            })
        });
    }
}

// ---- mini-curve-display ----

static MINI_CURVE_DISPLAY: clap_host_mini_curve_display = clap_host_mini_curve_display {
    get_hints: Some(mini_curve_get_hints),
    set_dynamic: Some(mini_curve_set_dynamic),
    changed: Some(mini_curve_changed),
};

unsafe extern "C" fn mini_curve_get_hints(
    host: *const clap_host,
    kind: u32,
    hints: *mut clap_mini_curve_display_curve_hints,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    main_state(block, false, |state| {
        let Some(CurveHints {
            x_min,
            x_max,
            y_min,
            y_max,
        }) = state.curve_hints.get(kind as usize).copied().flatten()
        else {
            return false;
        };
        // SAFETY: the plugin passes a writable struct; null is refused.
        match unsafe { hints.as_mut() } {
            Some(out) => {
                *out = clap_mini_curve_display_curve_hints {
                    x_min,
                    x_max,
                    y_min,
                    y_max,
                };
                true
            }
            None => false,
        }
    })
}

unsafe extern "C" fn mini_curve_set_dynamic(host: *const clap_host, is_dynamic: bool) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    let value = 1 + u32::from(is_dynamic);
    block.host_state.guarded((), || {
        wake(
            block,
            block
                .host_state
                .notices
                .store_latest(Word::MiniCurveDynamic, value),
        );
    });
}

unsafe extern "C" fn mini_curve_changed(host: *const clap_host, flags: u32) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::MiniCurve, flags);
    }
}

// ---- resource-directory ----

static RESOURCE_DIRECTORY: clap_host_resource_directory = clap_host_resource_directory {
    request_directory: Some(request_directory),
    release_directory: Some(release_directory),
};

fn served(block: &HostBlock, access: DirectoryAccess) -> bool {
    block.facts.resource_directories.contains(access.flag())
}

/// True when the request was queued: the app serves that access and the queue took it. An access the app
/// does not serve is answered false and is no loss: it was never offered.
unsafe extern "C" fn request_directory(host: *const clap_host, is_shared: bool) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    let access = DirectoryAccess::from_shared(is_shared);
    served(block, access) && queue_command(block, || Some(HostEvent::RequestDirectory { access }))
}

unsafe extern "C" fn release_directory(host: *const clap_host, is_shared: bool) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    let access = DirectoryAccess::from_shared(is_shared);
    if served(block, access) {
        queue_command(block, || Some(HostEvent::ReleaseDirectory { access }));
    }
}

// ---- scratch-memory ----

static SCRATCH_MEMORY: clap_host_scratch_memory = clap_host_scratch_memory {
    reserve: Some(scratch_reserve),
    access: Some(scratch_access),
};

/// `[main-thread & being-activated]`: true for a request within the pool's size. A refused call ends the
/// reservation, as the last call invalidates the ones before.
unsafe extern "C" fn scratch_reserve(host: *const clap_host, bytes: u32, _hint: u32) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        let host_state: &HostState = &block.host_state;
        let Some(pool) = &host_state.drafts.scratch else {
            return false;
        };
        if !host_state.drafts.is_activating_here() {
            return host_state.refusals.refuse_thread();
        }
        let fits = bytes != 0 && bytes as usize <= pool.bytes();
        host_state
            .drafts
            .scratch_reserved
            .store(if fits { bytes } else { 0 }, Ordering::Release);
        fits
    })
}

/// `[audio-thread]`: no allocation, no lock; null without a reservation or past the pool's slots, and, counted in
/// `ProcessorCounts::wrong_thread_calls`, outside a `process` or task call.
unsafe extern "C" fn scratch_access(host: *const clap_host) -> *mut c_void {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return ptr::null_mut();
    };
    block.host_state.guarded(ptr::null_mut(), || {
        let host_state: &HostState = &block.host_state;
        let Some(pool) = &host_state.drafts.scratch else {
            return ptr::null_mut();
        };
        if !crate::call_scope::inside(host_state.id) {
            host_state.refusals.refuse_audio_thread();
            return ptr::null_mut();
        }
        if host_state.drafts.scratch_reserved.load(Ordering::Acquire) == 0 {
            return ptr::null_mut();
        }
        crate::call_scope::slot(host_state.id, pool).cast()
    })
}

// ---- webview ----

static WEBVIEW: clap_host_webview = clap_host_webview {
    send: Some(webview_send),
};

/// Queues a message from the page; false when the plugin's gui is not a webview or the queue is full.
unsafe extern "C" fn webview_send(
    host: *const clap_host,
    buffer: *const c_void,
    size: u32,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    if !block.host_state.drafts.gui_webview.load(Ordering::Acquire)
        || (buffer.is_null() && size != 0)
    {
        return false;
    }
    queue_command_sized(block, size as usize, || {
        let bytes = if size == 0 {
            Vec::new()
        } else {
            // SAFETY: the plugin passes `size` readable bytes at `buffer`.
            unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), size as usize) }.to_vec()
        };
        Some(HostEvent::WebviewMessage(bytes))
    })
}

// ---- tuning ----

static TUNING: clap_host_tuning = clap_host_tuning {
    get_relative: Some(tuning_get_relative),
    should_play: Some(tuning_should_play),
    get_tuning_count: Some(tuning_count),
    get_info: Some(tuning_info),
};

/// The call's arguments in MIDI's range (the channel `-1` is global, `None`), or `None` for the neutral
/// answer.
fn tuning_key(channel: i32, key: i32) -> Option<(Option<MidiChannel>, NoteNumber)> {
    let channel = match channel {
        -1 => None,
        c => Some(MidiChannel::new(u8::try_from(c).ok()?)?),
    };
    Some((channel, NoteNumber::new(u8::try_from(key).ok()?)?))
}

/// `[audio-thread & in-process]`: the app's answer only inside `process` or a pool task; `0.0` otherwise.
unsafe extern "C" fn tuning_get_relative(
    host: *const clap_host,
    tuning_id: clap_id,
    channel: i32,
    key: i32,
    sample_offset: u32,
) -> f64 {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return 0.0;
    };
    block.host_state.guarded(0.0, || {
        let Some(tuning) = &block.facts.tuning else {
            return 0.0;
        };
        let Some((channel, key)) = tuning_key(channel, key) else {
            return 0.0;
        };
        if !crate::call_scope::inside(block.host_state.id) {
            block.host_state.refusals.refuse_audio_thread();
            return 0.0;
        }
        tuning.relative(
            Id::new(tuning_id),
            channel,
            key,
            Samples::new(sample_offset as usize),
        )
    })
}

/// `[audio-thread & in-process]`: `true` (play) outside such a call.
unsafe extern "C" fn tuning_should_play(
    host: *const clap_host,
    tuning_id: clap_id,
    channel: i32,
    key: i32,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return true;
    };
    block.host_state.guarded(true, || {
        let Some(tuning) = &block.facts.tuning else {
            return true;
        };
        let Some((channel, key)) = tuning_key(channel, key) else {
            return true;
        };
        if !crate::call_scope::inside(block.host_state.id) {
            block.host_state.refusals.refuse_audio_thread();
            return true;
        }
        tuning.should_play(Id::new(tuning_id), channel, key)
    })
}

unsafe extern "C" fn tuning_count(host: *const clap_host) -> u32 {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return 0;
    };
    block.host_state.guarded(0, || {
        app_trait(block, &block.tuning_pool, 0, |pool| {
            u32::try_from(pool.tunings().len()).unwrap_or(u32::MAX)
        })
    })
}

unsafe extern "C" fn tuning_info(
    host: *const clap_host,
    index: u32,
    info: *mut clap_tuning_info,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        app_trait(block, &block.tuning_pool, false, |pool| {
            let Some(found) = pool.tunings().get(index as usize) else {
                return false;
            };
            // SAFETY: the plugin passes a writable struct; null is refused.
            let Some(out) = (unsafe { info.as_mut() }) else {
                return false;
            };
            let mut name = [0; clap_sys::string_sizes::CLAP_NAME_SIZE];
            // `TuningInfo::new` checked the name: it fits with its NUL.
            if !write_field(&mut name, found.name()) {
                return false;
            }
            *out = clap_tuning_info {
                tuning_id: found.tuning_id().get(),
                name,
                is_dynamic: found.is_dynamic(),
            };
            true
        })
    })
}

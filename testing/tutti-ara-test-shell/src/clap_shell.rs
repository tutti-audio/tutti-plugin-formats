//! The CLAP shell: a plug-in library entry (`clap_entry`) with one plug-in, `org.example.ara-test.clap`, that
//! answers the ARA factory and plug-in extension of the C99 ARA test plug-in. It has no audio ports and
//! leaves audio alone.
#![allow(unsafe_code, reason = "the C ABI of a CLAP plug-in library")]

use core::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::OnceLock;

use clap_sys::entry::clap_plugin_entry;
use clap_sys::ext::render::{CLAP_EXT_RENDER, clap_plugin_render, clap_plugin_render_mode};
use clap_sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::{CLAP_PROCESS_CONTINUE, clap_process, clap_process_status};
use clap_sys::version::CLAP_VERSION;
use tutti_ara_sys::{
    ARADocumentControllerRef, ARAFactory, ARAPlugInExtensionInstance, ARAPlugInInstanceRoleFlags,
    CLAP_EXT_ARA_FACTORY, CLAP_EXT_ARA_FACTORY_COMPAT, CLAP_EXT_ARA_PLUGINEXTENSION,
    CLAP_EXT_ARA_PLUGINEXTENSION_COMPAT, CLAP_PLUGIN_FEATURE_ARA_SUPPORTED, clap_ara_factory,
    clap_ara_plugin_extension, clap_plugin_t,
};
use tutti_ara_test_plugin as c;

use crate::doors;

const PLUGIN_ID: &CStr = c"org.example.ara-test.clap";
const OTHER_PLUGIN_ID: &CStr = c"org.example.ara-test.clap.other";
const OTHER_FACTORY_ID: &CStr = c"org.example.ara-test.factory.other";

/// Wraps a C table of raw pointers to immutable statics so it can be shared.
struct Shared<T>(T);
// SAFETY: every `Shared` holds read-only data that points at `'static` data.
unsafe impl<T> Sync for Shared<T> {}
// SAFETY: as above.
unsafe impl<T> Send for Shared<T> {}

static FEATURES: Shared<[*const c_char; 3]> = Shared([
    c"audio-effect".as_ptr(),
    CLAP_PLUGIN_FEATURE_ARA_SUPPORTED.as_ptr(),
    ptr::null(),
]);

fn descriptor() -> &'static clap_plugin_descriptor {
    static DESCRIPTOR: OnceLock<Shared<clap_plugin_descriptor>> = OnceLock::new();
    &DESCRIPTOR
        .get_or_init(|| {
            Shared(clap_plugin_descriptor {
                clap_version: CLAP_VERSION,
                id: PLUGIN_ID.as_ptr(),
                name: c"Test Plug-In".as_ptr(),
                vendor: c"tutti".as_ptr(),
                url: c"".as_ptr(),
                manual_url: c"".as_ptr(),
                support_url: c"".as_ptr(),
                version: c"1".as_ptr(),
                description: c"".as_ptr(),
                features: FEATURES.0.as_ptr(),
            })
        })
        .0
}

/// Whether the ARA id `final_id` / `compat_id` pair has `id` answered under `doors::CLAP_IDS`.
fn answers(id: &CStr, final_id: &CStr, compat_id: &CStr) -> bool {
    match doors::clap_ids() {
        0 | 4 => id == final_id || id == compat_id,
        1 => id == final_id,
        2 => id == compat_id,
        _ => false,
    }
}

// ---- the ARA factory ----

unsafe extern "C" fn factory_count(_: *const clap_ara_factory) -> u32 {
    match doors::factory_count() {
        0 => 1,
        count => count.cast_unsigned(),
    }
}

unsafe extern "C" fn factory_get(_: *const clap_ara_factory, index: u32) -> *const ARAFactory {
    if index == 0 {
        // SAFETY: the C plug-in's door, called one at a time by the test.
        unsafe { c::ara_test_factory() }
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn factory_id(_: *const clap_ara_factory, index: u32) -> *const c_char {
    if index != 0 {
        ptr::null()
    } else if doors::clap_ids() == 4 {
        OTHER_PLUGIN_ID.as_ptr()
    } else {
        PLUGIN_ID.as_ptr()
    }
}

static ARA_FACTORY: clap_ara_factory = clap_ara_factory {
    get_factory_count: Some(factory_count),
    get_ara_factory: Some(factory_get),
    get_plugin_id: Some(factory_id),
};

// ---- the ARA plug-in extension ----

/// A copy of the plug-in's `ARAFactory` whose `factoryID` is not the plug-in's own.
pub(crate) fn mismatched_factory() -> *const ARAFactory {
    static COPY: OnceLock<Shared<ARAFactory>> = OnceLock::new();
    // SAFETY: `ara_test_factory` returns a valid factory; the copy is made once.
    let copy = COPY.get_or_init(|| unsafe {
        let mut copy = ptr::read(c::ara_test_factory());
        copy.factoryID = OTHER_FACTORY_ID.as_ptr();
        Shared(copy)
    });
    &raw const copy.0
}

unsafe extern "C" fn ext_get_factory(_: *const clap_plugin_t) -> *const ARAFactory {
    if doors::factory_mismatch() {
        mismatched_factory()
    } else {
        // SAFETY: as in `factory_get`.
        unsafe { c::ara_test_factory() }
    }
}

unsafe extern "C" fn ext_bind(
    _: *const clap_plugin_t,
    controller: ARADocumentControllerRef,
    known: ARAPlugInInstanceRoleFlags,
    assigned: ARAPlugInInstanceRoleFlags,
) -> *const ARAPlugInExtensionInstance {
    // SAFETY: the C plug-in's door, with what the host gave.
    unsafe { c::ara_test_bind(controller, known, assigned) }
}

static ARA_EXTENSION: clap_ara_plugin_extension = clap_ara_plugin_extension {
    get_factory: Some(ext_get_factory),
    bind_to_document_controller: Some(ext_bind),
};

// ---- the plug-in ----

unsafe extern "C" fn init(_: *const clap_plugin) -> bool {
    true
}

unsafe extern "C" fn destroy(plugin: *const clap_plugin) {
    // SAFETY: the C plug-in's door, with a NUL-terminated text.
    unsafe { c::ara_test_note(c"clap plugin destroyed".as_ptr()) };
    // SAFETY: `plugin` came from `Box::into_raw` in `create_plugin` and is destroyed once.
    drop(unsafe { Box::from_raw(plugin.cast_mut()) });
}

unsafe extern "C" fn activate(_: *const clap_plugin, _: f64, _: u32, _: u32) -> bool {
    true
}

unsafe extern "C" fn deactivate(_: *const clap_plugin) {}

unsafe extern "C" fn start_processing(_: *const clap_plugin) -> bool {
    true
}

unsafe extern "C" fn stop_processing(_: *const clap_plugin) {}

unsafe extern "C" fn reset(_: *const clap_plugin) {}

unsafe extern "C" fn process(_: *const clap_plugin, _: *const clap_process) -> clap_process_status {
    doors::process_hook();
    CLAP_PROCESS_CONTINUE
}

unsafe extern "C" fn on_main_thread(_: *const clap_plugin) {}

unsafe extern "C" fn has_hard_realtime_requirement(_: *const clap_plugin) -> bool {
    false
}

unsafe extern "C" fn set_render_mode(_: *const clap_plugin, _: clap_plugin_render_mode) -> bool {
    true
}

static RENDER: clap_plugin_render = clap_plugin_render {
    has_hard_realtime_requirement: Some(has_hard_realtime_requirement),
    set: Some(set_render_mode),
};

unsafe extern "C" fn get_extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
    // SAFETY: the host passes a NUL-terminated id.
    let id = unsafe { CStr::from_ptr(id) };
    if answers(
        id,
        CLAP_EXT_ARA_PLUGINEXTENSION,
        CLAP_EXT_ARA_PLUGINEXTENSION_COMPAT,
    ) {
        (&raw const ARA_EXTENSION).cast()
    } else if id == CLAP_EXT_RENDER {
        (&raw const RENDER).cast()
    } else {
        ptr::null()
    }
}

// ---- the factory and the entry ----

unsafe extern "C" fn plugin_count(_: *const clap_plugin_factory) -> u32 {
    1
}

unsafe extern "C" fn plugin_descriptor(
    _: *const clap_plugin_factory,
    index: u32,
) -> *const clap_plugin_descriptor {
    if index == 0 {
        descriptor()
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn create_plugin(
    _: *const clap_plugin_factory,
    _: *const clap_host,
    plugin_id: *const c_char,
) -> *const clap_plugin {
    // SAFETY: the host passes a NUL-terminated id.
    if unsafe { CStr::from_ptr(plugin_id) } != PLUGIN_ID {
        return ptr::null();
    }
    Box::into_raw(Box::new(clap_plugin {
        desc: descriptor(),
        plugin_data: ptr::null_mut(),
        init: Some(init),
        destroy: Some(destroy),
        activate: Some(activate),
        deactivate: Some(deactivate),
        start_processing: Some(start_processing),
        stop_processing: Some(stop_processing),
        reset: Some(reset),
        process: Some(process),
        get_extension: Some(get_extension),
        on_main_thread: Some(on_main_thread),
    }))
}

static PLUGIN_FACTORY: clap_plugin_factory = clap_plugin_factory {
    get_plugin_count: Some(plugin_count),
    get_plugin_descriptor: Some(plugin_descriptor),
    create_plugin: Some(create_plugin),
};

unsafe extern "C" fn entry_init(_: *const c_char) -> bool {
    true
}

unsafe extern "C" fn entry_deinit() {
    // SAFETY: the C plug-in's door, with a NUL-terminated text.
    unsafe { c::ara_test_note(c"clap entry deinit".as_ptr()) };
}

unsafe extern "C" fn entry_get_factory(id: *const c_char) -> *const c_void {
    // SAFETY: the host passes a NUL-terminated id.
    let id = unsafe { CStr::from_ptr(id) };
    if id == CLAP_PLUGIN_FACTORY_ID {
        (&raw const PLUGIN_FACTORY).cast()
    } else if answers(id, CLAP_EXT_ARA_FACTORY, CLAP_EXT_ARA_FACTORY_COMPAT) {
        (&raw const ARA_FACTORY).cast()
    } else {
        ptr::null()
    }
}

/// The library's entry, found by hosts under the symbol `clap_entry`.
#[unsafe(no_mangle)]
pub(crate) static clap_entry: clap_plugin_entry = clap_plugin_entry {
    clap_version: CLAP_VERSION,
    init: Some(entry_init),
    deinit: Some(entry_deinit),
    get_factory: Some(entry_get_factory),
};

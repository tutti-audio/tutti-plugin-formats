//! Private: the `clap_host` a plugin calls, and the host extensions the binding always offers.

use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::Arc;

use clap_sys::ext::log::{
    CLAP_EXT_LOG, CLAP_LOG_DEBUG, CLAP_LOG_INFO, CLAP_LOG_WARNING, clap_host_log, clap_log_severity,
};
use clap_sys::ext::thread_check::{CLAP_EXT_THREAD_CHECK, clap_host_thread_check};
use clap_sys::host::clap_host;
use tracing::Level;
use tutti_rt_log::Value;
use tutti_rt_request_flags::RequestFlag;

use crate::host::{Host, Notify};
use crate::shared::{CALLBACK, PROCESS, RESTART, Shared};

/// What a plugin's `clap_host` points at: the C struct first, then what its callbacks reach.
///
/// The `Plugin` owns it and drops it after `destroy`; the `Processor` never holds one.
#[repr(C)]
pub(crate) struct HostBlock {
    clap: clap_host,
    pub(crate) shared: Arc<Shared>,
    notify: Option<Notify>,
    _name: CString,
    _vendor: Option<CString>,
    _url: Option<CString>,
    _version: CString,
}

/// Owns a [`HostBlock`] through the raw pointer the plugin is given, so that pointer's provenance covers the
/// whole block and nothing re-borrows it mutably after it is handed out.
pub(crate) struct HostHandle(NonNull<HostBlock>);

// SAFETY: the block is shared state that the callbacks read through `&HostBlock`: `Arc<Shared>` is
// `Send + Sync` and the notify closure is `Send + Sync`; the handle only frees it.
unsafe impl Send for HostHandle {}

impl HostHandle {
    pub(crate) fn new(host: &Host, shared: Arc<Shared>) -> HostHandle {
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

fn raise(block: &HostBlock, flag: RequestFlag) {
    block.shared.guarded((), || {
        if block.shared.raise(flag)
            && let Some(notify) = &block.notify
        {
            notify(block.shared.id);
        }
    });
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
        if id == CLAP_EXT_THREAD_CHECK {
            ptr::from_ref(&THREAD_CHECK).cast()
        } else if id == CLAP_EXT_LOG {
            ptr::from_ref(&LOG).cast()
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

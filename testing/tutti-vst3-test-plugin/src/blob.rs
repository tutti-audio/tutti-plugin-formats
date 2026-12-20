//! The state blobs: what the plugin writes, what it received, and the ways it misuses the stream.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Steinberg::Vst::{
    IAttributeListTrait, IStreamAttributes, IStreamAttributesTrait,
};
use tutti_vst3_sys::Steinberg::{IBStream, IBStreamTrait, kResultOk};

use crate::com::Held;
use crate::object::Info;
use crate::record::{kind, push, push_text};
use crate::state::{fault, fault as f};

/// The blobs of `tutti_test_received_state`: the component's `setState`, the controller's
/// `setComponentState`, the controller's `setState`.
pub mod which {
    /// What the component's `setState` read.
    pub const COMPONENT: u32 = 0;
    /// What the controller's `setComponentState` read.
    pub const CONTROLLER_COMPONENT: u32 = 1;
    /// What the controller's `setState` read.
    pub const CONTROLLER: u32 = 2;
}

static RECEIVED: Mutex<[Option<Vec<u8>>; 3]> = Mutex::new([None, None, None]);
static WRITE: Mutex<[Option<Vec<u8>>; 2]> = Mutex::new([None, None]);
static KEPT: Mutex<Option<Held<IBStream>>> = Mutex::new(None);

fn received() -> std::sync::MutexGuard<'static, [Option<Vec<u8>>; 3]> {
    RECEIVED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn written() -> std::sync::MutexGuard<'static, [Option<Vec<u8>>; 2]> {
    WRITE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bytes of the last blob of `which` a state call read; `None` if there was none.
pub(crate) fn received_blob(which: u32) -> Option<Vec<u8>> {
    received().get(which as usize).cloned().flatten()
}

/// Chooses what the plugin writes: `which` 0 the component's `getState`, 1 the controller's (`None` the
/// default of the object).
pub(crate) fn set_blob(which: u32, bytes: Option<Vec<u8>>) {
    if let Some(slot) = written().get_mut(which as usize) {
        *slot = bytes;
    }
}

/// What the object writes for `which` (0 component, 1 controller): the script's blob, else `default`.
pub(crate) fn blob_or(which: u32, default: &[u8]) -> Vec<u8> {
    written()
        .get(which as usize)
        .cloned()
        .flatten()
        .unwrap_or_else(|| default.to_vec())
}

unsafe fn read_loop(s: *mut IBStream) -> Vec<u8> {
    let Some(stream) = ComRef::from_raw(s) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    let mut buf = [0u8; 4096];
    if fault(f::STATE_READ_NEGATIVE) {
        let mut got = 0i32;
        stream.read(buf.as_mut_ptr() as *mut c_void, -1, &mut got);
    }
    if fault(f::STATE_READ_NULL) {
        let mut got = 0i32;
        stream.read(std::ptr::null_mut(), 16, &mut got);
    }
    loop {
        let mut got = 0i32;
        let r = stream.read(buf.as_mut_ptr() as *mut c_void, buf.len() as i32, &mut got);
        if r != kResultOk || got <= 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..got as usize]);
    }
    bytes
}

/// Reads the stream to its end, as the script says (from this thread or one of the plugin's own), keeps what
/// it read as the blob of `which`, and records what the stream's context was. Answers `(len, first)`: the
/// number of bytes and the first eight, little-endian.
pub(crate) unsafe fn read_blob(info: &Info, which: u32, s: *mut IBStream) -> (usize, i64) {
    inspect_context(info, s);
    let bytes = if fault(f::STATE_FROM_THREAD) {
        let p = s as usize;
        std::thread::spawn(move || unsafe { read_loop(p as *mut IBStream) })
            .join()
            .unwrap_or_default()
    } else {
        read_loop(s)
    };
    let mut first = [0u8; 8];
    let n = bytes.len().min(8);
    first[..n].copy_from_slice(&bytes[..n]);
    let len = bytes.len();
    if let Some(slot) = received().get_mut(which as usize) {
        *slot = Some(bytes);
    }
    (len, i64::from_le_bytes(first))
}

unsafe fn write_loop(s: *mut IBStream, bytes: &[u8]) -> usize {
    let Some(stream) = ComRef::from_raw(s) else {
        return 0;
    };
    if bytes.is_empty() {
        return 0;
    }
    let mut written = 0i32;
    let r = stream.write(
        bytes.as_ptr() as *mut c_void,
        bytes.len() as i32,
        &mut written,
    );
    if r == kResultOk {
        written.max(0) as usize
    } else {
        0
    }
}

/// Writes `bytes` to the stream, as the script says; how many it took.
pub(crate) unsafe fn write_blob(info: &Info, s: *mut IBStream, bytes: &[u8]) -> usize {
    inspect_context(info, s);
    if fault(f::STATE_KEEP_STREAM)
        && let Some(c) = ComRef::from_raw(s)
    {
        *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Held(c.to_com_ptr()));
    }
    if fault(f::STATE_FROM_THREAD) {
        let p = s as usize;
        let owned = bytes.to_vec();
        std::thread::spawn(move || unsafe { write_loop(p as *mut IBStream, &owned) })
            .join()
            .unwrap_or(0)
    } else {
        write_loop(s, bytes)
    }
}

/// Writes four more bytes to the kept stream; the `tresult`, or -1 if none is kept.
pub(crate) unsafe fn late_write() -> i32 {
    let kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(Held(p)) = kept.as_ref() else {
        return -1;
    };
    let mut written = 0i32;
    let bytes = [9u8; 4];
    p.write(bytes.as_ptr() as *mut c_void, 4, &mut written)
}

/// Lets the kept stream go.
pub(crate) fn release_kept() {
    let old = KEPT.lock().unwrap_or_else(PoisonError::into_inner).take();
    drop(old);
}

/// Asks the stream for `IStreamAttributes` and records what it says.
unsafe fn inspect_context(info: &Info, s: *mut IBStream) {
    let Some(stream) = ComRef::from_raw(s) else {
        return;
    };
    let Some(attrs) = stream.cast::<IStreamAttributes>() else {
        push(kind::STREAM_CONTEXT, 0, 0, i64::from(info.id), 0.0, 0.0);
        return;
    };
    let mut name = [0u16; 128];
    let r = attrs.getFileName(&mut name);
    let list = attrs.getAttributes();
    push(
        kind::STREAM_CONTEXT,
        1,
        i64::from(r),
        i64::from(info.id),
        0.0,
        f64::from(u8::from(!list.is_null())),
    );
    if r == kResultOk {
        let n = name.iter().position(|&u| u == 0).unwrap_or(128);
        push_text(kind::STREAM_CONTEXT, &name[..n]);
    }
    let Some(list) = ComRef::from_raw(list) else {
        return;
    };
    let keys: [&std::ffi::CStr; 4] = [c"StateType", c"Name", c"FileName", c"FilePathString"];
    for (i, key) in keys.iter().enumerate() {
        let mut text = [0u16; 1024];
        let r = list.getString(key.as_ptr(), text.as_mut_ptr(), (text.len() * 2) as u32);
        push(
            kind::STREAM_CONTEXT_ATTR,
            i as i64,
            i64::from(r),
            i64::from(info.id),
            0.0,
            0.0,
        );
        if r == kResultOk {
            let n = text.iter().position(|&u| u == 0).unwrap_or(text.len());
            push_text(kind::STREAM_CONTEXT_ATTR, &text[..n]);
        }
    }
}

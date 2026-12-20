//! `IConnectionPoint` of the plugin's objects: keep the peer, record the messages.

use std::ffi::c_char;

use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Steinberg::Vst::{
    IAttributeListTrait, IConnectionPoint, IMessage, IMessageTrait,
};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kResultOk, tresult};

use crate::object::{Info, peer_clear, peer_set};
use crate::record::{kind, push, push_text};
use crate::state::{call, fault, fault as f, res};
use crate::text::read_cz;

pub(crate) unsafe fn connect(info: &Info, other: *mut IConnectionPoint) -> tresult {
    info.check(call::CONNECT, &Info::LIVE);
    let mut r = res(call::CONNECT, kResultOk);
    if info.role == crate::record::role::CONTROLLER {
        r = res(call::CONTROLLER_CONNECT, r);
    }
    info.rec(
        kind::CONNECT,
        i64::from(!other.is_null()),
        i64::from(r),
        0.0,
    );
    if r == kResultOk
        && let Some(o) = ComRef::from_raw(other)
    {
        peer_set(info.id, info.role, o.to_com_ptr());
        if crate::state::fault(crate::state::fault::MESSAGE_IN_CONNECT) {
            let mut rec = crate::record::Record::default();
            crate::host_calls::host_call(
                crate::host_calls::host_call::CTX_CREATE_MESSAGE,
                0,
                0.0,
                &mut rec,
            );
        }
    }
    r
}

pub(crate) unsafe fn disconnect(info: &Info, other: *mut IConnectionPoint) -> tresult {
    info.check(call::DISCONNECT, &Info::LIVE);
    let r = res(call::DISCONNECT, kResultOk);
    info.rec(
        kind::DISCONNECT,
        i64::from(!other.is_null()),
        i64::from(r),
        0.0,
    );
    peer_clear(info.id);
    r
}

pub(crate) unsafe fn notify(info: &Info, message: *mut IMessage) -> tresult {
    info.check(call::NOTIFY, &Info::LIVE);
    let r = res(call::NOTIFY, kResultOk);
    let Some(m) = ComRef::from_raw(message) else {
        info.rec(kind::NOTIFY, 0, -1, f64::from(r));
        return if r == kResultOk { kInvalidArgument } else { r };
    };
    let id = read_cz(m.getMessageID(), 256);
    let has_id = !m.getMessageID().is_null();
    info.rec(
        kind::NOTIFY,
        1,
        if has_id { id.len() as i64 } else { -1 },
        f64::from(r),
    );
    let units: Vec<u16> = id.iter().map(|&b| u16::from(b)).collect();
    push_text(kind::NOTIFY, &units);
    if id == b"DataExchange" {
        crate::exchange::on_message(&m);
    }
    if crate::state::fault(crate::state::fault::REPLY_IN_NOTIFY) && id == b"ping" {
        // The reply goes through the peer, from inside this call.
        let mut rec = crate::record::Record::default();
        crate::host_calls::host_call(
            crate::host_calls::host_call::CTX_CREATE_MESSAGE,
            0,
            0.0,
            &mut rec,
        );
    }
    if let Some(attrs) = ComRef::from_raw(m.getAttributes()) {
        let key = |s: &'static [u8]| s.as_ptr() as *const c_char;
        let mut int = 0i64;
        let rr = attrs.getInt(key(b"int\0"), &mut int);
        push(kind::MESSAGE_ATTRIBUTE, 0, i64::from(rr), int, 0.0, 0.0);
        let mut float = 0f64;
        let rr = attrs.getFloat(key(b"float\0"), &mut float);
        push(kind::MESSAGE_ATTRIBUTE, 1, i64::from(rr), 0, float, 0.0);
        let mut text = [0u16; 128];
        let rr = attrs.getString(key(b"string\0"), text.as_mut_ptr(), 256);
        let n = text.iter().position(|&u| u == 0).unwrap_or(128);
        push(
            kind::MESSAGE_ATTRIBUTE,
            2,
            i64::from(rr),
            n as i64,
            0.0,
            0.0,
        );
        if rr == kResultOk {
            push_text(kind::MESSAGE_ATTRIBUTE, &text[..n]);
        }
        let mut data: *const std::ffi::c_void = std::ptr::null();
        let mut size = 0u32;
        let rr = attrs.getBinary(key(b"binary\0"), &mut data, &mut size);
        let first = if rr == kResultOk && !data.is_null() && size > 0 {
            f64::from(*(data as *const u8))
        } else {
            -1.0
        };
        push(
            kind::MESSAGE_ATTRIBUTE,
            3,
            i64::from(rr),
            i64::from(size),
            0.0,
            first,
        );
    }
    if fault(f::MESSAGE_KEEP) {
        *KEPT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(crate::com::Held(m.to_com_ptr()));
    }
    if fault(f::MESSAGE_OVER_RELEASE) {
        if let Some(list) = ComRef::from_raw(m.getAttributes()) {
            crate::com::raw_release(list.as_ptr() as *mut std::ffi::c_void);
        }
        crate::com::raw_release(message as *mut std::ffi::c_void);
    }
    r
}

static KEPT: std::sync::Mutex<Option<crate::com::Held<IMessage>>> = std::sync::Mutex::new(None);

/// Reads the kept message (see [`fault::MESSAGE_KEEP`](crate::fault::MESSAGE_KEEP)) and records it; false if
/// none is kept.
pub(crate) unsafe fn read_kept() -> bool {
    let kept = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(crate::com::Held(m)) = kept.as_ref() else {
        return false;
    };
    let id = m.getMessageID();
    let len = if id.is_null() {
        -1
    } else {
        read_cz(id, 256).len() as i64
    };
    let list = m.getAttributes();
    let (mut int, mut r) = (0i64, -1);
    if let Some(attrs) = ComRef::from_raw(list) {
        r = attrs.getInt(c"int".as_ptr(), &mut int);
    }
    push(
        kind::KEPT_MESSAGE,
        len,
        i64::from(!list.is_null()),
        int,
        0.0,
        f64::from(r),
    );
    true
}

/// Lets the kept message go.
pub(crate) fn release_kept() {
    let old = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    drop(old);
}

//! Calls the plugin makes on the host when a test asks, and what it records of the host context.

use std::ffi::c_void;

use tutti_vst3_sys::Steinberg::Vst::{
    IAttributeList, IAttributeListTrait, IComponentHandler2, IComponentHandler2Trait,
    IComponentHandler3, IComponentHandler3Trait, IComponentHandlerBusActivation,
    IComponentHandlerBusActivationTrait, IComponentHandlerSystemTime,
    IComponentHandlerSystemTimeTrait, IComponentHandlerTrait, IHostApplication,
    IHostApplicationTrait, IMessage, IMessageTrait, IPlugInterfaceSupport,
    IPlugInterfaceSupportTrait, IProgress, IProgressTrait, IUnitHandler, IUnitHandler2,
    IUnitHandler2Trait, IUnitHandlerTrait,
};
use tutti_vst3_sys::Steinberg::{FUnknown, FUnknown_iid, TUID, kNoInterface, kResultOk, tresult};
use tutti_vst3_sys::{ComPtr, ComRef, Interface};

use crate::com::{bytes_tuid, raw_query, raw_release};
use crate::ids::{UNKNOWN_CLASS, context_iid, handler_iid, support_iid, tuid};
use crate::object::{handler_get, host_get, peer_get};
use crate::record::{Record, kind, make, push, push_record, push_text};
use crate::text::utf16;

/// The kinds of `tutti_test_host_call`. Each uses the host context the most recent object kept (the one it
/// got in `initialize`, else the factory's `setHostContext`), the most recent component handler, and the
/// peers of the connections. A call whose object the plugin does not hold answers a code below. Every call
/// answers its `tresult` (also the `b` of its `HOST_CALL` record, whose `a` is the kind, `c`, `x`, `y` as
/// stated here), and completes normally if the host refuses.
pub mod host_call {
    /// `IComponentHandler::restartComponent(a)`.
    pub const HANDLER_RESTART: u32 = 1;
    /// `IComponentHandler::beginEdit(a)`.
    pub const BEGIN_EDIT: u32 = 2;
    /// `IComponentHandler::performEdit(a, b)`.
    pub const PERFORM_EDIT: u32 = 3;
    /// `IComponentHandler::endEdit(a)`.
    pub const END_EDIT: u32 = 4;
    /// `IComponentHandler2::setDirty(a != 0)`.
    pub const SET_DIRTY: u32 = 5;
    /// `IComponentHandler2::requestOpenEditor("editor")`.
    pub const REQUEST_OPEN_EDITOR: u32 = 6;
    /// `IComponentHandler2::startGroupEdit()`.
    pub const START_GROUP_EDIT: u32 = 7;
    /// `IComponentHandler2::finishGroupEdit()`.
    pub const FINISH_GROUP_EDIT: u32 = 8;
    /// `IComponentHandlerBusActivation::requestBusActivation(type, dir, index, state)` with
    /// `a = type | dir << 8 | index << 16 | state << 32`.
    pub const REQUEST_BUS_ACTIVATION: u32 = 9;
    /// `IProgress::start(a, "progress")`; `c` the progress id it wrote.
    pub const PROGRESS_START: u32 = 10;
    /// `IProgress::update(a, b)` (`a` the progress id).
    pub const PROGRESS_UPDATE: u32 = 11;
    /// `IProgress::finish(a)`.
    pub const PROGRESS_FINISH: u32 = 12;
    /// `IUnitHandler::notifyUnitSelection(a)`.
    pub const NOTIFY_UNIT_SELECTION: u32 = 13;
    /// `IUnitHandler::notifyProgramListChange(a & 0xFFFFFFFF, a >> 32)`.
    pub const NOTIFY_PROGRAM_LIST_CHANGE: u32 = 14;
    /// `IUnitHandler2::notifyUnitByBusChange()`.
    pub const NOTIFY_UNIT_BY_BUS_CHANGE: u32 = 15;
    /// `IComponentHandlerSystemTime::getSystemTime`; `c` the nanoseconds it wrote.
    pub const GET_SYSTEM_TIME: u32 = 16;
    /// `IComponentHandler3::createContextMenu(null, &a)` (`a` negative: a null parameter id pointer); `c` 1
    /// if the menu pointer is non-null (it is released).
    pub const CREATE_CONTEXT_MENU: u32 = 17;
    /// The host context's `IHostApplication::getName`; a `HOST_NAME` record (origin 3) and its `TEXT`
    /// follow.
    pub const CTX_GET_NAME: u32 = 18;
    /// `IHostApplication::createInstance(IMessage)`, set its id `"tutti-test-msg"` and the attributes
    /// `"int"` 42, `"float"` 2.5, `"string"` "héllo" and `"binary"` `[1, 2, 3, 4]`, and send it with
    /// `IConnectionPoint::notify` to a peer: `a` 0 the most recent, 1 the component's, 2 the controller's.
    /// `b` is the `notify` answer; `c` the `createInstance` answer; `x` how many of the four setters
    /// answered `kResultOk`.
    pub const CTX_CREATE_MESSAGE: u32 = 19;
    /// `IHostApplication::createInstance(IAttributeList)` and a `setInt` / `getInt` round trip of 42: `b` the
    /// `createInstance` answer; `c` 1 if it gave an object; `x` the int read; `y` the `getInt` answer.
    pub const CTX_CREATE_ATTRIBUTE_LIST: u32 = 20;
    /// `IHostApplication::createInstance` with a class id the host does not know: `b` the answer; `c` 1 if
    /// `*obj` was null afterwards; `x` 1 if it gave an object.
    pub const CTX_CREATE_BAD_CLASS: u32 = 21;
    /// `IPlugInterfaceSupport::isPlugInterfaceSupported` of the interface `a` of the table
    /// [`SUPPORT_TABLE`].
    pub const CTX_IS_PLUG_INTERFACE_SUPPORTED: u32 = 22;
    /// `queryInterface` on the component handler for the interface `a` of [`HANDLER_TABLE`]; `c` 1 if it
    /// gave a non-null pointer (released); `x` 1 if `*obj` was null afterwards. A `HOST_QUERY` record
    /// (origin 4) is made too.
    pub const QUERY_HANDLER: u32 = 23;
    /// `queryInterface` on the host context for the interface `a` of [`CONTEXT_TABLE`]; as
    /// `QUERY_HANDLER`, origin 3.
    pub const QUERY_CONTEXT: u32 = 24;
    /// The editor's gesture on parameter `a`, as a UI event on the calling thread would make it:
    /// `beginEdit(a)`, `performEdit(a, b / 2)`, `performEdit(a, b)`, `endEdit(a)`. The answer is the first
    /// that is not `kResultOk`, else `kResultOk`; `c` how many of the four answered `kResultOk`.
    pub const UI_GESTURE: u32 = 25;
    /// `IConnectionPoint::notify(null)` on a peer (`a` as in `CTX_CREATE_MESSAGE`), as a plugin half that
    /// answers from a thread of its own would: only for a call the host must refuse before it reads the
    /// message. The answer is the `notify` answer.
    pub const PEER_NOTIFY_NULL: u32 = 26;

    /// The host context is not kept.
    pub const NO_HOST: i32 = i32::MIN + 1;
    /// No component handler is kept.
    pub const NO_HANDLER: i32 = i32::MIN + 2;
    /// No connection peer is kept.
    pub const NO_PEER: i32 = i32::MIN + 3;
    /// The call kind is not one of these, or `a` is not in its table.
    pub const BAD_KIND: i32 = i32::MIN + 4;

    /// The interfaces `QUERY_CONTEXT` asks for, by `a`: 0 `FUnknown`, 1 `IHostApplication`, 2
    /// `IPlugInterfaceSupport`, 3 `IDataExchangeHandler`, 4 `IRunLoop`, 5 `IWaylandHost`, 6 `IMessage`, 7
    /// an id no host has.
    pub const CONTEXT_TABLE: &str = "FUnknown IHostApplication IPlugInterfaceSupport IDataExchangeHandler IRunLoop IWaylandHost IMessage unknown";
    /// The interfaces `QUERY_HANDLER` asks for, by `a`: 0 `FUnknown`, 1 `IComponentHandler`, 2
    /// `IComponentHandler2`, 3 `IComponentHandler3`, 4 `IComponentHandlerBusActivation`, 5
    /// `IComponentHandlerSystemTime`, 6 `IProgress`, 7 `IUnitHandler`, 8 `IUnitHandler2`, 9 an id no host has.
    pub const HANDLER_TABLE: &str = "FUnknown IComponentHandler IComponentHandler2 IComponentHandler3 IComponentHandlerBusActivation IComponentHandlerSystemTime IProgress IUnitHandler IUnitHandler2 unknown";
    /// The interfaces `CTX_IS_PLUG_INTERFACE_SUPPORTED` asks about, by `a`: 0 `IComponent`, 1
    /// `IAudioProcessor`, 2 `IEditController`, 3 `IConnectionPoint`, 4 `IUnitInfo`, 5
    /// `IProcessContextRequirements`, 6 `IAudioPresentationLatency`, 7 `IMidiMapping`, 8
    /// `INoteExpressionController`, 9 an id no host has, 10 `IParameterFinder`, 11 `IPlugViewContentScaleSupport`, 12 `IContextMenuTarget`, 13 `IDataExchangeReceiver`.
    pub const SUPPORT_TABLE: &str = "IComponent IAudioProcessor IEditController IConnectionPoint IUnitInfo IProcessContextRequirements IAudioPresentationLatency IMidiMapping INoteExpressionController unknown IParameterFinder IPlugViewContentScaleSupport IContextMenuTarget IDataExchangeReceiver";
}

fn non_null(p: *mut c_void) -> bool {
    !p.is_null() && p as usize != 1
}

/// Asks a host object for the interfaces of the context table (1 to 5), records the answers and the
/// host's name. `origin` is the `HOST_QUERY` origin.
pub(crate) unsafe fn inspect_host(origin: u32, ctx: *mut FUnknown) {
    for idx in 1..=5 {
        let Some(iid) = context_iid(idx) else {
            continue;
        };
        let q = raw_query(ctx, &tuid(iid));
        push(
            kind::HOST_QUERY,
            i64::from(origin),
            idx,
            i64::from(q.result),
            f64::from(u8::from(non_null(q.ptr))),
            f64::from(u8::from(q.null)),
        );
        if q.result == kResultOk && non_null(q.ptr) {
            if idx == 1 {
                record_host_name(q.ptr as *mut IHostApplication, origin);
            }
            raw_release(q.ptr);
        }
    }
}

/// Calls `getName` and records it as `HOST_NAME` and a text.
pub(crate) unsafe fn record_host_name(host: *mut IHostApplication, origin: u32) -> tresult {
    let Some(h) = ComRef::from_raw(host) else {
        return tutti_vst3_sys::Steinberg::kInvalidArgument;
    };
    let mut name = [0u16; 128];
    let r = h.getName(&mut name);
    push(
        kind::HOST_NAME,
        i64::from(origin),
        i64::from(r),
        0,
        0.0,
        0.0,
    );
    let n = name.iter().position(|&u| u == 0).unwrap_or(128);
    push_text(kind::HOST_NAME, &name[..n]);
    r
}

struct Out {
    r: tresult,
    c: i64,
    x: f64,
    y: f64,
}

fn out(r: tresult) -> Out {
    Out {
        r,
        c: 0,
        x: 0.0,
        y: 0.0,
    }
}

fn with_handler<I: Interface>(f: impl FnOnce(&ComPtr<I>) -> Out) -> Out {
    let Some(h) = handler_get() else {
        return out(host_call::NO_HANDLER);
    };
    match h.cast::<I>() {
        Some(p) => f(&p),
        None => out(kNoInterface),
    }
}

fn with_host<I: Interface>(f: impl FnOnce(&ComPtr<I>) -> Out) -> Out {
    let Some(h) = host_get() else {
        return out(host_call::NO_HOST);
    };
    match h.cast::<I>() {
        Some(p) => f(&p),
        None => out(kNoInterface),
    }
}

unsafe fn query(origin: u32, target: *mut FUnknown, iid: [u8; 16], index: i64) -> Out {
    let q = raw_query(target, &tuid(iid));
    push(
        kind::HOST_QUERY,
        i64::from(origin),
        index,
        i64::from(q.result),
        f64::from(u8::from(non_null(q.ptr))),
        f64::from(u8::from(q.null)),
    );
    let got = q.result == kResultOk && non_null(q.ptr);
    if got {
        raw_release(q.ptr);
    }
    Out {
        r: q.result,
        c: i64::from(got),
        x: f64::from(u8::from(q.null)),
        y: 0.0,
    }
}

/// Makes the call; see [`host_call`](mod@host_call).
pub(crate) unsafe fn host_call(kind_: u32, a: i64, b: f64, out_rec: *mut Record) -> i32 {
    use host_call as k;
    let o = match kind_ {
        k::HANDLER_RESTART => {
            with_handler::<tutti_vst3_sys::Steinberg::Vst::IComponentHandler>(|h| {
                out(h.restartComponent(a as i32))
            })
        }
        k::BEGIN_EDIT => with_handler::<tutti_vst3_sys::Steinberg::Vst::IComponentHandler>(|h| {
            out(h.beginEdit(a as u32))
        }),
        k::PERFORM_EDIT => with_handler::<tutti_vst3_sys::Steinberg::Vst::IComponentHandler>(|h| {
            out(h.performEdit(a as u32, b))
        }),
        k::END_EDIT => with_handler::<tutti_vst3_sys::Steinberg::Vst::IComponentHandler>(|h| {
            out(h.endEdit(a as u32))
        }),
        k::SET_DIRTY => with_handler::<IComponentHandler2>(|h| out(h.setDirty(u8::from(a != 0)))),
        k::REQUEST_OPEN_EDITOR => {
            with_handler::<IComponentHandler2>(|h| out(h.requestOpenEditor(c"editor".as_ptr())))
        }
        k::START_GROUP_EDIT => with_handler::<IComponentHandler2>(|h| out(h.startGroupEdit())),
        k::FINISH_GROUP_EDIT => with_handler::<IComponentHandler2>(|h| out(h.finishGroupEdit())),
        k::REQUEST_BUS_ACTIVATION => with_handler::<IComponentHandlerBusActivation>(|h| {
            out(h.requestBusActivation(
                (a & 0xFF) as i32,
                ((a >> 8) & 0xFF) as i32,
                ((a >> 16) & 0xFFFF) as i32,
                ((a >> 32) & 0xFF) as u8,
            ))
        }),
        k::PROGRESS_START => with_handler::<IProgress>(|h| {
            let desc = utf16("progress\0");
            let mut id = 0u64;
            let r = h.start(a as u32, desc.as_ptr(), &mut id);
            Out {
                r,
                c: id as i64,
                x: 0.0,
                y: 0.0,
            }
        }),
        k::PROGRESS_UPDATE => with_handler::<IProgress>(|h| out(h.update(a as u64, b))),
        k::PROGRESS_FINISH => with_handler::<IProgress>(|h| out(h.finish(a as u64))),
        k::NOTIFY_UNIT_SELECTION => {
            with_handler::<IUnitHandler>(|h| out(h.notifyUnitSelection(a as i32)))
        }
        k::NOTIFY_PROGRAM_LIST_CHANGE => with_handler::<IUnitHandler>(|h| {
            out(h.notifyProgramListChange((a & 0xFFFF_FFFF) as i32, (a >> 32) as i32))
        }),
        k::NOTIFY_UNIT_BY_BUS_CHANGE => {
            with_handler::<IUnitHandler2>(|h| out(h.notifyUnitByBusChange()))
        }
        k::GET_SYSTEM_TIME => with_handler::<IComponentHandlerSystemTime>(|h| {
            let mut ns = 0i64;
            let r = h.getSystemTime(&mut ns);
            Out {
                r,
                c: ns,
                x: 0.0,
                y: 0.0,
            }
        }),
        k::CREATE_CONTEXT_MENU => with_handler::<IComponentHandler3>(|h| {
            let id = a as u32;
            let p = if a < 0 {
                std::ptr::null()
            } else {
                &id as *const u32
            };
            let menu = h.createContextMenu(std::ptr::null_mut(), p);
            let got = !menu.is_null();
            if got {
                raw_release(menu as *mut c_void);
            }
            Out {
                r: kResultOk,
                c: i64::from(got),
                x: 0.0,
                y: 0.0,
            }
        }),
        k::UI_GESTURE => with_handler::<tutti_vst3_sys::Steinberg::Vst::IComponentHandler>(|h| {
            let id = a as u32;
            let answers = [
                h.beginEdit(id),
                h.performEdit(id, b / 2.0),
                h.performEdit(id, b),
                h.endEdit(id),
            ];
            Out {
                r: answers
                    .into_iter()
                    .find(|&r| r != kResultOk)
                    .unwrap_or(kResultOk),
                c: answers.iter().filter(|&&r| r == kResultOk).count() as i64,
                x: 0.0,
                y: 0.0,
            }
        }),
        k::CTX_GET_NAME => with_host::<IHostApplication>(|h| out(record_host_name(h.as_ptr(), 3))),
        k::CTX_CREATE_MESSAGE => create_message(a),
        k::PEER_NOTIFY_NULL => match peer_get(a) {
            Some(p) => {
                use tutti_vst3_sys::Steinberg::Vst::IConnectionPointTrait;
                out(p.notify(std::ptr::null_mut()))
            }
            None => out(host_call::NO_PEER),
        },
        k::CTX_CREATE_ATTRIBUTE_LIST => with_host::<IHostApplication>(|h| {
            let mut cid = bytes_tuid(IAttributeList::IID);
            let mut iid = cid;
            let mut obj: *mut c_void = std::ptr::null_mut();
            let r = h.createInstance(&mut cid, &mut iid, &mut obj);
            let Some(list) = ComPtr::<IAttributeList>::from_raw(obj as *mut IAttributeList) else {
                return Out {
                    r,
                    c: 0,
                    x: 0.0,
                    y: 0.0,
                };
            };
            let key = c"int".as_ptr();
            list.setInt(key, 42);
            let mut v = 0i64;
            let g = list.getInt(key, &mut v);
            Out {
                r,
                c: 1,
                x: v as f64,
                y: f64::from(g),
            }
        }),
        k::CTX_CREATE_BAD_CLASS => with_host::<IHostApplication>(|h| {
            let mut cid = tuid(UNKNOWN_CLASS);
            let mut iid = FUnknown_iid;
            let mut obj = std::ptr::dangling_mut::<c_void>();
            let r = h.createInstance(&mut cid, &mut iid, &mut obj);
            let got = non_null(obj);
            if got {
                raw_release(obj);
            }
            Out {
                r,
                c: i64::from(obj.is_null()),
                x: f64::from(u8::from(got)),
                y: 0.0,
            }
        }),
        k::CTX_IS_PLUG_INTERFACE_SUPPORTED => match support_iid(a) {
            Some(iid) => with_host::<IPlugInterfaceSupport>(|h| {
                let t: TUID = tuid(iid);
                out(h.isPlugInterfaceSupported(&t))
            }),
            None => out(k::BAD_KIND),
        },
        k::QUERY_HANDLER => match (handler_get(), handler_iid(a)) {
            (None, _) => out(k::NO_HANDLER),
            (_, None) => out(k::BAD_KIND),
            (Some(h), Some(iid)) => query(4, h.as_ptr() as *mut FUnknown, iid, a),
        },
        k::QUERY_CONTEXT => match (host_get(), context_iid(a)) {
            (None, _) => out(k::NO_HOST),
            (_, None) => out(k::BAD_KIND),
            (Some(h), Some(iid)) => query(3, h.as_ptr(), iid, a),
        },
        _ => out(k::BAD_KIND),
    };
    let r = make(
        kind::HOST_CALL,
        i64::from(kind_),
        i64::from(o.r),
        o.c,
        o.x,
        o.y,
    );
    push_record(r);
    if !out_rec.is_null() {
        out_rec.write(r);
    }
    o.r
}

unsafe fn create_message(peer: i64) -> Out {
    with_host::<IHostApplication>(|h| {
        let mut cid = bytes_tuid(IMessage::IID);
        let mut iid = cid;
        let mut obj: *mut c_void = std::ptr::null_mut();
        let created = h.createInstance(&mut cid, &mut iid, &mut obj);
        let Some(msg) = ComPtr::<IMessage>::from_raw(obj as *mut IMessage) else {
            return Out {
                r: created,
                c: i64::from(created),
                x: 0.0,
                y: 0.0,
            };
        };
        msg.setMessageID(c"tutti-test-msg".as_ptr());
        let mut ok = 0.0;
        if let Some(attrs) = ComRef::from_raw(msg.getAttributes()) {
            let text = utf16("h\u{e9}llo\0");
            let bin = [1u8, 2, 3, 4];
            ok += f64::from(u8::from(attrs.setInt(c"int".as_ptr(), 42) == kResultOk));
            ok += f64::from(u8::from(
                attrs.setFloat(c"float".as_ptr(), 2.5) == kResultOk,
            ));
            ok += f64::from(u8::from(
                attrs.setString(c"string".as_ptr(), text.as_ptr()) == kResultOk,
            ));
            ok += f64::from(u8::from(
                attrs.setBinary(c"binary".as_ptr(), bin.as_ptr() as *const c_void, 4) == kResultOk,
            ));
        }
        let Some(p) = peer_get(peer) else {
            return Out {
                r: host_call::NO_PEER,
                c: i64::from(created),
                x: ok,
                y: 0.0,
            };
        };
        use tutti_vst3_sys::Steinberg::Vst::IConnectionPointTrait;
        let r = p.notify(msg.as_ptr());
        Out {
            r,
            c: i64::from(created),
            x: ok,
            y: 0.0,
        }
    })
}

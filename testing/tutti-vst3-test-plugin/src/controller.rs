//! The edit controller: three parameters whose normalized values are fixed, and the state bytes.

use tutti_vst3_sys::Steinberg::Vst::ParameterInfo_::ParameterFlags_::{
    kCanAutomate, kIsHidden, kIsReadOnly,
};
use tutti_vst3_sys::Steinberg::Vst::{
    IComponentHandler, IConnectionPoint, IConnectionPointTrait, IEditController, IEditController2,
    IMessage, ParamID, ParamValue, ParameterInfo, String128, TChar,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, FUnknown, IBStream, IPlugView, IPluginBaseTrait, kInvalidArgument, kNotImplemented,
    kResultOk, tresult,
};
use tutti_vst3_sys::{Class, ComRef, Guid, Interface};

use crate::com::{Gate, Obj};
use crate::object::{Info, handler_set, host_set};
use crate::record::{kind, lifecycle, role};
use crate::state::{call, ext, ext_on, fault, res};
use crate::streams::{read_stream, write_stream};
use crate::text::{fill_w, read_z, utf16};

/// The parameter ids.
pub mod param {
    /// "Gain": normalized 0..1, plain = normalized * 2, default 0.5; can automate.
    pub const GAIN: u32 = 7;
    /// "Meter": read-only; the block peak is written to it in `process`.
    pub const METER: u32 = 9;
    /// "Hidden": hidden.
    pub const HIDDEN: u32 = 11;
}

/// The controller state: four bytes, this `u32` little-endian.
pub const CONTROLLER_STATE: u32 = 0xC0FF_EE01;

fn fixed(id: ParamID) -> f64 {
    match id {
        param::GAIN => 0.25,
        param::METER => 0.5,
        param::HIDDEN => 0.75,
        _ => 0.0,
    }
}

pub(crate) unsafe fn on_initialize(info: &Info, ctx: *mut FUnknown, origin: u32) -> tresult {
    let r = res(call::INITIALIZE, kResultOk);
    info.check(call::INITIALIZE, &[lifecycle::CREATED]);
    info.rec(
        kind::INITIALIZE,
        i64::from(!ctx.is_null()),
        i64::from(r),
        0.0,
    );
    if let Some(c) = ComRef::from_raw(ctx) {
        host_set(info.id, c.to_com_ptr());
        crate::host_calls::inspect_host(origin, ctx);
    }
    if r == kResultOk {
        info.set_state(lifecycle::INITIALIZED);
    }
    r
}

pub(crate) unsafe fn on_terminate(info: &Info) -> tresult {
    let r = res(call::TERMINATE, kResultOk);
    info.check(
        call::TERMINATE,
        &[lifecycle::INITIALIZED, lifecycle::SETUP_DONE],
    );
    info.rec(kind::TERMINATE, 0, i64::from(r), 0.0);
    info.set_state(lifecycle::TERMINATED);
    crate::object::slots_clear(info.id);
    r
}

fn live(info: &Info) {
    info.check(call::CONTROLLER_CALL, &Info::LIVE);
}

pub(crate) unsafe fn set_component_state(info: &Info, s: *mut IBStream) -> tresult {
    live(info);
    let (n, first) = read_stream(s);
    let r = res(call::CTRL_SET_COMPONENT_STATE, kResultOk);
    info.rec(
        kind::CTRL_SET_COMPONENT_STATE,
        n as i64,
        first,
        f64::from(r),
    );
    r
}

pub(crate) unsafe fn set_state(info: &Info, s: *mut IBStream) -> tresult {
    live(info);
    let (n, first) = read_stream(s);
    let r = res(call::CTRL_SET_STATE, kResultOk);
    info.rec(kind::CTRL_SET_STATE, n as i64, first, f64::from(r));
    r
}

pub(crate) unsafe fn get_state(info: &Info, s: *mut IBStream) -> tresult {
    live(info);
    let n = write_stream(s, &CONTROLLER_STATE.to_le_bytes());
    let r = res(call::CTRL_GET_STATE, kResultOk);
    info.rec(kind::CTRL_GET_STATE, n as i64, 0, f64::from(r));
    r
}

pub(crate) fn parameter_count(info: &Info) -> i32 {
    live(info);
    let n = if fault(crate::state::fault::PARAM_COUNT_NEGATIVE) {
        -3
    } else {
        3
    };
    info.rec(kind::GET_PARAMETER_COUNT, 0, 0, f64::from(n));
    n
}

pub(crate) unsafe fn parameter_info(info: &Info, index: i32, out: *mut ParameterInfo) -> tresult {
    live(info);
    let mut id = match index {
        0 => param::GAIN,
        1 => param::METER,
        2 => param::HIDDEN,
        _ => 0,
    };
    let r = if out.is_null() || !(0..3).contains(&index) {
        kInvalidArgument
    } else {
        if index == 2 && fault(crate::state::fault::PARAM_ID_HIGH) {
            id = 0x8000_0000 + param::HIDDEN;
        }
        let o = &mut *out;
        o.id = id;
        let (title, default, flags) = match index {
            0 => ("Gain", 0.5, kCanAutomate),
            1 => ("Meter", 0.0, kIsReadOnly),
            _ => ("Hidden", 0.0, kIsHidden),
        };
        fill_w(&mut o.title, &utf16(title));
        fill_w(&mut o.shortTitle, &utf16(title));
        fill_w(&mut o.units, &utf16(if index == 0 { "x" } else { "" }));
        o.stepCount = 0;
        o.defaultNormalizedValue = default;
        o.unitId = 0;
        o.flags = flags;
        kResultOk
    };
    info.rec(
        kind::GET_PARAMETER_INFO,
        i64::from(index),
        i64::from(r),
        f64::from(id),
    );
    r
}

fn plain(id: ParamID, norm: f64) -> f64 {
    if id == param::GAIN { norm * 2.0 } else { norm }
}

fn normalized(id: ParamID, plain: f64) -> f64 {
    if id == param::GAIN {
        plain / 2.0
    } else {
        plain
    }
}

pub(crate) unsafe fn string_by_value(
    info: &Info,
    id: ParamID,
    v: ParamValue,
    out: *mut String128,
) -> tresult {
    live(info);
    let known = matches!(id, param::GAIN | param::METER | param::HIDDEN);
    let r = if out.is_null() || !known {
        kInvalidArgument
    } else {
        fill_w(&mut *out, &utf16(&format!("{:.2}", plain(id, v))));
        kResultOk
    };
    info.rec(
        kind::GET_PARAM_STRING_BY_VALUE,
        i64::from(id),
        i64::from(r),
        v,
    );
    r
}

pub(crate) unsafe fn value_by_string(
    info: &Info,
    id: ParamID,
    s: *mut TChar,
    out: *mut ParamValue,
) -> tresult {
    live(info);
    let known = matches!(id, param::GAIN | param::METER | param::HIDDEN);
    let text = String::from_utf16_lossy(&read_z(s, 128));
    let parsed = text.trim().parse::<f64>().ok();
    let (r, v) = match (known, parsed, out.is_null()) {
        (true, Some(p), false) => {
            let v = normalized(id, p);
            *out = v;
            (kResultOk, v)
        }
        _ => (kInvalidArgument, 0.0),
    };
    info.rec(
        kind::GET_PARAM_VALUE_BY_STRING,
        i64::from(id),
        i64::from(r),
        v,
    );
    r
}

pub(crate) fn normalized_to_plain(info: &Info, id: ParamID, v: ParamValue) -> ParamValue {
    live(info);
    info.rec(kind::NORMALIZED_TO_PLAIN, i64::from(id), 0, v);
    plain(id, v)
}

pub(crate) fn plain_to_normalized(info: &Info, id: ParamID, v: ParamValue) -> ParamValue {
    live(info);
    info.rec(kind::PLAIN_TO_NORMALIZED, i64::from(id), 0, v);
    normalized(id, v)
}

pub(crate) fn param_normalized(info: &Info, id: ParamID) -> ParamValue {
    live(info);
    let v = if fault(crate::state::fault::PARAM_NORMALIZED_NAN) {
        f64::NAN
    } else if fault(crate::state::fault::PARAM_NORMALIZED_OUT_OF_RANGE) {
        1.5
    } else {
        fixed(id)
    };
    info.rec(kind::GET_PARAM_NORMALIZED, i64::from(id), 0, v);
    v
}

pub(crate) fn set_param_normalized(info: &Info, id: ParamID, v: ParamValue) -> tresult {
    live(info);
    let known = matches!(id, param::GAIN | param::METER | param::HIDDEN);
    let r = res(
        call::SET_PARAM_NORMALIZED,
        if known { kResultOk } else { kInvalidArgument },
    );
    info.rec(kind::SET_PARAM_NORMALIZED, i64::from(id), i64::from(r), v);
    r
}

pub(crate) unsafe fn set_component_handler(info: &Info, h: *mut IComponentHandler) -> tresult {
    live(info);
    let r = res(call::SET_COMPONENT_HANDLER, kResultOk);
    info.rec(
        kind::SET_COMPONENT_HANDLER,
        i64::from(!h.is_null()),
        i64::from(r),
        0.0,
    );
    match ComRef::from_raw(h) {
        Some(c) if r == kResultOk => handler_set(info.id, Some(c.to_com_ptr())),
        Some(_) => {}
        None => handler_set(info.id, None),
    }
    r
}

pub(crate) unsafe fn create_view(info: &Info, name: FIDString) -> *mut IPlugView {
    live(info);
    info.rec(kind::CREATE_VIEW, i64::from(!name.is_null()), 0, 0.0);
    std::ptr::null_mut()
}

pub(crate) fn ctrl2(info: &Info, which: i64, arg: i64) -> tresult {
    live(info);
    info.rec(kind::CTRL2_CALL, which, arg, 0.0);
    kNotImplemented
}

/// What the `edit_controller!` expansion names.
pub(crate) mod imports {
    pub(crate) use super::{
        create_view, ctrl2, get_state, normalized_to_plain, param_normalized, parameter_count,
        parameter_info, plain_to_normalized, set_component_handler, set_component_state,
        set_param_normalized, set_state, string_by_value, value_by_string,
    };
    pub(crate) use tutti_vst3_sys::Steinberg::Vst::{
        IComponentHandler, IEditController2Trait, IEditControllerTrait, KnobMode, ParamID,
        ParamValue, ParameterInfo, String128, TChar,
    };
    pub(crate) use tutti_vst3_sys::Steinberg::{FIDString, IBStream, IPlugView, tresult};
}

/// Implements `IEditController` and `IEditController2` for a type with an `info: Info` field.
macro_rules! edit_controller {
    ($t:ty) => {
        const _: () = {
            use $crate::controller::imports::*;
            impl IEditControllerTrait for $t {
                unsafe fn setComponentState(&self, state: *mut IBStream) -> tresult {
                    set_component_state(&self.info, state)
                }
                unsafe fn setState(&self, state: *mut IBStream) -> tresult {
                    set_state(&self.info, state)
                }
                unsafe fn getState(&self, state: *mut IBStream) -> tresult {
                    get_state(&self.info, state)
                }
                unsafe fn getParameterCount(&self) -> i32 {
                    parameter_count(&self.info)
                }
                unsafe fn getParameterInfo(
                    &self,
                    paramIndex: i32,
                    info: *mut ParameterInfo,
                ) -> tresult {
                    parameter_info(&self.info, paramIndex, info)
                }
                unsafe fn getParamStringByValue(
                    &self,
                    id: ParamID,
                    valueNormalized: ParamValue,
                    string: *mut String128,
                ) -> tresult {
                    string_by_value(&self.info, id, valueNormalized, string)
                }
                unsafe fn getParamValueByString(
                    &self,
                    id: ParamID,
                    string: *mut TChar,
                    valueNormalized: *mut ParamValue,
                ) -> tresult {
                    value_by_string(&self.info, id, string, valueNormalized)
                }
                unsafe fn normalizedParamToPlain(
                    &self,
                    id: ParamID,
                    valueNormalized: ParamValue,
                ) -> ParamValue {
                    normalized_to_plain(&self.info, id, valueNormalized)
                }
                unsafe fn plainParamToNormalized(
                    &self,
                    id: ParamID,
                    plainValue: ParamValue,
                ) -> ParamValue {
                    plain_to_normalized(&self.info, id, plainValue)
                }
                unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
                    param_normalized(&self.info, id)
                }
                unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
                    set_param_normalized(&self.info, id, value)
                }
                unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
                    set_component_handler(&self.info, handler)
                }
                unsafe fn createView(&self, name: FIDString) -> *mut IPlugView {
                    create_view(&self.info, name)
                }
            }
            impl IEditController2Trait for $t {
                unsafe fn setKnobMode(&self, mode: KnobMode) -> tresult {
                    ctrl2(&self.info, 0, i64::from(mode))
                }
                unsafe fn openHelp(&self, onlyCheck: u8) -> tresult {
                    ctrl2(&self.info, 1, i64::from(onlyCheck))
                }
                unsafe fn openAboutBox(&self, onlyCheck: u8) -> tresult {
                    ctrl2(&self.info, 2, i64::from(onlyCheck))
                }
            }
        };
    };
}
pub(crate) use edit_controller;

/// The gain effect's separate controller.
pub(crate) struct Ctrl {
    pub(crate) info: Info,
}

impl Ctrl {
    pub(crate) fn new() -> Ctrl {
        Ctrl {
            info: Info::new(role::CONTROLLER),
        }
    }
}

impl Drop for Ctrl {
    fn drop(&mut self) {
        self.info.destroyed();
    }
}

impl Class for Ctrl {
    type Interfaces = (IEditController, IEditController2, IConnectionPoint);
}

impl Obj for Ctrl {
    fn gate(&self, iid: &Guid) -> Gate {
        if (*iid == IEditController2::IID && !ext_on(ext::EDIT_CONTROLLER2))
            || (*iid == IConnectionPoint::IID && !ext_on(ext::CONNECTION_POINT))
        {
            return Gate::Deny;
        }
        Gate::Normal
    }
}

impl IPluginBaseTrait for Ctrl {
    unsafe fn initialize(&self, context: *mut FUnknown) -> tresult {
        on_initialize(&self.info, context, 2)
    }
    unsafe fn terminate(&self) -> tresult {
        on_terminate(&self.info)
    }
}

edit_controller!(Ctrl);

impl IConnectionPointTrait for Ctrl {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        crate::conn::connect(&self.info, other)
    }
    unsafe fn disconnect(&self, other: *mut IConnectionPoint) -> tresult {
        crate::conn::disconnect(&self.info, other)
    }
    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        crate::conn::notify(&self.info, message)
    }
}

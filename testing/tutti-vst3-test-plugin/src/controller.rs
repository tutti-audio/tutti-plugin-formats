//! The edit controller: seven parameters with ranges, steps, flags and a unit, their text both ways, and the
//! state bytes.

use std::sync::atomic::{AtomicU64, Ordering};

use tutti_vst3_sys::Steinberg::Vst::ParameterInfo_::ParameterFlags_::{
    kCanAutomate, kIsBypass, kIsHidden, kIsList, kIsProgramChange, kIsReadOnly, kIsWrapAround,
};
use tutti_vst3_sys::Steinberg::Vst::{
    IComponentHandler, IComponentHandlerTrait, IConnectionPoint, IConnectionPointTrait,
    IEditController, IEditController2, IEditControllerHostEditing, IKeyswitchController, IMessage,
    IMidiLearn, IMidiMapping, INoteExpressionController, INoteExpressionPhysicalUIMapping,
    IUnitInfo, ParamID, ParamValue, ParameterInfo, String128, TChar,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, FUnknown, IBStream, IPlugView, IPluginBaseTrait, kInvalidArgument, kResultFalse,
    kResultOk, tresult,
};
use tutti_vst3_sys::{Class, ComRef, Guid, Interface};

use crate::blob::{blob_or, read_blob, which, write_blob};
use crate::com::{Gate, Obj};
use crate::object::{Info, handler_get, handler_set, host_set};
use crate::record::{kind, lifecycle, role};
use crate::state::{call, ext, ext_on, fault, res};
use crate::text::{fill_w, read_z, utf16};

/// The parameter ids.
pub mod param {
    /// "Gain": continuous, plain = normalized * 2, default 0.5, unit "x"; can automate.
    pub const GAIN: u32 = 7;
    /// "Meter": read-only; the block peak is written to it in `process`.
    pub const METER: u32 = 9;
    /// "Hidden": hidden.
    pub const HIDDEN: u32 = 11;
    /// "Mode": a list of four values (step count 3: "Off", "Low", "Mid", "High"; plain = the index),
    /// default 1/3, in unit 1; not automatable.
    pub const MODE: u32 = 13;
    /// "Program": a program change of unit 1 with five values (step count 4), default 0; can automate.
    pub const PROGRAM: u32 = 15;
    /// "Bypass": the bypass toggle (step count 1), default 0; can automate.
    pub const BYPASS: u32 = 17;
    /// "Phase": wraps around, plain = normalized * 360 degrees, default 0.25; can automate.
    pub const PHASE: u32 = 19;
}

/// The controller state: four bytes, this `u32` little-endian (what `getState` writes unless the script
/// chose a blob).
pub const CONTROLLER_STATE: u32 = 0xC0FF_EE01;

struct Spec {
    id: ParamID,
    title: &'static str,
    short: &'static str,
    units: &'static str,
    steps: i32,
    default: f64,
    unit: i32,
    flags: i32,
}

const COUNT: usize = 7;

const SPECS: [Spec; COUNT] = [
    Spec {
        id: param::GAIN,
        title: "Gain",
        short: "Gn",
        units: "x",
        steps: 0,
        default: 0.5,
        unit: 0,
        flags: kCanAutomate,
    },
    Spec {
        id: param::METER,
        title: "Meter",
        short: "Mt",
        units: "",
        steps: 0,
        default: 0.0,
        unit: 0,
        flags: kIsReadOnly,
    },
    Spec {
        id: param::HIDDEN,
        title: "Hidden",
        short: "Hd",
        units: "",
        steps: 0,
        default: 0.0,
        unit: 0,
        flags: kIsHidden,
    },
    Spec {
        id: param::MODE,
        title: "Mode",
        short: "Md",
        units: "",
        steps: 3,
        default: 1.0 / 3.0,
        unit: 1,
        flags: kIsList,
    },
    Spec {
        id: param::PROGRAM,
        title: "Program",
        short: "Pg",
        units: "",
        steps: 4,
        default: 0.0,
        unit: 1,
        flags: kIsProgramChange | kCanAutomate,
    },
    Spec {
        id: param::BYPASS,
        title: "Bypass",
        short: "By",
        units: "",
        steps: 1,
        default: 0.0,
        unit: 0,
        flags: kIsBypass | kCanAutomate,
    },
    Spec {
        id: param::PHASE,
        title: "Phase",
        short: "Ph",
        units: "deg",
        steps: 0,
        default: 0.25,
        unit: 0,
        flags: kCanAutomate | kIsWrapAround,
    },
];

/// Set by `beginEditFromHost` under `FLIP_FLAGS_ON_BEGIN`: "Mode" is automatable from then on.
static FLIPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const MODES: [&str; 4] = ["Off", "Low", "Mid", "High"];

static VALUES: [AtomicU64; COUNT] = [
    AtomicU64::new(0.5f64.to_bits()),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new((1.0f64 / 3.0).to_bits()),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0.25f64.to_bits()),
];

fn slot(id: ParamID) -> Option<usize> {
    SPECS.iter().position(|s| s.id == id)
}

fn value_of(id: ParamID) -> f64 {
    slot(id).map_or(0.0, |i| f64::from_bits(VALUES[i].load(Ordering::SeqCst)))
}

fn store(id: ParamID, v: f64) {
    if let Some(i) = slot(id) {
        VALUES[i].store(v.to_bits(), Ordering::SeqCst);
    }
}

/// Puts the parameters back to their defaults.
pub(crate) fn reset_values() {
    FLIPPED.store(false, Ordering::SeqCst);
    for (spec, v) in SPECS.iter().zip(&VALUES) {
        v.store(spec.default.to_bits(), Ordering::SeqCst);
    }
}

pub(crate) unsafe fn on_initialize(info: &Info, ctx: *mut FUnknown, origin: u32) -> tresult {
    let mut r = res(call::INITIALIZE, kResultOk);
    if info.role == role::CONTROLLER && fault(crate::state::fault::CONTROLLER_INITIALIZE_FAILS) {
        r = kResultFalse;
    }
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
    crate::view_menu::count_on_terminate();
    #[cfg(target_os = "linux")]
    crate::view_loop::keep_host_for_release();
    crate::object::slots_clear(info.id);
    r
}

fn live(info: &Info) {
    info.check(call::CONTROLLER_CALL, &Info::LIVE);
}

pub(crate) unsafe fn set_component_state(info: &Info, s: *mut IBStream) -> tresult {
    live(info);
    let (n, first) = read_blob(info, which::CONTROLLER_COMPONENT, s);
    let r = res(call::CTRL_SET_COMPONENT_STATE, kResultOk);
    if n >= 4 {
        // The controller follows the component: its gain is the blob's (plain) gain, normalized.
        let plain = f32::from_le_bytes(first.to_le_bytes()[..4].try_into().unwrap_or([0; 4]));
        store(param::GAIN, (f64::from(plain) / 2.0).clamp(0.0, 1.0));
    }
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
    let (n, first) = read_blob(info, which::CONTROLLER, s);
    let r = res(call::CTRL_SET_STATE, kResultOk);
    info.rec(kind::CTRL_SET_STATE, n as i64, first, f64::from(r));
    r
}

pub(crate) unsafe fn get_state(info: &Info, s: *mut IBStream) -> tresult {
    live(info);
    let bytes = blob_or(1, &CONTROLLER_STATE.to_le_bytes());
    let n = write_blob(info, s, &bytes);
    let r = res(call::CTRL_GET_STATE, kResultOk);
    info.rec(kind::CTRL_GET_STATE, n as i64, 0, f64::from(r));
    r
}

pub(crate) fn parameter_count(info: &Info) -> i32 {
    live(info);
    let n = if fault(crate::state::fault::PARAM_COUNT_NEGATIVE) {
        -3
    } else if fault(crate::state::fault::PARAM_COUNT_HUGE) {
        i32::MAX
    } else if fault(crate::state::fault::PARAM_COUNT_ABOVE_CAP) {
        (1 << 20) + 1
    } else {
        COUNT as i32
    };
    info.rec(kind::GET_PARAMETER_COUNT, 0, 0, f64::from(n));
    n
}

pub(crate) unsafe fn parameter_info(info: &Info, index: i32, out: *mut ParameterInfo) -> tresult {
    live(info);
    let spec = usize::try_from(index).ok().and_then(|i| SPECS.get(i));
    let mut id = spec.map_or(0, |s| s.id);
    let failing =
        index as usize == COUNT - 1 && fault(crate::state::fault::PARAM_INFO_FAILS_AT_LAST);
    let r = match spec {
        Some(spec) if !out.is_null() && !failing => {
            if index == 2 && fault(crate::state::fault::PARAM_ID_HIGH) {
                id = 0x8000_0000 + param::HIDDEN;
            }
            if index == 4 && fault(crate::state::fault::PARAM_DUPLICATE_ID) {
                id = param::MODE;
            }
            let o = &mut *out;
            o.id = id;
            let mut title = utf16(spec.title);
            if index == 3 && fault(crate::state::fault::PARAM_TITLE_EMPTY) {
                title.clear();
            }
            if index == 1 && fault(crate::state::fault::PARAM_TITLE_SURROGATE) {
                title = utf16("Me");
                title.push(0xD800);
            }
            fill_w(&mut o.title, &title);
            fill_w(&mut o.shortTitle, &utf16(spec.short));
            fill_w(&mut o.units, &utf16(spec.units));
            o.stepCount = if index == 3 && fault(crate::state::fault::PARAM_STEP_NEGATIVE) {
                -1
            } else {
                spec.steps
            };
            o.defaultNormalizedValue =
                if index == 4 && fault(crate::state::fault::PARAM_DEFAULT_OUT_OF_RANGE) {
                    1.5
                } else if index == 4 && fault(crate::state::fault::PARAM_DEFAULT_MINUS_ONE) {
                    -1.0
                } else {
                    spec.default
                };
            o.unitId = if index == 3 && fault(crate::state::fault::PARAM_UNIT_BELOW_MINUS_ONE) {
                -5
            } else {
                spec.unit
            };
            o.flags = spec.flags;
            if index == 3 && fault(crate::state::fault::PARAM_FLAGS_UNDEFINED) {
                o.flags |= 1 << 9;
            }
            if index == 3 && FLIPPED.load(Ordering::SeqCst) {
                o.flags |= kCanAutomate;
            }
            kResultOk
        }
        Some(_) if failing => kResultFalse,
        _ => kInvalidArgument,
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
    match id {
        param::GAIN => norm * 2.0,
        param::MODE => (norm * 3.0).round(),
        param::PROGRAM => (norm * 4.0).round(),
        param::BYPASS => norm.round(),
        param::PHASE if crate::extras::fault(crate::extras::extra_fault::PHASE_FALLS) => {
            360.0 - norm * 360.0
        }
        param::PHASE => norm * 360.0,
        _ => norm,
    }
}

fn normalized(id: ParamID, plain: f64) -> f64 {
    match id {
        param::GAIN => plain / 2.0,
        param::MODE => plain / 3.0,
        param::PROGRAM => plain / 4.0,
        param::PHASE => plain / 360.0,
        _ => plain,
    }
}

fn shown(id: ParamID, norm: f64) -> String {
    let p = plain(id, norm);
    match id {
        param::MODE => MODES[(p as usize).min(3)].to_owned(),
        param::PROGRAM => format!("P{}", p as i64),
        param::BYPASS => if p >= 0.5 { "on" } else { "off" }.to_owned(),
        param::PHASE => format!("{p:.0}"),
        _ => format!("{p:.2}"),
    }
}

fn parsed(id: ParamID, text: &str) -> Option<f64> {
    let text = text.trim();
    match id {
        param::MODE => MODES
            .iter()
            .position(|m| m.eq_ignore_ascii_case(text))
            .map(|i| normalized(id, i as f64)),
        param::BYPASS => match text {
            "on" => Some(1.0),
            "off" => Some(0.0),
            _ => None,
        },
        param::PROGRAM => text
            .strip_prefix('P')
            .and_then(|n| n.parse::<f64>().ok())
            .map(|n| normalized(id, n)),
        _ => text.parse::<f64>().ok().map(|p| normalized(id, p)),
    }
}

pub(crate) unsafe fn string_by_value(
    info: &Info,
    id: ParamID,
    v: ParamValue,
    out: *mut String128,
) -> tresult {
    live(info);
    let r = if out.is_null() || slot(id).is_none() {
        kInvalidArgument
    } else if res(call::PARAM_STRING_BY_VALUE, kResultOk) != kResultOk {
        res(call::PARAM_STRING_BY_VALUE, kResultOk)
    } else {
        let mut text = utf16(&shown(id, v));
        if fault(crate::state::fault::PARAM_TEXT_SURROGATE) {
            text = utf16("x");
            text.push(0xD800);
        }
        fill_w(&mut *out, &text);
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
    let text = String::from_utf16_lossy(&read_z(s, 128));
    let parsed = if slot(id).is_some() {
        parsed(id, &text)
    } else {
        None
    };
    let overridden = res(call::PARAM_VALUE_BY_STRING, kResultOk);
    let (r, v) = match (parsed, out.is_null()) {
        _ if overridden != kResultOk => (overridden, 0.0),
        (Some(v), false) => {
            let v = if fault(crate::state::fault::VALUE_BY_STRING_OUT_OF_RANGE) {
                1.5
            } else {
                v
            };
            *out = v;
            (kResultOk, v)
        }
        _ => (kResultFalse, 0.0),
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
    if fault(crate::state::fault::PLAIN_NOT_FINITE) {
        return f64::NAN;
    }
    plain(id, v)
}

pub(crate) fn plain_to_normalized(info: &Info, id: ParamID, v: ParamValue) -> ParamValue {
    live(info);
    info.rec(kind::PLAIN_TO_NORMALIZED, i64::from(id), 0, v);
    if fault(crate::state::fault::NORMALIZED_OUT_OF_RANGE) {
        return 2.0;
    }
    normalized(id, v)
}

pub(crate) fn param_normalized(info: &Info, id: ParamID) -> ParamValue {
    live(info);
    let v = if fault(crate::state::fault::PARAM_NORMALIZED_NAN) {
        f64::NAN
    } else if fault(crate::state::fault::PARAM_NORMALIZED_OUT_OF_RANGE) {
        1.5
    } else {
        value_of(id)
    };
    info.rec(kind::GET_PARAM_NORMALIZED, i64::from(id), 0, v);
    v
}

pub(crate) unsafe fn set_param_normalized(info: &Info, id: ParamID, v: ParamValue) -> tresult {
    live(info);
    let known = slot(id).is_some();
    let r = res(
        call::SET_PARAM_NORMALIZED,
        if known { kResultOk } else { kInvalidArgument },
    );
    if known && r == kResultOk {
        store(id, v);
    }
    info.rec(kind::SET_PARAM_NORMALIZED, i64::from(id), i64::from(r), v);
    if fault(crate::state::fault::ECHO_EDIT_IN_SET)
        && let Some(h) = handler_get()
    {
        h.performEdit(id, v);
    }
    if fault(crate::state::fault::ECHO_OTHER_EDIT_IN_SET)
        && let Some(h) = handler_get()
    {
        h.performEdit(param::METER, 0.5);
    }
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
    crate::view::create(name)
}

/// `IEditController2`: `setKnobMode` and `openHelp` answer `kResultOk`, `openAboutBox` `kResultFalse`.
pub(crate) fn ctrl2(info: &Info, which: i64, arg: i64) -> tresult {
    live(info);
    info.rec(kind::CTRL2_CALL, which, arg, 0.0);
    if which == 2 { kResultFalse } else { kResultOk }
}

/// `IEditControllerHostEditing`: records the call.
pub(crate) fn host_edit(info: &Info, which: i64, id: ParamID) -> tresult {
    live(info);
    info.rec(kind::HOST_EDIT, which, i64::from(id), 0.0);
    if which == 0 && fault(crate::state::fault::FLIP_FLAGS_ON_BEGIN) {
        FLIPPED.store(true, Ordering::SeqCst);
    }
    res(call::HOST_EDIT, kResultOk)
}

/// What the `edit_controller!` expansion names.
pub(crate) mod imports {
    pub(crate) use super::{
        create_view, ctrl2, get_state, normalized_to_plain, param_normalized, parameter_count,
        parameter_info, plain_to_normalized, set_component_handler, set_component_state,
        set_param_normalized, set_state, string_by_value, value_by_string,
    };
    pub(crate) use tutti_vst3_sys::Steinberg::Vst::{
        IComponentHandler, IEditController2Trait, IEditControllerHostEditingTrait,
        IEditControllerTrait, KnobMode, ParamID, ParamValue, ParameterInfo, String128, TChar,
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
            impl IEditControllerHostEditingTrait for $t {
                unsafe fn beginEditFromHost(&self, id: ParamID) -> tresult {
                    $crate::controller::host_edit(&self.info, 0, id)
                }
                unsafe fn endEditFromHost(&self, id: ParamID) -> tresult {
                    $crate::controller::host_edit(&self.info, 1, id)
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
    type Interfaces = (
        IEditController,
        IEditController2,
        IEditControllerHostEditing,
        IConnectionPoint,
        IUnitInfo,
        INoteExpressionController,
        IKeyswitchController,
        INoteExpressionPhysicalUIMapping,
        IMidiMapping,
        IMidiLearn,
        tutti_vst3_sys::Steinberg::Vst::ChannelContext::IInfoListener,
        tutti_vst3_sys::Steinberg::Vst::IXmlRepresentationController,
        tutti_vst3_sys::Steinberg::Vst::IAutomationState,
        tutti_vst3_sys::Steinberg::Vst::IParameterFunctionName,
        tutti_vst3_sys::Steinberg::Vst::IRemapParamID,
    );
}

impl Obj for Ctrl {
    fn gate(&self, iid: &Guid) -> Gate {
        if (*iid == IEditController2::IID && !ext_on(ext::EDIT_CONTROLLER2))
            || (*iid == IEditControllerHostEditing::IID && !ext_on(ext::HOST_EDITING))
            || (*iid == IConnectionPoint::IID && !ext_on(ext::CONNECTION_POINT))
            || crate::extras::denied(iid)
        {
            return Gate::Deny;
        }
        Gate::Normal
    }
}

crate::extras::extras_controller!(Ctrl);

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

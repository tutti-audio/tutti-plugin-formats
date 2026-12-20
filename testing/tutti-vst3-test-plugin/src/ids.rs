//! The class ids and the interface id tables.

use tutti_vst3_sys::Steinberg::Vst::{
    IAudioPresentationLatency, IAudioProcessor, IComponent, IComponentHandler, IComponentHandler2,
    IComponentHandler3, IComponentHandlerBusActivation, IComponentHandlerSystemTime,
    IConnectionPoint, IDataExchangeHandler, IEditController, IHostApplication, IMessage,
    IMidiMapping, INoteExpressionController, IProcessContextRequirements, IProgress, IUnitHandler,
    IUnitHandler2, IUnitInfo,
};
use tutti_vst3_sys::Steinberg::{
    FUnknown_iid, IPluginBase_iid, IPluginCompatibility_iid, IWaylandHost, Linux::IRunLoop, TUID,
    Vst::IPlugInterfaceSupport,
};
use tutti_vst3_sys::{Interface, uid};

use crate::com::bytes_tuid;

const fn bytes(t: TUID) -> [u8; 16] {
    let mut out = [0u8; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = t[i] as u8;
        i += 1;
    }
    out
}

/// The class id of "Tutti Test Gain" (class 0), as the bytes of a `TUID` on the running OS.
pub const GAIN_CLASS: [u8; 16] = bytes(uid(0x5455_5454, 0x4956_5433, 0x5445_5354, 0x4741_494E));
/// The class id of "Tutti Test Gain Controller" (class 1).
pub const GAIN_CONTROLLER_CLASS: [u8; 16] =
    bytes(uid(0x5455_5454, 0x4956_5433, 0x5445_5354, 0x4743_5452));
/// The class id of "Tutti Test Instrument" (class 2).
pub const INSTRUMENT_CLASS: [u8; 16] =
    bytes(uid(0x5455_5454, 0x4956_5433, 0x5445_5354, 0x494E_5354));
/// The class id of "Tutti Test Compatibility" (class 3).
pub const COMPAT_CLASS: [u8; 16] = bytes(uid(0x5455_5454, 0x4956_5433, 0x5445_5354, 0x434F_4D50));
/// A class id the factory does not know.
pub const UNKNOWN_CLASS: [u8; 16] = bytes(uid(0xDEAD_BEEF, 0x0BAD_F00D, 0x1234_5678, 0x9ABC_DEF0));

/// The class id of "Tutti Test Gain", as the bytes of a `TUID` on the running OS.
pub fn gain_class_tuid() -> [u8; 16] {
    GAIN_CLASS
}

/// The class id of "Tutti Test Gain Controller".
pub fn gain_controller_class_tuid() -> [u8; 16] {
    GAIN_CONTROLLER_CLASS
}

/// The class id of "Tutti Test Instrument".
pub fn instrument_class_tuid() -> [u8; 16] {
    INSTRUMENT_CLASS
}

/// The class id of "Tutti Test Compatibility".
pub fn compat_class_tuid() -> [u8; 16] {
    COMPAT_CLASS
}

/// The indices of the factory's classes (`FACTORY_CLASS_INFO`'s `b`, `CREATE_INSTANCE`'s `a`).
pub mod class {
    /// "Tutti Test Gain": an audio effect, with a separate controller.
    pub const GAIN: i64 = 0;
    /// "Tutti Test Gain Controller": the gain effect's edit controller.
    pub const GAIN_CONTROLLER: i64 = 1;
    /// "Tutti Test Instrument": an instrument that is its own edit controller.
    pub const INSTRUMENT: i64 = 2;
    /// "Tutti Test Compatibility": a `kPluginCompatibilityClass`.
    pub const COMPAT: i64 = 3;
}

pub(crate) fn class_index(cid: &[u8; 16]) -> i64 {
    [
        GAIN_CLASS,
        GAIN_CONTROLLER_CLASS,
        INSTRUMENT_CLASS,
        COMPAT_CLASS,
    ]
    .iter()
    .position(|c| c == cid)
    .map_or(-1, |i| i as i64)
}

fn b<I: Interface>() -> [u8; 16] {
    I::IID
}

/// The index of an interface id in the plugin's own table, for `CREATE_INSTANCE`'s `x`: 0 `FUnknown`, 1
/// `IPluginBase`, 2 `IComponent`, 3 `IAudioProcessor`, 4 `IEditController`, 5 `IConnectionPoint`, 6
/// `IPluginCompatibility`; -1 for any other.
pub(crate) fn iid_index(t: &[u8; 16]) -> i64 {
    let table = [
        bytes(FUnknown_iid),
        bytes(IPluginBase_iid),
        b::<IComponent>(),
        b::<IAudioProcessor>(),
        b::<IEditController>(),
        b::<IConnectionPoint>(),
        bytes(IPluginCompatibility_iid),
    ];
    table.iter().position(|i| i == t).map_or(-1, |i| i as i64)
}

/// The interfaces a host context is asked for: 0 `FUnknown`, 1 `IHostApplication`, 2
/// `IPlugInterfaceSupport`, 3 `IDataExchangeHandler`, 4 `IRunLoop`, 5 `IWaylandHost`, 6 `IMessage`, 7 an id
/// no host has. (`QUERY_CONTEXT`'s `a`, the `b` of a `HOST_QUERY` of origin 0 to 3.)
pub(crate) fn context_iid(i: i64) -> Option<[u8; 16]> {
    Some(match i {
        0 => bytes(FUnknown_iid),
        1 => b::<IHostApplication>(),
        2 => b::<IPlugInterfaceSupport>(),
        3 => b::<IDataExchangeHandler>(),
        4 => b::<IRunLoop>(),
        5 => b::<IWaylandHost>(),
        6 => b::<IMessage>(),
        7 => bytes(uid(0x0BAD_C0DE, 0x0BAD_C0DE, 0x0BAD_C0DE, 0x0BAD_C0DE)),
        _ => return None,
    })
}

/// The interfaces a component handler is asked for: 0 `FUnknown`, 1 `IComponentHandler`, 2
/// `IComponentHandler2`, 3 `IComponentHandler3`, 4 `IComponentHandlerBusActivation`, 5
/// `IComponentHandlerSystemTime`, 6 `IProgress`, 7 `IUnitHandler`, 8 `IUnitHandler2`, 9 an id no host has.
/// (`QUERY_HANDLER`'s `a`, the `b` of a `HOST_QUERY` of origin 4.)
pub(crate) fn handler_iid(i: i64) -> Option<[u8; 16]> {
    Some(match i {
        0 => bytes(FUnknown_iid),
        1 => b::<IComponentHandler>(),
        2 => b::<IComponentHandler2>(),
        3 => b::<IComponentHandler3>(),
        4 => b::<IComponentHandlerBusActivation>(),
        5 => b::<IComponentHandlerSystemTime>(),
        6 => b::<IProgress>(),
        7 => b::<IUnitHandler>(),
        8 => b::<IUnitHandler2>(),
        9 => bytes(uid(0x0BAD_C0DE, 0x0BAD_C0DE, 0x0BAD_C0DE, 0x0BAD_C0DE)),
        _ => return None,
    })
}

/// The interfaces `IPlugInterfaceSupport::isPlugInterfaceSupported` is asked about: 0 `IComponent`, 1
/// `IAudioProcessor`, 2 `IEditController`, 3 `IConnectionPoint`, 4 `IUnitInfo`, 5
/// `IProcessContextRequirements`, 6 `IAudioPresentationLatency`, 7 `IMidiMapping`, 8
/// `INoteExpressionController`, 9 an id no host has, 10 `IParameterFinder`, 11
/// `IPlugViewContentScaleSupport`, 12 `IContextMenuTarget`.
pub(crate) fn support_iid(i: i64) -> Option<[u8; 16]> {
    Some(match i {
        0 => b::<IComponent>(),
        1 => b::<IAudioProcessor>(),
        2 => b::<IEditController>(),
        3 => b::<IConnectionPoint>(),
        4 => b::<IUnitInfo>(),
        5 => b::<IProcessContextRequirements>(),
        6 => b::<IAudioPresentationLatency>(),
        7 => b::<IMidiMapping>(),
        8 => b::<INoteExpressionController>(),
        9 => bytes(uid(0x0BAD_C0DE, 0x0BAD_C0DE, 0x0BAD_C0DE, 0x0BAD_C0DE)),
        10 => b::<tutti_vst3_sys::Steinberg::Vst::IParameterFinder>(),
        11 => b::<tutti_vst3_sys::Steinberg::IPlugViewContentScaleSupport>(),
        12 => b::<tutti_vst3_sys::Steinberg::Vst::IContextMenuTarget>(),
        13 => b::<tutti_vst3_sys::Steinberg::Vst::IDataExchangeReceiver>(),
        _ => return None,
    })
}

pub(crate) fn tuid(b: [u8; 16]) -> TUID {
    bytes_tuid(b)
}

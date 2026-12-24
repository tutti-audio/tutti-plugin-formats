//! The interfaces of `ivstunits.h`, `ivstnoteexpression.h`, `ivstphysicalui.h`, `ivstmidicontrollers.h`,
//! `ivstmidilearn.h`, `ivstchannelcontextinfo.h`, `ivstrepresentation.h`, `ivstautomationstate.h` and the
//! other optional interfaces of the edit controller and the component.
//!
//! They have script words of their own, apart from [`ext`](crate::ext) and [`fault`](mod@crate::fault):
//! [`tutti_test_set_extra_exts`](crate::tutti_test_set_extra_exts) chooses which of them answer
//! `queryInterface` ([`extra_ext`]; the default is none) and
//! [`tutti_test_set_extra_fault`](crate::tutti_test_set_extra_fault) which answers are malformed
//! ([`extra_fault`]; the default is none). Every call is an [`kind::EXTRA_CALL`] record whose `a` is one of
//! [`extra_call`]; `b` and `y` are its arguments, by call.
//!
//! The controller-side interfaces are on the gain controller (the first fifteen interfaces the object list
//! holds), the rest on the component object of the gain effect and the instrument.
//!
//! # The data
//!
//! Units: 0 "Root" (no list), 1 "Strings" (parent 0, list 1), 2 "Keys" (parent 0, no list), 3 "Soft" (parent
//! 1, no list). Program lists: 1 "Presets" with the programs "Init", "Warm", "Bright"; 2 "Drums" with "Kit A"
//! and "Kit B". Program 0 of list 1 has the attribute `MusicalInstrument` "Piano" and no other attribute;
//! program 0 of list 2 has the pitch name "Kick" for key 36 and no other. `getUnitByBus` answers unit 1 for
//! the channels 0 to 7 of the event input bus 0 and unit 2 for the channels 8 to 15, `kResultFalse` for any
//! other bus. `selectUnit` accepts the units 0 to 3 and answers `kResultFalse` for another.
//! `getProgramData(1, i)` writes `[i, 0xAB, 0xCD]`; `getUnitData(1)` writes "unit-1";
//! `programDataSupported` is true for list 1, `unitDataSupported` for unit 1. Whatever `setProgramData`,
//! `setUnitData` or `setUnitProgramData` read is [`tutti_test_extra_received`](crate::tutti_test_extra_received).

use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Guid;
use tutti_vst3_sys::Interface;
use tutti_vst3_sys::Steinberg::Vst::{
    ChannelContext, IAttributeList, IAttributeListTrait, IAutomationState, IKeyswitchController,
    IMidiLearn, IMidiLearn2, IMidiMapping, IMidiMapping2, INoteExpressionController,
    INoteExpressionPhysicalUIMapping, IParameterFunctionName, IPrefetchableSupport,
    IProgramListData, IRemapParamID, IUnitData, IUnitInfo, IXmlRepresentationController,
    KeyswitchInfo, Midi1ControllerParamIDAssignment, Midi1ControllerParamIDAssignmentList,
    Midi2Controller, Midi2ControllerParamIDAssignment, Midi2ControllerParamIDAssignmentList,
    NoteExpressionTypeInfo, PhysicalUIMapList, ProgramListID, ProgramListInfo, RepresentationInfo,
    String128, TChar, UnitID, UnitInfo,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, IBStream, IBStreamTrait, TUID, kInternalError, kInvalidArgument, kResultFalse,
    kResultOk, tresult,
};

use crate::object::Info;
use crate::record::kind;
use crate::text::{fill_w, utf16};

/// Bits of `tutti_test_set_extra_exts`: the optional interfaces. Read when `queryInterface` is made.
pub mod extra_ext {
    /// The gain controller answers `IUnitInfo`.
    pub const UNIT_INFO: u32 = 1;
    /// The components answer `IProgramListData`.
    pub const PROGRAM_DATA: u32 = 1 << 1;
    /// The components answer `IUnitData`.
    pub const UNIT_DATA: u32 = 1 << 2;
    /// The gain controller answers `INoteExpressionController`.
    pub const NOTE_EXPRESSION: u32 = 1 << 3;
    /// The gain controller answers `IKeyswitchController`.
    pub const KEYSWITCH: u32 = 1 << 4;
    /// The gain controller answers `INoteExpressionPhysicalUIMapping`.
    pub const PHYSICAL_UI: u32 = 1 << 5;
    /// The gain controller answers `IMidiMapping`.
    pub const MIDI_MAPPING: u32 = 1 << 6;
    /// The instrument answers `IMidiMapping2`.
    pub const MIDI_MAPPING2: u32 = 1 << 7;
    /// The gain controller answers `IMidiLearn`.
    pub const MIDI_LEARN: u32 = 1 << 8;
    /// The instrument answers `IMidiLearn2`.
    pub const MIDI_LEARN2: u32 = 1 << 9;
    /// The gain controller answers `IInfoListener`.
    pub const INFO_LISTENER: u32 = 1 << 10;
    /// The gain controller answers `IXmlRepresentationController`.
    pub const XML: u32 = 1 << 11;
    /// The gain controller answers `IAutomationState`.
    pub const AUTOMATION_STATE: u32 = 1 << 12;
    /// The components answer `IPrefetchableSupport`.
    pub const PREFETCHABLE: u32 = 1 << 13;
    /// The gain controller answers `IParameterFunctionName`.
    pub const FUNCTION_NAME: u32 = 1 << 14;
    /// The gain controller answers `IRemapParamID`.
    pub const REMAP: u32 = 1 << 15;
}

/// Bits of `tutti_test_set_extra_fault`: answers that break a rule. All are off by default.
pub mod extra_fault {
    /// `getUnitCount` answers -1.
    pub const UNIT_COUNT_NEGATIVE: u64 = 1;
    /// `getUnitCount` answers 0.
    pub const UNIT_COUNT_ZERO: u64 = 1 << 1;
    /// `getUnitCount` answers 2000000.
    pub const UNIT_COUNT_HUGE: u64 = 1 << 2;
    /// Unit 3 has the id 2, which unit 2 has.
    pub const UNIT_DUPLICATE_ID: u64 = 1 << 3;
    /// Unit 2 has the id -5.
    pub const UNIT_NEGATIVE_ID: u64 = 1 << 4;
    /// Unit 2 is its own parent.
    pub const UNIT_PARENT_SELF: u64 = 1 << 5;
    /// Unit 2 has an empty name.
    pub const UNIT_NO_NAME: u64 = 1 << 6;
    /// Unit 3 has no parent and the id 5 (a second root).
    pub const UNIT_ORPHAN_ROOT: u64 = 1 << 7;
    /// Unit 2 has the parent -7.
    pub const UNIT_PARENT_BELOW_MINUS_ONE: u64 = 1 << 8;
    /// Unit 2 has the program list -7.
    pub const UNIT_LIST_BELOW_MINUS_ONE: u64 = 1 << 9;
    /// Unit 2's name has an unpaired surrogate.
    pub const UNIT_NAME_SURROGATE: u64 = 1 << 10;
    /// `getUnitInfo` of index 1 answers `kResultFalse`.
    pub const UNIT_MIDDLE_FALSE: u64 = 1 << 11;
    /// `getProgramListCount` answers -1.
    pub const LIST_COUNT_NEGATIVE: u64 = 1 << 12;
    /// List 2 has the id 1, which list 1 has.
    pub const LIST_DUPLICATE_ID: u64 = 1 << 13;
    /// List 2 has an empty name.
    pub const LIST_NO_NAME: u64 = 1 << 14;
    /// List 2 counts -3 programs.
    pub const LIST_PROGRAM_COUNT_NEGATIVE: u64 = 1 << 15;
    /// List 2 has the id -2.
    pub const LIST_NEGATIVE_ID: u64 = 1 << 16;
    /// Program 1 of list 1 has an empty name.
    pub const PROGRAM_NO_NAME: u64 = 1 << 17;
    /// `getProgramName` of program 1 of list 1 answers `kResultFalse`.
    pub const PROGRAM_MIDDLE_FALSE: u64 = 1 << 18;
    /// `getSelectedUnit` answers -4.
    pub const SELECTED_NEGATIVE: u64 = 1 << 19;
    /// `getUnitByBus` answers `kResultOk` with the unit -4.
    pub const BY_BUS_NEGATIVE: u64 = 1 << 20;
    /// Program 2 of list 1 has a name with an unpaired surrogate.
    pub const PROGRAM_NAME_SURROGATE: u64 = 1 << 21;
    /// `getNoteExpressionCount` answers -1.
    pub const NE_COUNT_NEGATIVE: u64 = 1 << 22;
    /// Expression 1 of the channel has the id `kInvalidTypeID`.
    pub const NE_INVALID_ID: u64 = 1 << 23;
    /// Expression 2 of the channel has the id 0, which expression 0 has.
    pub const NE_DUPLICATE_ID: u64 = 1 << 24;
    /// Expression 1 has the unit -4.
    pub const NE_UNIT_BELOW: u64 = 1 << 25;
    /// Expression 1 has the default value 1.5.
    pub const NE_VALUE_OUT_OF_RANGE: u64 = 1 << 26;
    /// Expression 1 has the step count -2.
    pub const NE_STEP_NEGATIVE: u64 = 1 << 27;
    /// Expression 1's associated parameter id is 0x80000001.
    pub const NE_ASSOCIATED_ID_HIGH: u64 = 1 << 28;
    /// `getNoteExpressionInfo` of index 1 answers `kResultFalse`.
    pub const NE_MIDDLE_FALSE: u64 = 1 << 29;
    /// Expression 0's title has an unpaired surrogate.
    pub const NE_TITLE_SURROGATE: u64 = 1 << 30;
    /// `getNoteExpressionValueByString` writes 2.5 and answers `kResultOk`.
    pub const NE_VALUE_BY_STRING_OUT_OF_RANGE: u64 = 1 << 31;
    /// `getKeyswitchCount` answers -1.
    pub const KS_COUNT_NEGATIVE: u64 = 1 << 32;
    /// Key switch 1 has the type 9.
    pub const KS_BAD_TYPE: u64 = 1 << 33;
    /// Key switch 1 has the highest key 200.
    pub const KS_KEY_OUT_OF_RANGE: u64 = 1 << 34;
    /// Key switch 1 has the remapped key -5.
    pub const KS_REMAP_BELOW: u64 = 1 << 35;
    /// `getKeyswitchInfo` of index 1 answers `kResultFalse`.
    pub const KS_MIDDLE_FALSE: u64 = 1 << 36;
    /// `getMidiControllerAssignment` of controller 1 answers `kResultOk` with the parameter id 0x80000001.
    pub const MAPPING_ID_HIGH: u64 = 1 << 37;
    /// `getNumMidi2ControllerAssignments` answers 2000000.
    pub const M2_COUNT_HUGE: u64 = 1 << 38;
    /// MIDI 2.0 assignment 1 has the channel 16.
    pub const M2_CHANNEL_HIGH: u64 = 1 << 39;
    /// MIDI 2.0 assignment 1 has the parameter id 0x80000001.
    pub const M2_PARAM_HIGH: u64 = 1 << 40;
    /// `getMidi2ControllerAssignments` and `getMidi1ControllerAssignments` answer `kResultFalse`.
    pub const M_FILL_FALSE: u64 = 1 << 41;
    /// MIDI 1.0 assignment 1 has the bus index -1.
    pub const M1_BUS_NEGATIVE: u64 = 1 << 42;
    /// MIDI 1.0 assignment 1 has the controller number -3.
    pub const M1_CONTROLLER_NEGATIVE: u64 = 1 << 43;
    /// MIDI 2.0 assignment 1 sets the reserved bit of its controller and nothing else is wrong.
    pub const M2_RESERVED_BIT: u64 = 1 << 44;
    /// The MIDI learn calls answer `kInternalError`.
    pub const LEARN_REFUSES: u64 = 1 << 45;
    /// `setChannelContextInfos` keeps a reference to the list (see `tutti_test_extra_kept`).
    pub const CHANNEL_KEEP: u64 = 1 << 46;
    /// `setChannelContextInfos` answers `kResultFalse`.
    pub const CHANNEL_REFUSES: u64 = 1 << 47;
    /// `getXmlRepresentationStream` answers `kResultFalse` for every remote.
    pub const XML_FALSE: u64 = 1 << 48;
    /// `getXmlRepresentationStream` answers `kInvalidArgument`.
    pub const XML_INVALID: u64 = 1 << 49;
    /// `setAutomationState` answers `kResultFalse`.
    pub const AUTOMATION_REFUSES: u64 = 1 << 50;
    /// `getPrefetchableSupport` answers 2 (not yet prefetchable).
    pub const PREFETCH_NOT_YET: u64 = 1 << 51;
    /// `getPrefetchableSupport` answers `kResultOk` with 7.
    pub const PREFETCH_BAD: u64 = 1 << 52;
    /// `getPrefetchableSupport` answers `kResultFalse`.
    pub const PREFETCH_REFUSES: u64 = 1 << 53;
    /// "DryWetMix" answers `kResultOk` with the parameter id 0x80000001.
    pub const FUNCTION_ID_HIGH: u64 = 1 << 54;
    /// `getCompatibleParamID` answers `kResultOk` with the parameter id 0x80000001.
    pub const REMAP_ID_HIGH: u64 = 1 << 55;
    /// Every live MIDI input answers `kResultFalse`: the plugin is not learning.
    pub const LEARN_FALSE: u64 = 1 << 56;
    /// `getPhysicalUIMapping` answers `kInternalError` for bus 0 channel 0.
    pub const PHYSICAL_REFUSES: u64 = 1 << 57;
    /// The second `IMidiMapping2` MIDI 1.0 assignment has the controller number 130, the first one the
    /// mapping does not carry.
    pub const M1_CONTROLLER_OUT: u64 = 1 << 58;
    /// `getNoteExpressionCount` answers 1048577 (one above the most a host lists).
    pub const NE_COUNT_ABOVE_CAP: u64 = 1 << 59;
    /// `getKeyswitchCount` answers 1048577 (one above the most a host lists).
    pub const KS_COUNT_ABOVE_CAP: u64 = 1 << 60;
    /// "Phase" falls: its plain value is `360 - normalized * 360`.
    pub const PHASE_FALLS: u64 = 1 << 61;
}

/// The values of the `a` of an [`kind::EXTRA_CALL`] record.
pub mod extra_call {
    /// `IUnitInfo::selectUnit`: `b` the unit id.
    pub const SELECT_UNIT: i64 = 1;
    /// `IUnitInfo::setUnitProgramData`: `b` the list or unit id, `y` the program index.
    pub const SET_UNIT_PROGRAM_DATA: i64 = 2;
    /// `IProgramListData::setProgramData`: `b` the list id, `y` the program index.
    pub const SET_PROGRAM_DATA: i64 = 3;
    /// `IUnitData::setUnitData`: `b` the unit id.
    pub const SET_UNIT_DATA: i64 = 4;
    /// `IMidiLearn::onLiveMIDIControllerInput`: `b` is `bus << 24 | channel << 16 | controller`.
    pub const LEARN1: i64 = 5;
    /// `IMidiLearn2::onLiveMidi2ControllerInput`: `b` is `bus << 24 | channel << 16`, `y` is `bank << 9 |
    /// registered << 8 | index`.
    pub const LEARN2_MIDI2: i64 = 6;
    /// `IMidiLearn2::onLiveMidi1ControllerInput`: `b` is `bus << 24 | channel << 16 | controller`.
    pub const LEARN2_MIDI1: i64 = 7;
    /// `IInfoListener::setChannelContextInfos`: `b` 1 if the list is non-null.
    pub const CHANNEL_CONTEXT: i64 = 8;
    /// An integer key of the channel context: `b` the key (0 "channel uid length", 1 "channel runtime id", 2
    /// "channel name length", 3 "channel color", 4 "channel index", 5 "channel index namespace order", 6
    /// "channel index namespace length", 7 "channel plugin location"), `y` its value. Only keys the list has.
    pub const CHANNEL_INT: i64 = 9;
    /// A text key of the channel context: `b` the key (0 "channel uid", 1 "channel name", 2 "channel index
    /// namespace"); a `TEXT` record with its text follows.
    pub const CHANNEL_TEXT: i64 = 10;
    /// The binary key "channel image": `b` its length, `y` its first byte; the bytes are
    /// `tutti_test_extra_received`.
    pub const CHANNEL_BINARY: i64 = 11;
    /// `IXmlRepresentationController::getXmlRepresentationStream`: `b` 1 for the answer `kResultOk`; four
    /// `TEXT` records follow (vendor, name, version, host).
    pub const XML: i64 = 12;
    /// `IAutomationState::setAutomationState`: `b` the state.
    pub const AUTOMATION_STATE: i64 = 13;
    /// `IParameterFunctionName::getParameterIDFromFunctionName`: `b` the unit; a `TEXT` record with the
    /// function name follows.
    pub const FUNCTION_NAME: i64 = 14;
    /// `IRemapParamID::getCompatibleParamID`: `b` the old id, `y` the first four bytes of the class id as a
    /// number.
    pub const REMAP: i64 = 15;
}

pub(crate) static EXTRA_EXTS: AtomicU32 = AtomicU32::new(0);
pub(crate) static EXTRA_FAULTS: AtomicU64 = AtomicU64::new(0);
static SELECTED: AtomicI32 = AtomicI32::new(0);
static RECEIVED: Mutex<Option<Vec<u8>>> = Mutex::new(None);

pub(crate) fn ext_on(bit: u32) -> bool {
    EXTRA_EXTS.load(Ordering::Relaxed) & bit != 0
}

pub(crate) fn fault(bit: u64) -> bool {
    EXTRA_FAULTS.load(Ordering::Relaxed) & bit != 0
}

/// Restores the default script.
pub(crate) fn reset() {
    EXTRA_EXTS.store(0, Ordering::SeqCst);
    EXTRA_FAULTS.store(0, Ordering::SeqCst);
    SELECTED.store(0, Ordering::SeqCst);
    *RECEIVED.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// The bytes the last data call read, if any.
pub(crate) fn received() -> Option<Vec<u8>> {
    RECEIVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Whether `iid` is an interface of this module that the script keeps from answering.
pub(crate) fn denied(iid: &Guid) -> bool {
    let off = |id: &Guid, own: &Guid, bit: u32| id == own && !ext_on(bit);
    off(iid, &IUnitInfo::IID, extra_ext::UNIT_INFO)
        || off(iid, &IProgramListData::IID, extra_ext::PROGRAM_DATA)
        || off(iid, &IUnitData::IID, extra_ext::UNIT_DATA)
        || off(
            iid,
            &INoteExpressionController::IID,
            extra_ext::NOTE_EXPRESSION,
        )
        || off(iid, &IKeyswitchController::IID, extra_ext::KEYSWITCH)
        || off(iid, &IMidiMapping::IID, extra_ext::MIDI_MAPPING)
        || off(iid, &IMidiMapping2::IID, extra_ext::MIDI_MAPPING2)
        || off(iid, &IMidiLearn::IID, extra_ext::MIDI_LEARN)
        || off(iid, &IMidiLearn2::IID, extra_ext::MIDI_LEARN2)
        || off(
            iid,
            &ChannelContext::IInfoListener::IID,
            extra_ext::INFO_LISTENER,
        )
        || off(iid, &IXmlRepresentationController::IID, extra_ext::XML)
        || off(iid, &IAutomationState::IID, extra_ext::AUTOMATION_STATE)
        || off(iid, &IPrefetchableSupport::IID, extra_ext::PREFETCHABLE)
        || off(iid, &IParameterFunctionName::IID, extra_ext::FUNCTION_NAME)
        || off(iid, &IRemapParamID::IID, extra_ext::REMAP)
        || off(
            iid,
            &INoteExpressionPhysicalUIMapping::IID,
            extra_ext::PHYSICAL_UI,
        )
}

/// Whether `iid` is one of the controller interfaces the instrument's component object answers (the gain
/// component is not its own controller, so it does not).
pub(crate) fn is_controller_only_of_component(iid: &Guid) -> bool {
    *iid == IMidiMapping::IID || *iid == IMidiMapping2::IID || *iid == IMidiLearn2::IID
}

fn call(info: &Info, which: i64, b: i64, y: f64) {
    info.rec(kind::EXTRA_CALL, which, b, y);
}

fn text(s: &str) -> Vec<u16> {
    utf16(s)
}

fn name(dst: &mut String128, s: &[u16]) {
    fill_w(dst, s);
}

const ROOT: i32 = 0;
const NONE: i32 = -1;

struct UnitRow {
    id: i32,
    parent: i32,
    list: i32,
    name: &'static str,
}

const UNITS: [UnitRow; 4] = [
    UnitRow {
        id: ROOT,
        parent: NONE,
        list: NONE,
        name: "Root",
    },
    UnitRow {
        id: 1,
        parent: ROOT,
        list: 1,
        name: "Strings",
    },
    UnitRow {
        id: 2,
        parent: ROOT,
        list: NONE,
        name: "Keys",
    },
    UnitRow {
        id: 3,
        parent: 1,
        list: NONE,
        name: "Soft",
    },
];

const PRESETS: [&str; 3] = ["Init", "Warm", "Bright"];
const KITS: [&str; 2] = ["Kit A", "Kit B"];

/// `IUnitInfo`.
pub(crate) mod unit_info {
    use super::*;

    pub(crate) fn unit_count(_: &Info) -> i32 {
        if fault(extra_fault::UNIT_COUNT_NEGATIVE) {
            -1
        } else if fault(extra_fault::UNIT_COUNT_ZERO) {
            0
        } else if fault(extra_fault::UNIT_COUNT_HUGE) {
            2_000_000
        } else {
            UNITS.len() as i32
        }
    }

    pub(crate) unsafe fn unit_info(_: &Info, index: i32, out: *mut UnitInfo) -> tresult {
        let Some(row) = usize::try_from(index).ok().and_then(|i| UNITS.get(i)) else {
            return kInvalidArgument;
        };
        if fault(extra_fault::UNIT_MIDDLE_FALSE) && index == 1 {
            return kResultFalse;
        }
        let (mut id, mut parent, mut list, mut title) =
            (row.id, row.parent, row.list, text(row.name));
        if index == 2 {
            if fault(extra_fault::UNIT_NEGATIVE_ID) {
                id = -5;
            }
            if fault(extra_fault::UNIT_PARENT_SELF) {
                parent = id;
            }
            if fault(extra_fault::UNIT_NO_NAME) {
                title.clear();
            }
            if fault(extra_fault::UNIT_PARENT_BELOW_MINUS_ONE) {
                parent = -7;
            }
            if fault(extra_fault::UNIT_LIST_BELOW_MINUS_ONE) {
                list = -7;
            }
            if fault(extra_fault::UNIT_NAME_SURROGATE) {
                title = vec![u16::from(b'K'), 0xD800];
            }
        }
        if index == 3 {
            if fault(extra_fault::UNIT_DUPLICATE_ID) {
                id = 2;
            }
            if fault(extra_fault::UNIT_ORPHAN_ROOT) {
                id = 5;
                parent = -1;
            }
        }
        let out = &mut *out;
        out.id = id;
        out.parentUnitId = parent;
        out.programListId = list;
        name(&mut out.name, &title);
        kResultOk
    }

    pub(crate) fn list_count(_: &Info) -> i32 {
        if fault(extra_fault::LIST_COUNT_NEGATIVE) {
            -1
        } else {
            2
        }
    }

    pub(crate) unsafe fn list_info(_: &Info, index: i32, out: *mut ProgramListInfo) -> tresult {
        let out = &mut *out;
        match index {
            0 => {
                out.id = 1;
                out.programCount = PRESETS.len() as i32;
                name(&mut out.name, &text("Presets"));
            }
            1 => {
                out.id = if fault(extra_fault::LIST_DUPLICATE_ID) {
                    1
                } else if fault(extra_fault::LIST_NEGATIVE_ID) {
                    -2
                } else {
                    2
                };
                out.programCount = if fault(extra_fault::LIST_PROGRAM_COUNT_NEGATIVE) {
                    -3
                } else {
                    KITS.len() as i32
                };
                let title = if fault(extra_fault::LIST_NO_NAME) {
                    ""
                } else {
                    "Drums"
                };
                name(&mut out.name, &text(title));
            }
            _ => return kInvalidArgument,
        }
        kResultOk
    }

    pub(crate) unsafe fn program_name(
        _: &Info,
        list: ProgramListID,
        index: i32,
        out: *mut String128,
    ) -> tresult {
        let Ok(i) = usize::try_from(index) else {
            return kInvalidArgument;
        };
        let title = match list {
            1 => {
                if fault(extra_fault::PROGRAM_MIDDLE_FALSE) && i == 1 {
                    return kResultFalse;
                }
                match PRESETS.get(i) {
                    Some(_) if i == 1 && fault(extra_fault::PROGRAM_NO_NAME) => Vec::new(),
                    Some(_) if i == 2 && fault(extra_fault::PROGRAM_NAME_SURROGATE) => {
                        vec![u16::from(b'B'), 0xD800]
                    }
                    Some(n) => text(n),
                    None => return kResultFalse,
                }
            }
            2 => match KITS.get(i) {
                Some(n) => text(n),
                None => return kResultFalse,
            },
            _ => return kResultFalse,
        };
        name(&mut *out, &title);
        kResultOk
    }

    pub(crate) unsafe fn program_info(
        _: &Info,
        list: ProgramListID,
        index: i32,
        attribute: FIDString,
        out: *mut String128,
    ) -> tresult {
        if attribute.is_null() {
            return kInvalidArgument;
        }
        let key = CStr::from_ptr(attribute).to_bytes();
        if list == 1 && index == 0 && key == b"MusicalInstrument" {
            name(&mut *out, &text("Piano"));
            return kResultOk;
        }
        kResultFalse
    }

    pub(crate) fn has_pitch_names(_: &Info, list: ProgramListID, index: i32) -> tresult {
        if list == 2 && index == 0 {
            kResultOk
        } else {
            kResultFalse
        }
    }

    pub(crate) unsafe fn pitch_name(
        _: &Info,
        list: ProgramListID,
        index: i32,
        pitch: i16,
        out: *mut String128,
    ) -> tresult {
        if list == 2 && index == 0 && pitch == 36 {
            name(&mut *out, &text("Kick"));
            return kResultOk;
        }
        kResultFalse
    }

    pub(crate) fn selected(_: &Info) -> UnitID {
        if fault(extra_fault::SELECTED_NEGATIVE) {
            -4
        } else {
            SELECTED.load(Ordering::SeqCst)
        }
    }

    pub(crate) fn select(info: &Info, unit: UnitID) -> tresult {
        call(info, extra_call::SELECT_UNIT, i64::from(unit), 0.0);
        if (0..=3).contains(&unit) {
            SELECTED.store(unit, Ordering::SeqCst);
            kResultOk
        } else {
            kResultFalse
        }
    }

    pub(crate) unsafe fn by_bus(
        _: &Info,
        media: i32,
        direction: i32,
        bus: i32,
        channel: i32,
        out: *mut UnitID,
    ) -> tresult {
        if media != 1 || direction != 0 || bus != 0 || !(0..16).contains(&channel) {
            return kResultFalse;
        }
        *out = if fault(extra_fault::BY_BUS_NEGATIVE) {
            -4
        } else if channel < 8 {
            1
        } else {
            2
        };
        kResultOk
    }

    pub(crate) unsafe fn set_program_data(
        info: &Info,
        list_or_unit: i32,
        index: i32,
        data: *mut IBStream,
    ) -> tresult {
        call(
            info,
            extra_call::SET_UNIT_PROGRAM_DATA,
            i64::from(list_or_unit),
            f64::from(index),
        );
        read_into_received(data);
        kResultOk
    }
}

/// Reads the stream to its end into [`received`].
pub(crate) unsafe fn read_into_received(s: *mut IBStream) {
    let mut bytes = Vec::new();
    if let Some(stream) = ComRef::from_raw(s) {
        let mut buf = [0u8; 1024];
        loop {
            let mut got = 0i32;
            let r = stream.read(buf.as_mut_ptr() as *mut c_void, buf.len() as i32, &mut got);
            if r != kResultOk || got <= 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..got as usize]);
        }
    }
    *RECEIVED.lock().unwrap_or_else(PoisonError::into_inner) = Some(bytes);
}

unsafe fn write_all(s: *mut IBStream, bytes: &[u8]) -> tresult {
    let Some(stream) = ComRef::from_raw(s) else {
        return kInvalidArgument;
    };
    let mut written = 0i32;
    stream.write(
        bytes.as_ptr() as *mut c_void,
        bytes.len() as i32,
        &mut written,
    );
    kResultOk
}

/// `IProgramListData` and `IUnitData`.
pub(crate) mod data {
    use super::*;

    pub(crate) fn program_supported(list: ProgramListID) -> tresult {
        if list == 1 { kResultOk } else { kResultFalse }
    }

    pub(crate) unsafe fn get_program(list: ProgramListID, index: i32, s: *mut IBStream) -> tresult {
        if list != 1 {
            return kResultFalse;
        }
        write_all(s, &[index as u8, 0xAB, 0xCD])
    }

    pub(crate) unsafe fn set_program(
        info: &Info,
        list: ProgramListID,
        index: i32,
        s: *mut IBStream,
    ) -> tresult {
        call(
            info,
            extra_call::SET_PROGRAM_DATA,
            i64::from(list),
            f64::from(index),
        );
        if list != 1 {
            return kResultFalse;
        }
        read_into_received(s);
        kResultOk
    }

    pub(crate) fn unit_supported(unit: UnitID) -> tresult {
        if unit == 1 { kResultOk } else { kResultFalse }
    }

    pub(crate) unsafe fn get_unit(unit: UnitID, s: *mut IBStream) -> tresult {
        if unit != 1 {
            return kResultFalse;
        }
        write_all(s, b"unit-1")
    }

    pub(crate) unsafe fn set_unit(info: &Info, unit: UnitID, s: *mut IBStream) -> tresult {
        call(info, extra_call::SET_UNIT_DATA, i64::from(unit), 0.0);
        if unit != 1 {
            return kResultFalse;
        }
        read_into_received(s);
        kResultOk
    }
}

/// The data of the note expressions, key switches and physical UI mapping: on
/// bus 0, channel 0, the expressions 0 "Volume" (default 0.5), 100001 "Bright" (bipolar, one shot,
/// absolute, unit 1, associated parameter 7) and 100002 "Toggle" (one step); the key switches "Staccato"
/// (note on, key 24), "Legato" (on the fly, keys 25 to 26, remapped to 100, unit 1) and "Mute" (key range,
/// keys 0 to 127); the physical UI mapping X to 100001, Y to nothing and pressure to 0. Other channels and
/// buses have none, and the mapping answers `kResultFalse` for them. `getNoteExpressionStringByValue` of
/// expression 0 writes the value in percent ("50%") and `getNoteExpressionValueByString` reads it back;
/// other expressions answer `kResultFalse`.
pub(crate) mod notes {
    use super::*;

    const INVALID: u32 = u32::MAX;

    pub(crate) fn expression_count(bus: i32, channel: i16) -> i32 {
        if fault(extra_fault::NE_COUNT_NEGATIVE) {
            -1
        } else if fault(extra_fault::NE_COUNT_ABOVE_CAP) {
            1_048_577
        } else if bus == 0 && channel == 0 {
            3
        } else {
            0
        }
    }

    pub(crate) unsafe fn expression_info(
        bus: i32,
        channel: i16,
        index: i32,
        out: *mut NoteExpressionTypeInfo,
    ) -> tresult {
        if bus != 0 || channel != 0 || !(0..3).contains(&index) {
            return kInvalidArgument;
        }
        if fault(extra_fault::NE_MIDDLE_FALSE) && index == 1 {
            return kResultFalse;
        }
        let out = &mut *out;
        out.valueDesc.minimum = 0.0;
        out.valueDesc.maximum = 1.0;
        out.valueDesc.defaultValue = 0.5;
        out.valueDesc.stepCount = 0;
        out.unitId = -1;
        out.flags = 0;
        out.associatedParameterId = 0;
        let mut title = text("Volume");
        match index {
            0 => {
                out.typeId = 0;
                if fault(extra_fault::NE_TITLE_SURROGATE) {
                    title = vec![u16::from(b'V'), 0xD800];
                }
                name(&mut out.shortTitle, &text("Vol"));
                name(&mut out.units, &text("%"));
            }
            1 => {
                title = text("Bright");
                out.typeId = if fault(extra_fault::NE_INVALID_ID) {
                    INVALID
                } else {
                    100_001
                };
                out.unitId = if fault(extra_fault::NE_UNIT_BELOW) {
                    -4
                } else {
                    1
                };
                out.flags = 1 | 2 | 4 | 8;
                out.associatedParameterId = if fault(extra_fault::NE_ASSOCIATED_ID_HIGH) {
                    0x8000_0001
                } else {
                    7
                };
                if fault(extra_fault::NE_VALUE_OUT_OF_RANGE) {
                    out.valueDesc.defaultValue = 1.5;
                }
                if fault(extra_fault::NE_STEP_NEGATIVE) {
                    out.valueDesc.stepCount = -2;
                }
                name(&mut out.shortTitle, &text("Br"));
                name(&mut out.units, &[]);
            }
            _ => {
                title = text("Toggle");
                out.typeId = if fault(extra_fault::NE_DUPLICATE_ID) {
                    0
                } else {
                    100_002
                };
                out.valueDesc.stepCount = 1;
                name(&mut out.shortTitle, &text("Tg"));
                name(&mut out.units, &[]);
            }
        }
        name(&mut out.title, &title);
        kResultOk
    }

    pub(crate) unsafe fn string_by_value(id: u32, value: f64, out: *mut String128) -> tresult {
        if id != 0 {
            return kResultFalse;
        }
        name(&mut *out, &text(&format!("{:.0}%", value * 100.0)));
        kResultOk
    }

    pub(crate) unsafe fn value_by_string(id: u32, string: *const TChar, out: *mut f64) -> tresult {
        if id != 0 {
            return kResultFalse;
        }
        let units = crate::text::read_z(string, 4096);
        let Ok(s) = String::from_utf16(&units) else {
            return kResultFalse;
        };
        let Some(number) = s
            .strip_suffix('%')
            .and_then(|n| n.trim().parse::<f64>().ok())
        else {
            return kResultFalse;
        };
        *out = if fault(extra_fault::NE_VALUE_BY_STRING_OUT_OF_RANGE) {
            2.5
        } else {
            number / 100.0
        };
        kResultOk
    }

    pub(crate) fn keyswitch_count(bus: i32, channel: i16) -> i32 {
        if fault(extra_fault::KS_COUNT_NEGATIVE) {
            -1
        } else if fault(extra_fault::KS_COUNT_ABOVE_CAP) {
            1_048_577
        } else if bus == 0 && channel == 0 {
            3
        } else {
            0
        }
    }

    pub(crate) unsafe fn keyswitch_info(
        bus: i32,
        channel: i16,
        index: i32,
        out: *mut KeyswitchInfo,
    ) -> tresult {
        if bus != 0 || channel != 0 || !(0..3).contains(&index) {
            return kInvalidArgument;
        }
        if fault(extra_fault::KS_MIDDLE_FALSE) && index == 1 {
            return kResultFalse;
        }
        let out = &mut *out;
        out.flags = 0;
        out.unitId = -1;
        out.keyRemapped = -1;
        match index {
            0 => {
                out.typeId = 0;
                out.keyswitchMin = 24;
                out.keyswitchMax = 24;
                name(&mut out.title, &text("Staccato"));
                name(&mut out.shortTitle, &text("Stac"));
            }
            1 => {
                out.typeId = if fault(extra_fault::KS_BAD_TYPE) {
                    9
                } else {
                    1
                };
                out.keyswitchMin = 25;
                out.keyswitchMax = if fault(extra_fault::KS_KEY_OUT_OF_RANGE) {
                    200
                } else {
                    26
                };
                out.keyRemapped = if fault(extra_fault::KS_REMAP_BELOW) {
                    -5
                } else {
                    100
                };
                out.unitId = 1;
                name(&mut out.title, &text("Legato"));
                name(&mut out.shortTitle, &text("Leg"));
            }
            _ => {
                out.typeId = 3;
                out.keyswitchMin = 0;
                out.keyswitchMax = 127;
                name(&mut out.title, &text("Mute"));
                name(&mut out.shortTitle, &text("Mu"));
            }
        }
        kResultOk
    }

    pub(crate) unsafe fn physical_ui(
        bus: i32,
        channel: i16,
        list: *mut PhysicalUIMapList,
    ) -> tresult {
        if bus != 0 || channel != 0 {
            return kResultFalse;
        }
        if fault(extra_fault::PHYSICAL_REFUSES) {
            return kInternalError;
        }
        let list = &*list;
        for i in 0..list.count as usize {
            let entry = &mut *list.map.add(i);
            entry.noteExpressionTypeID = match entry.physicalUITypeID {
                0 => 100_001,
                2 => 0,
                _ => INVALID,
            };
        }
        kResultOk
    }
}

/// `IMidiMapping`, `IMidiMapping2`, `IMidiLearn` and `IMidiLearn2`.
///
/// `IMidiMapping` on the bus 0 (any channel 0 to 15): controller 1 is parameter 7, 128 (channel pressure) is
/// 9, 129 (pitch bend) is 11 and 127 is 13; any other answers `kResultFalse`. `IMidiMapping2` for the input
/// direction: two MIDI 2.0 assignments, parameter 7 on bus 0, channel 0, registered bank 1 index 2, and
/// parameter 9 on bus 0, channel 15, assignable bank 3 index 4; and two MIDI 1.0 assignments, parameter 7 on
/// bus 0, channel 0, controller 1 and parameter 11 on bus 0, channel 1, controller 129; none for the output.
/// Every learn call is recorded and answers `kResultOk`.
pub(crate) mod midi {
    use super::*;

    pub(crate) unsafe fn assignment(bus: i32, channel: i16, ctrl: i16, id: *mut u32) -> tresult {
        if bus != 0 || !(0..16).contains(&channel) {
            return kResultFalse;
        }
        *id = match ctrl {
            1 if fault(extra_fault::MAPPING_ID_HIGH) => 0x8000_0001,
            1 => 7,
            128 => 9,
            129 => 11,
            127 => 13,
            _ => return kResultFalse,
        };
        kResultOk
    }

    fn input(direction: u32) -> bool {
        direction == 0
    }

    pub(crate) fn num2(direction: u32) -> u32 {
        if fault(extra_fault::M2_COUNT_HUGE) {
            2_000_000
        } else if input(direction) {
            2
        } else {
            0
        }
    }

    pub(crate) fn num1(direction: u32) -> u32 {
        if input(direction) { 2 } else { 0 }
    }

    fn controller2(bank: u8, registered: bool, index: u8, reserved: bool) -> Midi2Controller {
        let mut c = Midi2Controller { __bits0: [0; 2] };
        c.set_bank(bank);
        c.set_registered(u8::from(registered));
        c.set_index(index);
        c.set_reserved(u8::from(reserved));
        c
    }

    pub(crate) unsafe fn fill2(
        direction: u32,
        list: *const Midi2ControllerParamIDAssignmentList,
    ) -> tresult {
        if fault(extra_fault::M_FILL_FALSE) {
            return kResultFalse;
        }
        let list = &*list;
        if !input(direction) {
            return kResultOk;
        }
        for i in 0..(list.count as usize).min(2) {
            let e = &mut *list.map.add(i);
            *e = if i == 0 {
                Midi2ControllerParamIDAssignment {
                    pId: 7,
                    busIndex: 0,
                    channel: 0,
                    controller: controller2(1, true, 2, false),
                }
            } else {
                Midi2ControllerParamIDAssignment {
                    pId: if fault(extra_fault::M2_PARAM_HIGH) {
                        0x8000_0001
                    } else {
                        9
                    },
                    busIndex: 0,
                    channel: if fault(extra_fault::M2_CHANNEL_HIGH) {
                        16
                    } else {
                        15
                    },
                    controller: controller2(3, false, 4, fault(extra_fault::M2_RESERVED_BIT)),
                }
            };
        }
        kResultOk
    }

    pub(crate) unsafe fn fill1(
        direction: u32,
        list: *const Midi1ControllerParamIDAssignmentList,
    ) -> tresult {
        if fault(extra_fault::M_FILL_FALSE) {
            return kResultFalse;
        }
        let list = &*list;
        if !input(direction) {
            return kResultOk;
        }
        for i in 0..(list.count as usize).min(2) {
            let e = &mut *list.map.add(i);
            *e = if i == 0 {
                Midi1ControllerParamIDAssignment {
                    pId: 7,
                    busIndex: 0,
                    channel: 0,
                    controller: 1,
                }
            } else {
                Midi1ControllerParamIDAssignment {
                    pId: 11,
                    busIndex: if fault(extra_fault::M1_BUS_NEGATIVE) {
                        -1
                    } else {
                        0
                    },
                    channel: 1,
                    controller: if fault(extra_fault::M1_CONTROLLER_NEGATIVE) {
                        -3
                    } else if fault(extra_fault::M1_CONTROLLER_OUT) {
                        130
                    } else {
                        129
                    },
                }
            };
        }
        kResultOk
    }

    fn learn_answer() -> tresult {
        if fault(extra_fault::LEARN_REFUSES) {
            kInternalError
        } else if fault(extra_fault::LEARN_FALSE) {
            kResultFalse
        } else {
            kResultOk
        }
    }

    pub(crate) fn learn1(info: &Info, bus: i32, channel: i16, ctrl: i16) -> tresult {
        let packed = (i64::from(bus) << 24) | (i64::from(channel) << 16) | i64::from(ctrl);
        call(info, extra_call::LEARN1, packed, 0.0);
        learn_answer()
    }

    pub(crate) fn learn2_midi1(info: &Info, bus: i32, channel: u8, ctrl: i16) -> tresult {
        let packed = (i64::from(bus) << 24) | (i64::from(channel) << 16) | i64::from(ctrl);
        call(info, extra_call::LEARN2_MIDI1, packed, 0.0);
        learn_answer()
    }

    pub(crate) fn learn2_midi2(info: &Info, bus: i32, channel: u8, c: Midi2Controller) -> tresult {
        let packed = (i64::from(bus) << 24) | (i64::from(channel) << 16);
        let value =
            (u32::from(c.bank()) << 9) | (u32::from(c.registered()) << 8) | u32::from(c.index());
        call(info, extra_call::LEARN2_MIDI2, packed, f64::from(value));
        learn_answer()
    }
}

/// What the plugin writes for the remote "Generic 8 Cells", as the SDK's `XmlRepresentationHelper` writes it.
pub const GENERIC_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE vstXML PUBLIC "-//Steinberg//DTD VST Remote 1.1//EN" "http://dtd.steinberg.net/VST-Remote-1.1.dtd">
<vstXML version="1.0">
<plugin classID="5455545449565433544553544741494E" name="Gain" vendor="Tutti"/>
	<representation name="Generic 8 Cells" vendor="" version="">
<page name="Main Page">
<cell>
<layer type="knob" parameterID="1"/>
</cell>
<cell/>
</page>
	</representation>
</vstXML>
"#;

/// `IInfoListener`, `IXmlRepresentationController`, `IAutomationState`, `IPrefetchableSupport`,
/// `IParameterFunctionName` and `IRemapParamID`.
///
/// `getXmlRepresentationStream` writes [`GENERIC_XML`] for the remote "Generic 8 Cells" and `<vstXML/>` for another, and answers `kResultFalse` for the vendor "Nobody".
/// `getPrefetchableSupport` answers 1. `getParameterIDFromFunctionName` answers parameter 9 for
/// "Comp:GainReduction" in unit 0 and 17 for "DryWetMix" in unit 1, `kResultOk` with `kNoParamId` for
/// "Randomize", and `kResultFalse` for any other. `getCompatibleParamID` answers parameter 7 for the old id 3
/// of the class "Tutti Test Gain" and `kResultFalse` for any other.
pub(crate) mod context {
    use super::*;
    use crate::com::Held;
    use crate::record::push_text;
    use tutti_vst3_sys::ComPtr;

    static KEPT: Mutex<Option<Held<IAttributeList>>> = Mutex::new(None);

    const INTS: [&CStr; 8] = [
        c"channel uid length",
        c"channel runtime id",
        c"channel name length",
        c"channel color",
        c"channel index",
        c"channel index namespace order",
        c"channel index namespace length",
        c"channel plugin location",
    ];
    const TEXTS: [&CStr; 3] = [c"channel uid", c"channel name", c"channel index namespace"];

    pub(crate) unsafe fn set(info: &Info, list: *mut IAttributeList) -> tresult {
        call(
            info,
            extra_call::CHANNEL_CONTEXT,
            i64::from(!list.is_null()),
            0.0,
        );
        let Some(list_ref) = ComRef::from_raw(list) else {
            return kInvalidArgument;
        };
        for (i, key) in INTS.iter().enumerate() {
            let mut value = 0i64;
            if list_ref.getInt(key.as_ptr(), &mut value) == kResultOk {
                call(info, extra_call::CHANNEL_INT, i as i64, value as f64);
            }
        }
        for (i, key) in TEXTS.iter().enumerate() {
            let mut buf = [0u16; 128];
            if list_ref.getString(key.as_ptr(), buf.as_mut_ptr(), 256) == kResultOk {
                call(info, extra_call::CHANNEL_TEXT, i as i64, 0.0);
                push_text(info.id, &crate::text::read_z(buf.as_ptr(), 128));
            }
        }
        let mut data: *const c_void = std::ptr::null();
        let mut len = 0u32;
        if list_ref.getBinary(c"channel image".as_ptr(), &mut data, &mut len) == kResultOk
            && !data.is_null()
        {
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), len as usize);
            call(
                info,
                extra_call::CHANNEL_BINARY,
                i64::from(len),
                f64::from(bytes.first().copied().unwrap_or(0)),
            );
            *RECEIVED.lock().unwrap_or_else(PoisonError::into_inner) = Some(bytes.to_vec());
        }
        if fault(extra_fault::CHANNEL_KEEP) {
            *KEPT.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Held(list_ref.to_com_ptr()));
        }
        if fault(extra_fault::CHANNEL_REFUSES) {
            kResultFalse
        } else {
            kResultOk
        }
    }

    /// `op` 0 reads "channel index" from the kept list and answers the `tresult`; 1 lets the list go.
    pub(crate) unsafe fn kept(op: u32) -> i32 {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        match (op, kept.as_ref()) {
            (0, Some(list)) => {
                let mut value = 0i64;
                list.0.getInt(c"channel index".as_ptr(), &mut value)
            }
            (1, Some(_)) => {
                *kept = None;
                0
            }
            (2, Some(list)) => {
                let mut value = 0i64;
                if list.0.getInt(c"channel index".as_ptr(), &mut value) == kResultOk {
                    i32::try_from(value).unwrap_or(i32::MIN)
                } else {
                    i32::MIN
                }
            }
            _ => -1000,
        }
    }

    pub(crate) unsafe fn xml(
        info: &Info,
        rep: *mut RepresentationInfo,
        stream: *mut IBStream,
    ) -> tresult {
        let rep = &*rep;
        let field = |f: &[std::ffi::c_char; 64]| {
            let bytes: Vec<u8> = f.iter().map(|&b| b as u8).take_while(|&b| b != 0).collect();
            utf16(&String::from_utf8_lossy(&bytes))
        };
        let vendor = field(&rep.vendor);
        let nobody = vendor == utf16("Nobody");
        let r = if fault(extra_fault::XML_INVALID) {
            kInvalidArgument
        } else if fault(extra_fault::XML_FALSE) || nobody {
            kResultFalse
        } else {
            let generic = field(&rep.name) == utf16("Generic 8 Cells");
            let xml = if generic {
                super::GENERIC_XML
            } else {
                "<vstXML/>"
            };
            let _ = write_all(stream, xml.as_bytes());
            kResultOk
        };
        call(info, extra_call::XML, i64::from(r == kResultOk), 0.0);
        for units in [
            vendor,
            field(&rep.name),
            field(&rep.version),
            field(&rep.host),
        ] {
            push_text(info.id, &units);
        }
        r
    }

    pub(crate) fn automation(info: &Info, state: i32) -> tresult {
        call(info, extra_call::AUTOMATION_STATE, i64::from(state), 0.0);
        if fault(extra_fault::AUTOMATION_REFUSES) {
            kResultFalse
        } else {
            kResultOk
        }
    }

    pub(crate) unsafe fn prefetch(out: *mut u32) -> tresult {
        if fault(extra_fault::PREFETCH_REFUSES) {
            return kResultFalse;
        }
        *out = if fault(extra_fault::PREFETCH_BAD) {
            7
        } else if fault(extra_fault::PREFETCH_NOT_YET) {
            2
        } else {
            1
        };
        kResultOk
    }

    pub(crate) unsafe fn function(
        info: &Info,
        unit: UnitID,
        name: FIDString,
        out: *mut u32,
    ) -> tresult {
        let key = if name.is_null() {
            &[][..]
        } else {
            CStr::from_ptr(name).to_bytes()
        };
        call(info, extra_call::FUNCTION_NAME, i64::from(unit), 0.0);
        push_text(info.id, &utf16(&String::from_utf8_lossy(key)));
        match (unit, key) {
            (0, b"Comp:GainReduction") => *out = 9,
            (1, b"DryWetMix") => {
                *out = if fault(extra_fault::FUNCTION_ID_HIGH) {
                    0x8000_0001
                } else {
                    17
                };
            }
            (_, b"Randomize") => *out = u32::MAX,
            _ => return kResultFalse,
        }
        kResultOk
    }

    pub(crate) unsafe fn remap(
        info: &Info,
        class: *const TUID,
        old: u32,
        out: *mut u32,
    ) -> tresult {
        let bytes = crate::com::tuid_bytes(&*class);
        call(
            info,
            extra_call::REMAP,
            i64::from(old),
            f64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        );
        if bytes == crate::ids::GAIN_CLASS && old == 3 {
            *out = if fault(extra_fault::REMAP_ID_HIGH) {
                0x8000_0001
            } else {
                7
            };
            kResultOk
        } else {
            kResultFalse
        }
    }

    #[allow(dead_code, reason = "names the pointer type the kept list holds")]
    type KeptList = ComPtr<IAttributeList>;
}

/// Implements the interfaces of this module that sit on a controller, for a type with an `info: Info` field.
macro_rules! extras_controller {
    ($t:ty) => {
        const _: () = {
            use tutti_vst3_sys::Steinberg::Vst::*;
            use tutti_vst3_sys::Steinberg::{FIDString, IBStream, TUID, tresult};
            use $crate::extras::unit_info as u;
            impl IUnitInfoTrait for $t {
                unsafe fn getUnitCount(&self) -> i32 {
                    u::unit_count(&self.info)
                }
                unsafe fn getUnitInfo(&self, unitIndex: i32, info: *mut UnitInfo) -> tresult {
                    u::unit_info(&self.info, unitIndex, info)
                }
                unsafe fn getProgramListCount(&self) -> i32 {
                    u::list_count(&self.info)
                }
                unsafe fn getProgramListInfo(
                    &self,
                    listIndex: i32,
                    info: *mut ProgramListInfo,
                ) -> tresult {
                    u::list_info(&self.info, listIndex, info)
                }
                unsafe fn getProgramName(
                    &self,
                    listId: ProgramListID,
                    programIndex: i32,
                    name: *mut String128,
                ) -> tresult {
                    u::program_name(&self.info, listId, programIndex, name)
                }
                unsafe fn getProgramInfo(
                    &self,
                    listId: ProgramListID,
                    programIndex: i32,
                    attributeId: FIDString,
                    attributeValue: *mut String128,
                ) -> tresult {
                    u::program_info(
                        &self.info,
                        listId,
                        programIndex,
                        attributeId,
                        attributeValue,
                    )
                }
                unsafe fn hasProgramPitchNames(
                    &self,
                    listId: ProgramListID,
                    programIndex: i32,
                ) -> tresult {
                    u::has_pitch_names(&self.info, listId, programIndex)
                }
                unsafe fn getProgramPitchName(
                    &self,
                    listId: ProgramListID,
                    programIndex: i32,
                    midiPitch: i16,
                    name: *mut String128,
                ) -> tresult {
                    u::pitch_name(&self.info, listId, programIndex, midiPitch, name)
                }
                unsafe fn getSelectedUnit(&self) -> UnitID {
                    u::selected(&self.info)
                }
                unsafe fn selectUnit(&self, unitId: UnitID) -> tresult {
                    u::select(&self.info, unitId)
                }
                unsafe fn getUnitByBus(
                    &self,
                    r#type: MediaType,
                    dir: BusDirection,
                    busIndex: i32,
                    channel: i32,
                    unitId: *mut UnitID,
                ) -> tresult {
                    u::by_bus(
                        &self.info,
                        r#type as i32,
                        dir as i32,
                        busIndex,
                        channel,
                        unitId,
                    )
                }
                unsafe fn setUnitProgramData(
                    &self,
                    listOrUnitId: i32,
                    programIndex: i32,
                    data: *mut IBStream,
                ) -> tresult {
                    u::set_program_data(&self.info, listOrUnitId, programIndex, data)
                }
            }
            impl INoteExpressionControllerTrait for $t {
                unsafe fn getNoteExpressionCount(&self, busIndex: i32, channel: i16) -> i32 {
                    $crate::extras::notes::expression_count(busIndex, channel)
                }
                unsafe fn getNoteExpressionInfo(
                    &self,
                    busIndex: i32,
                    channel: i16,
                    noteExpressionIndex: i32,
                    info: *mut NoteExpressionTypeInfo,
                ) -> tresult {
                    $crate::extras::notes::expression_info(
                        busIndex,
                        channel,
                        noteExpressionIndex,
                        info,
                    )
                }
                unsafe fn getNoteExpressionStringByValue(
                    &self,
                    _busIndex: i32,
                    _channel: i16,
                    id: NoteExpressionTypeID,
                    valueNormalized: NoteExpressionValue,
                    string: *mut String128,
                ) -> tresult {
                    $crate::extras::notes::string_by_value(id, valueNormalized, string)
                }
                unsafe fn getNoteExpressionValueByString(
                    &self,
                    _busIndex: i32,
                    _channel: i16,
                    id: NoteExpressionTypeID,
                    string: *const TChar,
                    valueNormalized: *mut NoteExpressionValue,
                ) -> tresult {
                    $crate::extras::notes::value_by_string(id, string, valueNormalized)
                }
            }
            impl IKeyswitchControllerTrait for $t {
                unsafe fn getKeyswitchCount(&self, busIndex: i32, channel: i16) -> i32 {
                    $crate::extras::notes::keyswitch_count(busIndex, channel)
                }
                unsafe fn getKeyswitchInfo(
                    &self,
                    busIndex: i32,
                    channel: i16,
                    keySwitchIndex: i32,
                    info: *mut KeyswitchInfo,
                ) -> tresult {
                    $crate::extras::notes::keyswitch_info(busIndex, channel, keySwitchIndex, info)
                }
            }
            impl INoteExpressionPhysicalUIMappingTrait for $t {
                unsafe fn getPhysicalUIMapping(
                    &self,
                    busIndex: i32,
                    channel: i16,
                    list: *mut PhysicalUIMapList,
                ) -> tresult {
                    $crate::extras::notes::physical_ui(busIndex, channel, list)
                }
            }
            impl IMidiMappingTrait for $t {
                unsafe fn getMidiControllerAssignment(
                    &self,
                    busIndex: i32,
                    channel: i16,
                    midiControllerNumber: CtrlNumber,
                    id: *mut ParamID,
                ) -> tresult {
                    $crate::extras::midi::assignment(busIndex, channel, midiControllerNumber, id)
                }
            }
            impl IMidiLearnTrait for $t {
                unsafe fn onLiveMIDIControllerInput(
                    &self,
                    busIndex: i32,
                    channel: i16,
                    midiCC: CtrlNumber,
                ) -> tresult {
                    $crate::extras::midi::learn1(&self.info, busIndex, channel, midiCC)
                }
            }
            impl ChannelContext::IInfoListenerTrait for $t {
                unsafe fn setChannelContextInfos(&self, list: *mut IAttributeList) -> tresult {
                    $crate::extras::context::set(&self.info, list)
                }
            }
            impl IXmlRepresentationControllerTrait for $t {
                unsafe fn getXmlRepresentationStream(
                    &self,
                    info: *mut RepresentationInfo,
                    stream: *mut IBStream,
                ) -> tresult {
                    $crate::extras::context::xml(&self.info, info, stream)
                }
            }
            impl IAutomationStateTrait for $t {
                unsafe fn setAutomationState(&self, state: i32) -> tresult {
                    $crate::extras::context::automation(&self.info, state)
                }
            }
            impl IParameterFunctionNameTrait for $t {
                unsafe fn getParameterIDFromFunctionName(
                    &self,
                    unitID: UnitID,
                    functionName: FIDString,
                    paramID: *mut ParamID,
                ) -> tresult {
                    $crate::extras::context::function(&self.info, unitID, functionName, paramID)
                }
            }
            impl IRemapParamIDTrait for $t {
                unsafe fn getCompatibleParamID(
                    &self,
                    pluginToReplaceUID: *const TUID,
                    oldParamID: ParamID,
                    newParamID: *mut ParamID,
                ) -> tresult {
                    $crate::extras::context::remap(
                        &self.info,
                        pluginToReplaceUID,
                        oldParamID,
                        newParamID,
                    )
                }
            }
        };
    };
}
pub(crate) use extras_controller;

/// Implements the interfaces of this module that sit on a component, for a type with an `info: Info` field.
macro_rules! extras_component {
    ($t:ty) => {
        const _: () = {
            use tutti_vst3_sys::Steinberg::Vst::*;
            use tutti_vst3_sys::Steinberg::{IBStream, tresult};
            use $crate::extras::data as d;
            impl IProgramListDataTrait for $t {
                unsafe fn programDataSupported(&self, listId: ProgramListID) -> tresult {
                    d::program_supported(listId)
                }
                unsafe fn getProgramData(
                    &self,
                    listId: ProgramListID,
                    programIndex: i32,
                    data: *mut IBStream,
                ) -> tresult {
                    d::get_program(listId, programIndex, data)
                }
                unsafe fn setProgramData(
                    &self,
                    listId: ProgramListID,
                    programIndex: i32,
                    data: *mut IBStream,
                ) -> tresult {
                    d::set_program(&self.info, listId, programIndex, data)
                }
            }
            impl IUnitDataTrait for $t {
                unsafe fn unitDataSupported(&self, unitID: UnitID) -> tresult {
                    d::unit_supported(unitID)
                }
                unsafe fn getUnitData(&self, unitId: UnitID, data: *mut IBStream) -> tresult {
                    d::get_unit(unitId, data)
                }
                unsafe fn setUnitData(&self, unitId: UnitID, data: *mut IBStream) -> tresult {
                    d::set_unit(&self.info, unitId, data)
                }
            }
            impl IMidiMappingTrait for $t {
                unsafe fn getMidiControllerAssignment(
                    &self,
                    busIndex: i32,
                    channel: i16,
                    midiControllerNumber: CtrlNumber,
                    id: *mut ParamID,
                ) -> tresult {
                    $crate::extras::midi::assignment(busIndex, channel, midiControllerNumber, id)
                }
            }
            impl IMidiMapping2Trait for $t {
                unsafe fn getNumMidi2ControllerAssignments(&self, direction: BusDirections) -> u32 {
                    $crate::extras::midi::num2(direction as u32)
                }
                unsafe fn getMidi2ControllerAssignments(
                    &self,
                    direction: BusDirections,
                    list: *const Midi2ControllerParamIDAssignmentList,
                ) -> tresult {
                    $crate::extras::midi::fill2(direction as u32, list)
                }
                unsafe fn getNumMidi1ControllerAssignments(&self, direction: BusDirections) -> u32 {
                    $crate::extras::midi::num1(direction as u32)
                }
                unsafe fn getMidi1ControllerAssignments(
                    &self,
                    direction: BusDirections,
                    list: *const Midi1ControllerParamIDAssignmentList,
                ) -> tresult {
                    $crate::extras::midi::fill1(direction as u32, list)
                }
            }
            impl IMidiLearn2Trait for $t {
                unsafe fn onLiveMidi2ControllerInput(
                    &self,
                    index: BusIndex,
                    channel: MidiChannel,
                    midiCC: Midi2Controller,
                ) -> tresult {
                    $crate::extras::midi::learn2_midi2(&self.info, index, channel, midiCC)
                }
                unsafe fn onLiveMidi1ControllerInput(
                    &self,
                    index: BusIndex,
                    channel: MidiChannel,
                    midiCC: CtrlNumber,
                ) -> tresult {
                    $crate::extras::midi::learn2_midi1(&self.info, index, channel, midiCC)
                }
            }
            impl IPrefetchableSupportTrait for $t {
                unsafe fn getPrefetchableSupport(
                    &self,
                    prefetchable: *mut PrefetchableSupport,
                ) -> tresult {
                    $crate::extras::context::prefetch(prefetchable)
                }
            }
        };
    };
}
pub(crate) use extras_component;

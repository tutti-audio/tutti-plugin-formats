//! The plugin's global script: which interfaces answer, which answers are faulty, which results are
//! overridden, and the counts the test reads.

use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};

/// Bits of `tutti_test_set_exts`: the optional interfaces and modes. Read when `queryInterface` is asked (an
/// interface whose bit is clear answers `kNoInterface`), except `QUIET` and `RETAIN`, which `process` reads.
///
/// The default is [`ext::CONNECTION_POINT`] only.
pub mod ext {
    /// The components and the controller answer `IProcessContextRequirements` (components only); its
    /// requirements are `kNeedSystemTime | kNeedTempo | kNeedTransportState`.
    pub const PROCESS_CONTEXT_REQUIREMENTS: u32 = 1;
    /// The components answer `IAudioPresentationLatency`.
    pub const PRESENTATION_LATENCY: u32 = 2;
    /// The components and the controller answer `IConnectionPoint`.
    pub const CONNECTION_POINT: u32 = 4;
    /// The controllers (the gain controller and the instrument's controller face) answer
    /// `IEditController2`.
    pub const EDIT_CONTROLLER2: u32 = 8;
    /// `process` keeps (`addRef`s) the four process-time objects and the first input queue (see
    /// `tutti_test_retained_call`).
    pub const RETAIN: u32 = 16;
    /// `process` takes no lock that can wait and allocates nothing: its records go to a fixed ring (dropped
    /// when the ring's lock is contended or it is full, counted in `Counts::ring_dropped`), and it records no
    /// text.
    pub const QUIET: u32 = 32;
    /// The controllers (the gain controller and the instrument's controller face) answer
    /// `IEditControllerHostEditing`.
    pub const HOST_EDITING: u32 = 64;
    /// `process` calls the host's `requestOpenEditor` (`IComponentHandler2`), a `[UI-thread]` call. Not in `ALL`.
    pub const PROCESS_HOST_CALL: u32 = 128;
    /// Every bit but the ones that change what a call does.
    pub const ALL: u32 = 127;
    /// `setBusArrangements` also accepts `kEmpty`, so a bus can be given no channels. Not in `ALL`.
    pub const EMPTY_ARRANGEMENTS: u32 = 256;
    /// `getBusInfo` of an event bus writes 65536 channels. Not in `ALL`.
    pub const HUGE_EVENT_CHANNELS: u32 = 512;
    /// `getBusArrangement` answers `kResultFalse`. Not in `ALL`.
    pub const REFUSE_ARRANGEMENTS: u32 = 1024;
    /// The process context requirements leave out `kNeedSystemTime`. Not in `ALL`.
    pub const NO_SYSTEM_TIME: u32 = 2048;
}

/// Bits of `tutti_test_set_fault`: answers that break a rule. All are off by default.
pub mod fault {
    /// `countClasses` answers -1.
    pub const NEGATIVE_COUNT: u64 = 1;
    /// `getClassInfo`, `getClassInfo2` and `getClassInfoUnicode` of the last counted index (3) answer
    /// `kResultFalse`.
    pub const LAST_CLASS_FALSE: u64 = 1 << 1;
    /// `getClassInfoUnicode` of class 0 writes a name with an unpaired surrogate (0xD800) after "Tutti".
    pub const CLASS_NAME_SURROGATE: u64 = 1 << 2;
    /// `GetPluginFactory` returns null.
    pub const FACTORY_NULL: u64 = 1 << 3;
    /// `getBusCount` answers -1 for the audio and event buses of every direction.
    pub const BUS_COUNT_NEGATIVE: u64 = 1 << 4;
    /// Audio output bus 0's name has an unpaired surrogate (0xD800) after "Main".
    pub const BUS_NAME_SURROGATE: u64 = 1 << 5;
    /// `getBusInfo` of audio output bus 0 writes a channel count one above what `getBusArrangement` reports.
    pub const BUS_CHANNEL_DISAGREES: u64 = 1 << 6;
    /// `setupProcessing` answers `super::BAD_TRESULT`, a value that is no result code of any OS.
    pub const BAD_SETUP_RESULT: u64 = 1 << 7;
    /// The instrument answers `queryInterface(IEditController)` with `kResultOk` and a null pointer.
    pub const QUERY_NULL_OK: u64 = 1 << 8;
    /// `getParameterCount` answers -3.
    pub const PARAM_COUNT_NEGATIVE: u64 = 1 << 9;
    /// The last parameter (index 2) has the id 0x8000000B (above `0x7FFFFFFF`) in `getParameterInfo`.
    pub const PARAM_ID_HIGH: u64 = 1 << 10;
    /// `getParamNormalized` answers 1.5 for every id.
    pub const PARAM_NORMALIZED_OUT_OF_RANGE: u64 = 1 << 11;
    /// `getParamNormalized` answers NaN for every id.
    pub const PARAM_NORMALIZED_NAN: u64 = 1 << 12;
    /// `process` adds an output event with busIndex 7.
    pub const OUT_EVENT_BAD_BUS: u64 = 1 << 13;
    /// `process` adds an output note on at sampleOffset `numSamples + 5`.
    pub const OUT_EVENT_BAD_OFFSET: u64 = 1 << 14;
    /// `process` adds an output note on with channel 99.
    pub const OUT_EVENT_BAD_CHANNEL: u64 = 1 << 15;
    /// `process` adds an output sysex (data event) with null bytes and size 4.
    pub const OUT_EVENT_SYSEX_NULL: u64 = 1 << 16;
    /// `process` adds an output chord event and a note expression text event whose text is null and
    /// textLen 3.
    pub const OUT_EVENT_TEXT_NULL: u64 = 1 << 17;
    /// `process` adds a point of value 1.5 to the queue of the meter (id 9).
    pub const OUT_PARAM_TOO_BIG: u64 = 1 << 18;
    /// `process` adds a point of value NaN to the queue of the meter.
    pub const OUT_PARAM_NAN: u64 = 1 << 19;
    /// `process` adds a point at offset `numSamples + 5` to the queue of the meter.
    pub const OUT_PARAM_BAD_OFFSET: u64 = 1 << 20;
    /// Each `process` releases the four process-time objects once more than it holds.
    pub const OVER_RELEASE_IN_PROCESS: u64 = 1 << 21;
    /// The module entry returns false.
    pub const ENTRY_FAILS: u64 = 1 << 22;
    /// The module exit returns false.
    pub const EXIT_FAILS: u64 = 1 << 23;
    /// `canProcessSampleSize` answers `kResultFalse` for 64-bit samples.
    pub const NO_64_BIT: u64 = 1 << 24;
    /// `canProcessSampleSize` answers `kResultFalse` for 32-bit samples.
    pub const NO_32_BIT: u64 = 1 << 25;
    /// Each `process` asks the input event list for `IEventList` with `queryInterface` and releases the answer:
    /// the count moves and comes back.
    pub const QUERY_IN_PROCESS: u64 = 1 << 26;
    /// Each `process` writes, after the input events, a chord with a root of 200, a note-expression value with
    /// the invalid type id, a note-on with a NaN tuning, and then one good note-on (pitch 60, bus 0).
    pub const OUT_EVENT_BAD_FIELDS: u64 = 1 << 27;
    /// Each `process` writes two good note-ons whose `ppqPosition` goes backwards (10.0, then 1.0) at the same
    /// sample offset.
    pub const OUT_EVENT_PPQ_BACKWARDS: u64 = 1 << 28;
    /// `getControllerClassId` answers `kNotImplemented` before `initialize` and `kResultOk` with the class after.
    pub const CONTROLLER_CLASS_AFTER_INIT: u64 = 1 << 29;
    /// `getClassInfoUnicode` answers `kNotImplemented` for class 1 (the SDK then asks `getClassInfo2`).
    pub const INFO3_FAILS_AT_1: u64 = 1 << 30;
    /// `getClassInfo2` answers `kNotImplemented` for class 1 (the SDK then asks `getClassInfo`).
    pub const INFO2_FAILS_AT_1: u64 = 1 << 31;
    /// `getCompatibilityJSON` writes the JSON from a thread of its own and waits for it.
    pub const COMPAT_FROM_THREAD: u64 = 1 << 32;
    /// Inside `connect`, the object sends a message through the peer it was just given.
    pub const MESSAGE_IN_CONNECT: u64 = 1 << 33;
    /// Inside `setActive(true)`, the component calls the handler's `restartComponent(kLatencyChanged)`.
    pub const RESTART_IN_SET_ACTIVE: u64 = 1 << 34;
    /// `getParameterInfo` of the last index (6) answers `kResultFalse`: the count is more than the plugin
    /// describes.
    pub const PARAM_INFO_FAILS_AT_LAST: u64 = 1 << 35;
    /// The title of the parameter at index 1 has an unpaired surrogate (0xD800) after "Me".
    pub const PARAM_TITLE_SURROGATE: u64 = 1 << 36;
    /// The step count of the parameter at index 3 ("Mode") is -1.
    pub const PARAM_STEP_NEGATIVE: u64 = 1 << 37;
    /// The default of the parameter at index 4 ("Program") is 1.5.
    pub const PARAM_DEFAULT_OUT_OF_RANGE: u64 = 1 << 38;
    /// `getParamStringByValue` writes text with an unpaired surrogate (0xD800) after "x".
    pub const PARAM_TEXT_SURROGATE: u64 = 1 << 39;
    /// `normalizedParamToPlain` answers NaN.
    pub const PLAIN_NOT_FINITE: u64 = 1 << 40;
    /// `plainParamToNormalized` answers 2.0.
    pub const NORMALIZED_OUT_OF_RANGE: u64 = 1 << 41;
    /// `getParamValueByString` answers `kResultOk` with the value 1.5.
    pub const VALUE_BY_STRING_OUT_OF_RANGE: u64 = 1 << 42;
    /// The separate controller's `initialize` answers `kResultFalse` (the component's is the script's
    /// [`call::INITIALIZE`](super::call::INITIALIZE)).
    pub const CONTROLLER_INITIALIZE_FAILS: u64 = 1 << 43;
    /// `setParamNormalized` calls the handler's `performEdit(id, value)`, as a controller that echoes the
    /// host's change.
    pub const ECHO_EDIT_IN_SET: u64 = 1 << 44;
    /// A state read (`setState`, `setComponentState`) first reads with a negative byte count.
    pub const STATE_READ_NEGATIVE: u64 = 1 << 45;
    /// A state read first reads into a null buffer.
    pub const STATE_READ_NULL: u64 = 1 << 46;
    /// A state read or write is made from a thread of the plugin's own, which the call waits for.
    pub const STATE_FROM_THREAD: u64 = 1 << 47;
    /// A state write (`getState`) keeps the stream (`addRef`); `tutti_test_state_late_write` writes to it after
    /// the call and `tutti_test_state_release` lets it go.
    pub const STATE_KEEP_STREAM: u64 = 1 << 48;
    /// A `notify` of a message with the id `ping` is answered, from inside the call, with a message of the
    /// plugin's own made as [`host_call::CTX_CREATE_MESSAGE`](crate::host_call::CTX_CREATE_MESSAGE) makes it,
    /// sent through the peer.
    pub const REPLY_IN_NOTIFY: u64 = 1 << 49;
    /// `getParameterCount` answers `i32::MAX`.
    pub const PARAM_COUNT_HUGE: u64 = 1 << 50;
    /// `getParameterCount` answers 1048577 (one above the most a host lists).
    pub const PARAM_COUNT_ABOVE_CAP: u64 = 1 << 51;
    /// The default of the parameter at index 4 ("Program") is -1.
    pub const PARAM_DEFAULT_MINUS_ONE: u64 = 1 << 52;
    /// The unit of the parameter at index 3 ("Mode") is -5.
    pub const PARAM_UNIT_BELOW_MINUS_ONE: u64 = 1 << 53;
    /// The parameter at index 4 has the id of the one at index 3.
    pub const PARAM_DUPLICATE_ID: u64 = 1 << 54;
    /// A state call releases the stream once more than it owns, after its last use.
    pub const STATE_OVER_RELEASE: u64 = 1 << 55;
    /// `notify` releases the message once more than it owns, and the message's attribute list once.
    pub const MESSAGE_OVER_RELEASE: u64 = 1 << 56;
    /// A state call releases the stream's attribute list (`getAttributes`) once, though it was not given a
    /// reference.
    pub const ATTRIBUTES_OVER_RELEASE: u64 = 1 << 57;
    /// A state call does not ask its stream for `IStreamAttributes`: it only reads and writes, as a plugin that
    /// never touches the stream's count.
    pub const STATE_NO_QUERY: u64 = 1 << 58;
    /// `notify` keeps the message (`addRef`); [`tutti_test_kept_message_read`](crate::tutti_test_kept_message_read)
    /// reads it later.
    pub const MESSAGE_KEEP: u64 = 1 << 59;
    /// `beginEditFromHost` makes the parameter at index 3 ("Mode") automatable from then on.
    pub const FLIP_FLAGS_ON_BEGIN: u64 = 1 << 60;
    /// `setParamNormalized` calls the handler's `performEdit` for the parameter "Meter", not the one set.
    pub const ECHO_OTHER_EDIT_IN_SET: u64 = 1 << 61;
    /// The flags of the parameter at index 3 ("Mode") carry bit 9, which the header leaves undefined.
    pub const PARAM_FLAGS_UNDEFINED: u64 = 1 << 62;
    /// The title of the parameter at index 3 ("Mode") is empty.
    pub const PARAM_TITLE_EMPTY: u64 = 1 << 63;
}

/// A `tresult` that is none of `kResultOk`, `kResultFalse`, `kInvalidArgument`, `kNotImplemented`,
/// `kInternalError`, `kNotInitialized`, `kOutOfMemory` or `kNoInterface` of any OS.
pub const BAD_TRESULT: i32 = 0x0123_4567;

/// The "no override" value of `tutti_test_set_result`.
pub const NO_OVERRIDE: i32 = i32::MIN;

/// The calls of `tutti_test_set_result` (the `tresult` they answer can be overridden) and the `a` of an
/// `ILLEGAL` record. The overriding value is the running OS's `tresult`, as the generated `kResultOk` and
/// its siblings are.
pub mod call {
    /// `IPluginBase::initialize` (both the component's and the controller's).
    pub const INITIALIZE: u32 = 1;
    /// `IComponent::setIoMode`.
    pub const SET_IO_MODE: u32 = 2;
    /// `IComponent::getControllerClassId`.
    pub const GET_CONTROLLER_CLASS_ID: u32 = 3;
    /// `IComponent::setActive`.
    pub const SET_ACTIVE: u32 = 4;
    /// `IComponent::activateBus`.
    pub const ACTIVATE_BUS: u32 = 5;
    /// `IAudioProcessor::setupProcessing`.
    pub const SETUP_PROCESSING: u32 = 6;
    /// `IAudioProcessor::setProcessing`.
    pub const SET_PROCESSING: u32 = 7;
    /// `IAudioProcessor::process`.
    pub const PROCESS: u32 = 8;
    /// `IAudioProcessor::setBusArrangements`: the answer for an arrangement it accepts (it answers
    /// `kResultFalse` for the others whatever the override).
    pub const SET_BUS_ARRANGEMENTS: u32 = 9;
    /// `IAudioProcessor::canProcessSampleSize`.
    pub const CAN_PROCESS_SAMPLE_SIZE: u32 = 10;
    /// `IComponent::getRoutingInfo`.
    pub const GET_ROUTING_INFO: u32 = 11;
    /// `IComponent::getState`.
    pub const COMP_GET_STATE: u32 = 12;
    /// `IComponent::setState`.
    pub const COMP_SET_STATE: u32 = 13;
    /// `IEditController::setComponentState`.
    pub const CTRL_SET_COMPONENT_STATE: u32 = 14;
    /// `IEditController::getState`.
    pub const CTRL_GET_STATE: u32 = 15;
    /// `IEditController::setState`.
    pub const CTRL_SET_STATE: u32 = 16;
    /// `IAudioPresentationLatency::setAudioPresentationLatencySamples`.
    pub const SET_PRESENTATION_LATENCY: u32 = 17;
    /// `IConnectionPoint::connect`.
    pub const CONNECT: u32 = 18;
    /// `IConnectionPoint::disconnect`.
    pub const DISCONNECT: u32 = 19;
    /// `IConnectionPoint::notify`.
    pub const NOTIFY: u32 = 20;
    /// `IPluginBase::terminate`.
    pub const TERMINATE: u32 = 21;
    /// `IEditController::setComponentHandler`.
    pub const SET_COMPONENT_HANDLER: u32 = 22;
    /// `IEditController::setParamNormalized`.
    pub const SET_PARAM_NORMALIZED: u32 = 23;
    /// `IComponent::getBusInfo` (only as an `ILLEGAL` call id: its answer is not overridable).
    pub const GET_BUS_INFO: u32 = 24;
    /// `IComponent::getBusCount` (only as an `ILLEGAL` call id).
    pub const GET_BUS_COUNT: u32 = 25;
    /// `IAudioProcessor::getBusArrangement` (only as an `ILLEGAL` call id).
    pub const GET_BUS_ARRANGEMENT: u32 = 26;
    /// `IAudioProcessor::getLatencySamples` (only as an `ILLEGAL` call id).
    pub const GET_LATENCY: u32 = 27;
    /// `IAudioProcessor::getTailSamples` (only as an `ILLEGAL` call id).
    pub const GET_TAIL: u32 = 28;
    /// `IProcessContextRequirements::getProcessContextRequirements` (only as an `ILLEGAL` call id).
    pub const GET_PROCESS_CONTEXT_REQUIREMENTS: u32 = 29;
    /// A controller call that needs an initialized controller (only as an `ILLEGAL` call id).
    pub const CONTROLLER_CALL: u32 = 30;
    /// `IEditController::getParamStringByValue`.
    pub const PARAM_STRING_BY_VALUE: u32 = 31;
    /// `IEditController::getParamValueByString`.
    pub const PARAM_VALUE_BY_STRING: u32 = 32;
    /// `IEditControllerHostEditing::beginEditFromHost` and `endEditFromHost`.
    pub const HOST_EDIT: u32 = 33;
    /// `IConnectionPoint::connect` of the separate controller only, over [`CONNECT`]'s answer.
    pub const CONTROLLER_CONNECT: u32 = 34;
    /// The number of overridable call ids (exclusive upper bound).
    pub const COUNT: u32 = 35;
}

pub(crate) static EXTS: AtomicU32 = AtomicU32::new(ext::CONNECTION_POINT);
pub(crate) static FAULTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static LATENCY: AtomicU32 = AtomicU32::new(0);
pub(crate) static TAIL: AtomicU32 = AtomicU32::new(0);
pub(crate) static SEQ: AtomicU64 = AtomicU64::new(0);
static RESULTS: [AtomicI32; call::COUNT as usize] =
    [const { AtomicI32::new(NO_OVERRIDE) }; call::COUNT as usize];

pub(crate) static MODULE_ENTRY: AtomicU32 = AtomicU32::new(0);
pub(crate) static MODULE_EXIT: AtomicU32 = AtomicU32::new(0);
pub(crate) static FACTORY_CREATED: AtomicU32 = AtomicU32::new(0);
pub(crate) static FACTORIES_ALIVE: AtomicU32 = AtomicU32::new(0);
pub(crate) static INSTANCES_CREATED: AtomicU32 = AtomicU32::new(0);
pub(crate) static INSTANCES_ALIVE: AtomicU32 = AtomicU32::new(0);
pub(crate) static RELEASE_CALLS: AtomicU64 = AtomicU64::new(0);
pub(crate) static ADD_REF_CALLS: AtomicU64 = AtomicU64::new(0);

/// What the test reads with `tutti_test_counts`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    /// How often the module entry ran.
    pub module_entry: u32,
    /// How often the module exit ran.
    pub module_exit: u32,
    /// How many times `GetPluginFactory` ran (returned a factory or not).
    pub factory_created: u32,
    /// How many factories are alive (not released to zero).
    pub factories_alive: u32,
    /// How many objects the factory has created (components, controllers, compatibility objects).
    pub instances_created: u32,
    /// How many of them are alive (their destructor has not run).
    pub instances_alive: u32,
    /// How many `release` calls the plugin's objects (the factory's included) received.
    pub release_calls: u64,
    /// How many `addRef` calls (and successful `queryInterface`s) they received.
    pub add_ref_calls: u64,
    /// How many records the full queue dropped (it keeps the newest 100000).
    pub records_dropped: u64,
    /// How many records `process` dropped under `QUIET` (ring full or lock contended).
    pub ring_dropped: u64,
    /// How many view objects are alive: the views, the run loop handlers (timer and event) and the context
    /// menu target the plugin made (their destructor has not run). The plugin's own references count: a
    /// registered handler is held until it is unregistered (or, under `view_fault::RL_KEEP_ON_REMOVED`, until
    /// `removed`), and the menu target until `view_call::MENU_RELEASE`.
    pub view_objects_alive: u32,
}

pub(crate) fn counts() -> Counts {
    Counts {
        module_entry: MODULE_ENTRY.load(Ordering::SeqCst),
        module_exit: MODULE_EXIT.load(Ordering::SeqCst),
        factory_created: FACTORY_CREATED.load(Ordering::SeqCst),
        factories_alive: FACTORIES_ALIVE.load(Ordering::SeqCst),
        instances_created: INSTANCES_CREATED.load(Ordering::SeqCst),
        instances_alive: INSTANCES_ALIVE.load(Ordering::SeqCst),
        release_calls: RELEASE_CALLS.load(Ordering::SeqCst),
        add_ref_calls: ADD_REF_CALLS.load(Ordering::SeqCst),
        records_dropped: crate::record::DROPPED.load(Ordering::SeqCst),
        ring_dropped: crate::record::RING_DROPPED.load(Ordering::SeqCst),
        view_objects_alive: crate::view::OBJECTS_ALIVE.load(Ordering::SeqCst),
    }
}

pub(crate) fn set_result(call: u32, tresult: i32) {
    if let Some(slot) = RESULTS.get(call as usize) {
        slot.store(tresult, Ordering::SeqCst);
    }
}

/// The `tresult` a call answers: the script's override, or `default`.
pub(crate) fn res(call: u32, default: i32) -> i32 {
    match RESULTS
        .get(call as usize)
        .map(|s| s.load(Ordering::Relaxed))
    {
        Some(v) if v != NO_OVERRIDE => v,
        _ => default,
    }
}

pub(crate) fn fault(bit: u64) -> bool {
    FAULTS.load(Ordering::Relaxed) & bit != 0
}

pub(crate) fn ext_on(bit: u32) -> bool {
    EXTS.load(Ordering::Relaxed) & bit != 0
}

pub(crate) fn next_seq() -> f64 {
    (SEQ.fetch_add(1, Ordering::SeqCst) + 1) as f64
}

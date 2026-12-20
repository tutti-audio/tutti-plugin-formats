//! The record queue: what the host did, and the plugin saw, in the order it happened.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::state::{EXTS, ext};

/// One thing the host did, or the plugin saw. Fixed-size so a test reads it across the C ABI.
///
/// What `a`, `b`, `c`, `x` and `y` hold is stated on each constant of [`kind`].
///
/// Two rules hold for the records of the plugin's own objects (the ones of `kind::INITIALIZE` and the
/// other calls of the components and controllers, not the factory's, the process records or the host
/// calls):
///
/// - `c` is the object id: `serial << 8 | role`, where `serial` counts the objects the factory created
///   from 1, and `role` is [`role::GAIN`], [`role::INSTRUMENT`] or [`role::CONTROLLER`];
/// - `x` is the global call sequence number (1-based, shared by every object and the factory), so a test
///   compares the order of two calls on different objects by it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Record {
    /// What happened: one of the [`kind`] constants.
    pub kind: u32,
    /// The OS thread that ran it (`tutti_test_current_thread` of that thread).
    pub thread: u64,
    /// An integer, by kind.
    pub a: i64,
    /// An integer, by kind.
    pub b: i64,
    /// An integer, by kind.
    pub c: i64,
    /// A float, by kind.
    pub x: f64,
    /// A float, by kind.
    pub y: f64,
}

impl Record {
    pub(crate) const ZERO: Record = Record {
        kind: 0,
        thread: 0,
        a: 0,
        b: 0,
        c: 0,
        x: 0.0,
        y: 0.0,
    };
}

/// The roles of an object, the low byte of an object id (`c` of its records).
pub mod role {
    /// The gain effect's component.
    pub const GAIN: u32 = 1;
    /// The instrument: a single component that is its own edit controller.
    pub const INSTRUMENT: u32 = 2;
    /// The gain effect's separate edit controller.
    pub const CONTROLLER: u32 = 3;
    /// The compatibility class's object.
    pub const COMPAT: u32 = 4;
}

/// The lifecycle states the plugin tracks per object (`b` of an [`kind::ILLEGAL`] record).
///
/// The order is the header's: Created, Initialized (`initialize` ran), SetupDone (`setupProcessing`
/// ran), Active (`setActive(true)` ran), Processing (`setProcessing(true)` ran), Terminated.
pub mod lifecycle {
    /// Just created.
    pub const CREATED: u8 = 0;
    /// After `initialize`.
    pub const INITIALIZED: u8 = 1;
    /// After `setupProcessing`.
    pub const SETUP_DONE: u8 = 2;
    /// After `setActive(true)`.
    pub const ACTIVE: u8 = 3;
    /// After `setProcessing(true)`.
    pub const PROCESSING: u8 = 4;
    /// After `terminate`.
    pub const TERMINATED: u8 = 5;
}

/// The values of [`Record::kind`].
///
/// "Call record" below means a record that follows the two rules of [`Record`]: `c` the object id, `x`
/// the sequence number.
pub mod kind {
    /// The module's entry (`ModuleEntry`, `bundleEntry` or `InitDll`): `a` 1 if it returned true, 0 if the
    /// `fault::ENTRY_FAILS` bit made it return false.
    pub const MODULE_ENTRY: u32 = 1;
    /// The module's exit: `a` 1 if it returned true, 0 under `fault::EXIT_FAILS`.
    pub const MODULE_EXIT: u32 = 2;
    /// `GetPluginFactory`: `a` 1 if it returned a factory, 0 under `fault::FACTORY_NULL`.
    pub const GET_FACTORY: u32 = 3;
    /// `IPluginFactory::getFactoryInfo`: `a` the answer it gave.
    pub const FACTORY_GET_INFO: u32 = 4;
    /// `countClasses`: `a` the answer it gave (negative under `fault::NEGATIVE_COUNT`).
    pub const FACTORY_COUNT: u32 = 5;
    /// A class info call: `a` 1 for `getClassInfo`, 2 for `getClassInfo2`, 3 for `getClassInfoUnicode`; `b`
    /// the index asked; `c` the answer it gave.
    pub const FACTORY_CLASS_INFO: u32 = 6;
    /// `createInstance`: `a` the class index (`class::*`, -1 for an id it does not know); `b` the answer it
    /// gave; `c` the serial of the object it made (0 if none); `x` the index of the interface id asked
    /// (0 `FUnknown`, 1 `IPluginBase`, 2 `IComponent`, 3 `IAudioProcessor`, 4 `IEditController`, 5
    /// `IConnectionPoint`, 6 `IPluginCompatibility`; -1 for any other).
    pub const CREATE_INSTANCE: u32 = 7;
    /// `IPluginFactory3::setHostContext`: `a` 1 if the context is non-null; `b` the answer it gave. The
    /// host context's `IHostApplication::getName` and the answers of its `queryInterface` follow as
    /// [`TEXT`] and [`HOST_QUERY`] records (origin 0).
    pub const SET_HOST_CONTEXT: u32 = 8;
    /// A text that follows the record of kind `a`: `b` its length in UTF-16 units, `c` its serial. The text
    /// itself is read, in the order the records were made, with `tutti_test_take_text`.
    pub const TEXT: u32 = 9;
    /// What an `FUnknown::queryInterface` on a host object answered: `a` the origin (0 the factory's
    /// `setHostContext`, 1 a component's `initialize`, 2 a controller's `initialize`, 3 a
    /// `QUERY_CONTEXT` host call, 4 a `QUERY_HANDLER` host call); `b` the index in the table that origin
    /// uses (`host_call::CONTEXT_TABLE` for 0 to 3, `host_call::HANDLER_TABLE` for 4); `c` the `tresult`; `x` 1 if the pointer written was non-null; `y` 1 if `*obj` was null after
    /// the call (what a failed query must leave).
    pub const HOST_QUERY: u32 = 10;

    /// `IPluginBase::initialize`: `a` 1 if the context is non-null; `b` the answer it gave. Call record.
    pub const INITIALIZE: u32 = 11;
    /// `IPluginBase::terminate`: `b` the answer it gave. Call record.
    pub const TERMINATE: u32 = 12;
    /// An object's destructor ran (the last reference was released): `c` the object id; `x` the sequence
    /// number.
    pub const DESTROY: u32 = 13;
    /// `IComponent::getControllerClassId`: `b` the answer it gave. Call record.
    pub const GET_CONTROLLER_CLASS_ID: u32 = 14;
    /// `IComponent::setIoMode`: `a` the mode; `b` the answer it gave. Call record.
    pub const SET_IO_MODE: u32 = 15;
    /// `IComponent::getBusCount`: `a` the media type; `b` the direction; `y` the answer it gave. Call record.
    pub const GET_BUS_COUNT: u32 = 16;
    /// `IComponent::getBusInfo`: `a` the media type | direction << 8 | index << 16; `b` the answer it
    /// gave; `y` the channel count it wrote. Call record.
    pub const GET_BUS_INFO: u32 = 17;
    /// `IComponent::getRoutingInfo`: `b` the answer it gave. Call record.
    pub const GET_ROUTING_INFO: u32 = 18;
    /// `IComponent::activateBus`: `a` the media type | direction << 8 | index << 16; `b` the state asked;
    /// `y` the answer it gave. Call record.
    pub const ACTIVATE_BUS: u32 = 19;
    /// `IComponent::setActive`: `a` the state asked; `b` the answer it gave. Call record.
    pub const SET_ACTIVE: u32 = 20;
    /// `IComponent::setState`: `a` the bytes read from the stream; `b` the first eight of them, as a
    /// little-endian integer; `y` the answer it gave. Call record.
    pub const COMP_SET_STATE: u32 = 21;
    /// `IComponent::getState`: `a` the bytes written; `y` the answer it gave. Call record.
    pub const COMP_GET_STATE: u32 = 22;
    /// `IAudioProcessor::setBusArrangements`: `a` numIns | numOuts << 16; `b` the first input arrangement
    /// (-1 if none); `c` is the object id as for every call record; `x` the sequence number; `y` the first
    /// output arrangement (-1 if none). The answer is not recorded: the host sees it.
    pub const SET_BUS_ARRANGEMENTS: u32 = 23;
    /// `IAudioProcessor::getBusArrangement`: `a` the direction | index << 8; `b` the answer it gave; `y`
    /// the arrangement it wrote. Call record.
    pub const GET_BUS_ARRANGEMENT: u32 = 24;
    /// `IAudioProcessor::canProcessSampleSize`: `a` the symbolic sample size; `b` the answer it gave. Call
    /// record.
    pub const CAN_PROCESS_SAMPLE_SIZE: u32 = 25;
    /// `IAudioProcessor::getLatencySamples`: `y` the answer it gave. Call record.
    pub const GET_LATENCY: u32 = 26;
    /// `IAudioProcessor::setupProcessing`: `a` the process mode | symbolic sample size << 8; `b` the
    /// maximum samples per block; `y` the sample rate; the answer is `fault::BAD_SETUP_RESULT` or the
    /// override. Call record.
    pub const SETUP_PROCESSING: u32 = 27;
    /// `IAudioProcessor::setProcessing`: `a` the state asked; `b` the answer it gave. Call record.
    pub const SET_PROCESSING: u32 = 28;
    /// `IAudioProcessor::getTailSamples`: `y` the answer it gave. Call record.
    pub const GET_TAIL: u32 = 29;
    /// `IProcessContextRequirements::getProcessContextRequirements`: `y` the flags it answered. Call record.
    pub const GET_PROCESS_CONTEXT_REQUIREMENTS: u32 = 30;
    /// `IAudioPresentationLatency::setAudioPresentationLatencySamples`: `a` the direction | index << 8; `b`
    /// the latency; `y` the answer it gave. Call record.
    pub const SET_PRESENTATION_LATENCY: u32 = 31;
    /// `IConnectionPoint::connect`: `a` 1 if the peer is non-null; `b` the answer it gave. Call record.
    pub const CONNECT: u32 = 32;
    /// `IConnectionPoint::disconnect`: `a` 1 if the peer is the one connected; `b` the answer it gave. Call
    /// record.
    pub const DISCONNECT: u32 = 33;
    /// `IConnectionPoint::notify`: `a` 1 if the message is non-null; `b` the length of its id, -1 if it has
    /// none; `y` the answer it gave. Call record. The id follows as a [`TEXT`] record, then one
    /// [`MESSAGE_ATTRIBUTE`] per well-known key.
    pub const NOTIFY: u32 = 34;
    /// One attribute of a message the plugin received (it asks for the keys `"int"`, `"float"`, `"string"`
    /// and `"binary"`): `a` the key (0 int, 1 float, 2 string, 3 binary); `b` the `tresult` of the get; `c`
    /// the int, the string's length in units or the binary's size; `x` the float; `y` the binary's first byte
    /// (-1 if none). A string follows as a [`TEXT`] record.
    pub const MESSAGE_ATTRIBUTE: u32 = 35;
    /// The answer of a host's `IHostApplication::getName`: `a` the origin (as for [`HOST_QUERY`], 3 for a
    /// `CTX_GET_NAME` host call); `b` the `tresult`. The name follows as a [`TEXT`] record.
    pub const HOST_NAME: u32 = 36;

    /// `IAudioProcessor::process`, the first record of a block: `a` the number of samples; `b` the process
    /// mode | symbolic sample size << 8; `c` numInputs | numOutputs << 8 | non-null flags << 16 (bit 0
    /// `processContext`, 1 `inputParameterChanges`, 2 `outputParameterChanges`, 3 `inputEvents`, 4
    /// `outputEvents`, 5 `inputs`, 6 `outputs`); `x` the sequence number. (`c` is not an object id here.)
    pub const PROCESS: u32 = 40;
    /// One audio bus of a block: `a` the direction (0 input, 1 output) | index << 8; `b` numChannels |
    /// (1 if every channel pointer is non-null, else 0) << 16; `c` the silence flags (a bit pattern);
    /// `x` the sequence number of the block.
    pub const PROCESS_BUS: u32 = 41;
    /// The `ProcessContext` of a block (only if non-null): `a` the state flags; `b` systemTime; `c`
    /// projectTimeSamples; `x` sampleRate; `y` tempo.
    pub const PROCESS_CONTEXT: u32 = 42;
    /// The rest of the `ProcessContext`: `a` continuousTimeSamples; `b` timeSigNumerator; `c`
    /// timeSigDenominator; `x` projectTimeMusic (the ppq); `y` barPositionMusic.
    pub const PROCESS_CONTEXT2: u32 = 43;
    /// The input event list: `a` its `getEventCount` (-1 if the list is null).
    pub const PROCESS_EVENT_COUNT: u32 = 44;
    /// One input event: `a` type | flags << 16 | busIndex << 32; `b` sampleOffset; `x` ppqPosition; `c` and
    /// `y` the first payload words, by type:
    /// note on (0): `c` channel | pitch << 16 | noteId << 32, `y` velocity;
    /// note off (1): `c` as for note on, `y` velocity;
    /// data (2): `c` size;
    /// poly pressure (3): `c` as for note on, `y` pressure;
    /// note expression value (4): `c` typeId | noteId << 32, `y` value;
    /// note expression text (5): `c` typeId | noteId << 32;
    /// chord (6): `c` root | bassNote << 16 | mask << 32;
    /// scale (7): `c` root | mask << 16;
    /// note expression int value (8): `c` typeId | noteId << 32;
    /// legacy MIDI CC out (65535): `c` controlNumber | channel << 8 | value << 16 | value2 << 24.
    /// A [`PROCESS_EVENT_PAYLOAD`] follows every one.
    pub const PROCESS_EVENT: u32 = 45;
    /// The rest of an input event's payload: `a`, `b`, `c`, `x`, `y` by type:
    /// note on: `a` length, `b` 0, `x` tuning; note off: `x` tuning;
    /// data: `a` the data type, `b` the first byte (-1 if the size is 0 or the bytes are null), `c` 1 if the
    /// bytes pointer is non-null;
    /// note expression text, chord, scale: `a` textLen, `c` 1 if the text pointer is non-null (the text
    /// follows as a [`TEXT`] record, except when `QUIET`);
    /// note expression int value: `a` the value; everything else 0.
    pub const PROCESS_EVENT_PAYLOAD: u32 = 46;
    /// The input parameter changes: `a` its `getParameterCount` (-1 if the object is null).
    pub const PROCESS_PARAM_COUNT: u32 = 47;
    /// One input parameter queue: `a` its id; `b` its point count; `c` its index in the changes.
    pub const PROCESS_PARAM_QUEUE: u32 = 48;
    /// One point of an input parameter queue: `a` the id; `b` the sampleOffset; `c` the point index; `x` the
    /// value.
    pub const PROCESS_PARAM_POINT: u32 = 49;
    /// What the plugin's output parameter change got from the host: `a` 1 if `addParameterData` answered a
    /// queue; `b` the answer of `addPoint` (the `tresult`, or -1 if there was no queue); `c` the parameter
    /// id; `x` the value written; `y` the offset written. One per point the plugin adds (the meter's, and
    /// the faulty ones).
    pub const PROCESS_OUT_PARAM: u32 = 50;
    /// What the plugin's output event got from the host: `a` the answer of `addEvent`; `b` the event type;
    /// `c` the busIndex written; `x` the sampleOffset written.
    pub const PROCESS_OUT_EVENT: u32 = 51;
    /// The last record of a block: `a` the `tresult` `process` returned; `x` the sequence number.
    pub const PROCESS_DONE: u32 = 52;
    /// Something that is called out of the header's order: `a` the call (`call::*`); `b` the state the
    /// object was in (`lifecycle`); `c` the object id; `x` the sequence number. Recorded before the
    /// call's own record.
    pub const ILLEGAL: u32 = 53;
    /// A process-time object kept (see `ext::RETAIN`): `a` which (0 inputParameterChanges, 1
    /// outputParameterChanges, 2 inputEvents, 3 outputEvents, 4 the first queue of the input changes); `b`
    /// the pointer.
    pub const RETAINED: u32 = 54;

    /// `IEditController::setComponentState`: `a` the bytes read; `b` the first eight, little-endian; `y` the
    /// answer it gave. Call record.
    pub const CTRL_SET_COMPONENT_STATE: u32 = 60;
    /// `IEditController::setState`: as [`CTRL_SET_COMPONENT_STATE`].
    pub const CTRL_SET_STATE: u32 = 61;
    /// `IEditController::getState`: `a` the bytes written; `y` the answer it gave. Call record.
    pub const CTRL_GET_STATE: u32 = 62;
    /// `getParameterCount`: `y` the answer it gave. Call record.
    pub const GET_PARAMETER_COUNT: u32 = 63;
    /// `getParameterInfo`: `a` the index; `b` the answer it gave; `y` the id it wrote. Call record.
    pub const GET_PARAMETER_INFO: u32 = 64;
    /// `getParamStringByValue`: `a` the id; `b` the answer it gave; `y` the value asked. Call record.
    pub const GET_PARAM_STRING_BY_VALUE: u32 = 65;
    /// `getParamValueByString`: `a` the id; `b` the answer it gave; `y` the value it wrote. Call record.
    pub const GET_PARAM_VALUE_BY_STRING: u32 = 66;
    /// `normalizedParamToPlain`: `a` the id; `b` 0; `y` the value asked. Call record.
    pub const NORMALIZED_TO_PLAIN: u32 = 67;
    /// `plainParamToNormalized`: `a` the id; `y` the value asked. Call record.
    pub const PLAIN_TO_NORMALIZED: u32 = 68;
    /// `getParamNormalized`: `a` the id; `y` the answer it gave. Call record.
    pub const GET_PARAM_NORMALIZED: u32 = 69;
    /// `setParamNormalized`: `a` the id; `b` the answer it gave; `y` the value asked. Call record.
    pub const SET_PARAM_NORMALIZED: u32 = 70;
    /// `setComponentHandler`: `a` 1 if the handler is non-null (0 releases the one it had); `b` the
    /// answer it gave. Call record.
    pub const SET_COMPONENT_HANDLER: u32 = 71;
    /// `createView`: `a` 1 if the name is non-null. Call record.
    pub const CREATE_VIEW: u32 = 72;
    /// `IEditController2` call: `a` 0 `setKnobMode`, 1 `openHelp`, 2 `openAboutBox`; `b` the argument.
    /// Call record.
    pub const CTRL2_CALL: u32 = 73;
    /// `IEditControllerHostEditing`: `a` 0 `beginEditFromHost`, 1 `endEditFromHost`; `b` the parameter id.
    /// Call record.
    pub const HOST_EDIT: u32 = 74;

    /// What a state call saw of its stream (`IStreamAttributes`): `a` 1 if the stream answered it; `b` the
    /// `tresult` of `getFileName`; `y` the `tresult` of `getAttributes` being non-null (1) or null (0). A
    /// text follows when `getFileName` answered `kResultOk`. Made once per state call, by the object whose
    /// call it was (`c`).
    pub const STREAM_CONTEXT: u32 = 90;
    /// One attribute of the stream's list: `a` the key (0 `StateType`, 1 `Name`, 2 `FileName`, 3
    /// `FilePathString`); `b` the `tresult` of `getString`; a text follows when it answered `kResultOk`.
    pub const STREAM_CONTEXT_ATTR: u32 = 91;
    /// One operation of the state script (`tutti_test_state_script`): `a` the operation, `b` the `tresult`,
    /// `c` the value it gave (a position, a size, or the bytes read), `x` the phase, `y` the argument.
    pub const STATE_OP: u32 = 92;
    /// A read of the message `MESSAGE_KEEP` kept: `a` the length of its id (-1 if `getMessageID` answered
    /// null); `b` 1 if `getAttributes` answered non-null; `c` the attribute `int` (0 if unread); `y` the
    /// `tresult` of `getInt`.
    pub const KEPT_MESSAGE: u32 = 93;

    /// The result of a `tutti_test_host_call`: `a` the call kind (`host_call::*`); `b` the `tresult` (or
    /// one of the codes of the `host_call` module); `c` and `x`, `y` by call kind, see there.
    pub const HOST_CALL: u32 = 80;
    /// The result of a `tutti_test_retained_call`: `a` the call kind (`retained::*`); `b` the answer
    /// (a `tresult` or a count); `c` 1 if a returned pointer was non-null; `x` and `y` values read, by kind.
    pub const RETAINED_CALL: u32 = 81;
    /// `tutti_test_over_release` ran: `a` the extra releases per object; `b` how many objects.
    pub const OVER_RELEASED: u32 = 82;
    /// The write the compatibility object's own thread made into the host's stream (`fault::COMPAT_FROM_THREAD`): `a` the
    /// answer it got.
    pub const COMPAT_THREAD_WRITE: u32 = 83;

    /// `createView` while [`view_ext::VIEW`](crate::view_ext::VIEW) is set (made after the controller's
    /// [`CREATE_VIEW`]): `a` 1 if the name was `"editor"`; `b` 1 if a view was returned. A [`TEXT`] record
    /// with the name follows when the name is non-null (owner [`VIEW_CREATE`]). Not made when the bit is clear.
    pub const VIEW_CREATE: u32 = 100;
    /// `IPlugView::isPlatformTypeSupported`: `a` the platform index of the type (0 `HWND`, 1 `NSView`, 2
    /// `X11EmbedWindowID`, 3 `WaylandSurfaceID`, 4 `HIView`, 5 `UIView`, -1 any other string, -2 a null
    /// pointer); `b` the `tresult` it answered.
    pub const VIEW_IS_PLATFORM: u32 = 101;
    /// `IPlugView::attached`: `a` the platform index (as for [`VIEW_IS_PLATFORM`]); `b` the `tresult` it
    /// answered; `c` the `parent` pointer as an integer (never dereferenced).
    pub const VIEW_ATTACHED: u32 = 102;
    /// `IPlugView::removed`: `a` 1 if the view was attached; `b` the `tresult` it answered (`kResultOk`). The
    /// run loop unregistrations it makes follow as [`VIEW_RUN_LOOP`] records.
    pub const VIEW_REMOVED: u32 = 103;
    /// `IPlugView::setFrame`: `a` 1 if the frame is non-null; `b` the `tresult` it answered (`kResultOk`); `c`
    /// 1 if the plugin holds a frame after the call (0 after a null frame, 1 after a null frame under
    /// [`view_fault::KEEP_FRAME`](crate::view_fault::KEEP_FRAME)).
    pub const VIEW_SET_FRAME: u32 = 104;
    /// `IPlugView::onWheel`: `x` the distance; `b` the `tresult` it answered.
    pub const VIEW_WHEEL: u32 = 105;
    /// `IPlugView::onKeyDown` or `onKeyUp`: `a` the key (the UTF-16 unit); `b` the `keyCode`; `c` the
    /// `modifiers`; `x` 0 for a key down, 1 for a key up; `y` the `tresult` it answered.
    pub const VIEW_KEY: u32 = 106;
    /// `IPlugView::getSize`: `a` left, `b` top, `c` right, `x` bottom of the rect it wrote; `y` the `tresult`
    /// it answered.
    pub const VIEW_GET_SIZE: u32 = 107;
    /// `IPlugView::onSize`: `a` left, `b` top, `c` right, `x` bottom of the rect it was given; `y` the
    /// `tresult` it answered. (A null rect is `kInvalidArgument` with all of `a`, `b`, `c`, `x` 0.)
    pub const VIEW_ON_SIZE: u32 = 108;
    /// `IPlugView::onFocus`: `a` the state; `b` the `tresult` it answered (`kResultOk`).
    pub const VIEW_FOCUS: u32 = 109;
    /// `IPlugView::canResize`: `b` the `tresult` it answered.
    pub const VIEW_CAN_RESIZE: u32 = 110;
    /// `IPlugView::checkSizeConstraint`: `a` left, `b` top, `c` right, `x` bottom of the rect it was given
    /// (before it changed it); `y` the `tresult` it answered.
    pub const VIEW_CHECK_SIZE: u32 = 111;
    /// `IPlugViewContentScaleSupport::setContentScaleFactor`: `x` the factor; `b` the `tresult` it answered.
    pub const VIEW_SCALE: u32 = 112;
    /// `IParameterFinder::findParameter`: `a` the x position; `b` the y position; `c` the id it wrote (0 if it
    /// wrote none); `y` the `tresult` it answered.
    pub const VIEW_FIND: u32 = 113;
    /// An `IPlugFrame::resizeView` the plugin made with the view as its first argument and a rect from the
    /// origin: `a` the width, `b` the height of the rect passed; `c` the `tresult` the host answered; `x` where
    /// it was made (0 inside `attached` under `view_fault::RESIZE_IN_ATTACHED`, 1 inside `onSize` under
    /// `view_fault::RESIZE_IN_ON_SIZE`, 2 from a `tutti_test_view_call`).
    pub const VIEW_FRAME_CALL: u32 = 114;
    /// An `IRunLoop` call the plugin made: `a` the operation (0 `queryInterface(IRunLoop)`, 1
    /// `registerTimer`, 2 `unregisterTimer`, 3 `registerEventHandler`, 4 `unregisterEventHandler`); `b` the
    /// handler slot (0 to 3; -1 for a query); `c` the source of the run loop (0 the frame, 1 the host
    /// context); `x` the interval in milliseconds for a timer registration, the file descriptor for an fd
    /// operation (-1 if the slot has none), else 0; `y` the `tresult` the host answered. Made by
    /// `tutti_test_view_call`, by `removed`, and by the callbacks the `view_fault::RL_*` faults name.
    pub const VIEW_RUN_LOOP: u32 = 115;
    /// The plugin's `ITimerHandler::onTimer` ran: `a` the slot (0 to 3).
    pub const VIEW_TIMER: u32 = 116;
    /// The plugin's `IEventHandler::onFDIsSet` ran: `a` the slot; `b` the file descriptor the host passed; `c`
    /// 1 if the handler read and discarded one byte of its own registered descriptor.
    pub const VIEW_FD: u32 = 117;
    /// A menu item the plugin read from the host's `IContextMenu::getItem` (`MENU_GET_ITEM` and
    /// `MENU_EXECUTE_HOST_ITEM`): `a` the index; `b` the item's tag; `c` its flags; `x` 1 if the target
    /// pointer was non-null (released at once); `y` the `tresult` of `getItem`. A [`TEXT`] record with the
    /// item's name follows (owner [`VIEW_MENU_ITEM`]; empty if `getItem` failed).
    pub const VIEW_MENU_ITEM: u32 = 118;
    /// The host called the plugin's `IContextMenuTarget::executeMenuItem`: `a` the tag. The plugin answers
    /// `kResultOk`.
    pub const VIEW_MENU_TARGET: u32 = 119;
    /// The result of a `tutti_test_view_call`: `a` the kind (`view_call::*`); `b` the `tresult` or code it
    /// answered (the count for `MENU_ITEM_COUNT`); `c`, `x`, `y` by kind, see the `view_call` module.
    pub const VIEW_CALL: u32 = 120;

    /// A call of an interface of [`extras`](crate::extras) that changes or reads something: `a` the call
    /// ([`extra_call`](crate::extra_call)); `b` and `y` its arguments, by call. Call record.
    pub const EXTRA_CALL: u32 = 130;

    /// A call the plugin made to the host's `IDataExchangeHandler` on a test's behalf, or from inside one of
    /// its own calls ([`dx_call`](crate::dx_call)): `a` the kind, `b` the `tresult` or code, `c` and `x` by
    /// kind (`x` 1.0 when made inside `setupProcessing` or `setActive`, 2.0 inside the receiver).
    pub const DX_CALL: u32 = 140;
    /// One `lockBlock` of `process`: `a` its `tresult`, `b` the block id (-1 if none), `c` the answer of the
    /// `freeBlock` that followed (-1 if none), `x` the sequence number the block was filled with, `y` the
    /// answer of the extra `freeBlock` a fault made (-1 if none).
    pub const DX_LOCK: u32 = 141;
    /// The receiver's `queueOpened`: `a` the user context, `b` the block size, `c` 1 if it asked for a
    /// background thread, `x` the role of the object that was called ([`role`](crate::record::role)).
    pub const DX_OPENED: u32 = 142;
    /// The receiver's `queueClosed`: `a` the user context, `x` the role of the object that was called.
    pub const DX_CLOSED: u32 = 143;
    /// The receiver's `onDataExchangeBlocksReceived`: `a` the user context, `b` the block count, `c` its
    /// `onBackgroundThread` argument, `x` the first block's sequence number, `y` the last's. The record's
    /// `thread` is the thread the call ran on.
    pub const DX_BLOCKS: u32 = 144;
    /// One block of a `DX_BLOCKS` call: `a` its block id, `b` its size, `c` its sequence number, `x` 1.0 if its
    /// bytes are the pattern, `y` the number of trailing zero bits of its address (its alignment is at least `1 << y`).
    pub const DX_BLOCK: u32 = 145;
    /// A `DataExchange` message a plugin half received (the SDK helper's fallback): `a` the user context, `b`
    /// the byte count of its `Data`, `c` the sequence number, `x` 1.0 if the pattern is intact.
    pub const DX_MESSAGE: u32 = 146;
}

/// How many records the queue keeps; past it the oldest is dropped and counted.
const QUEUE_CAP: usize = 100_000;
/// The records of the `QUIET` ring.
const RING_CAP: usize = 4096;

static QUEUE: Mutex<VecDeque<Record>> = Mutex::new(VecDeque::new());
static TEXTS: Mutex<VecDeque<Vec<u16>>> = Mutex::new(VecDeque::new());
pub(crate) static DROPPED: AtomicU64 = AtomicU64::new(0);
pub(crate) static RING_DROPPED: AtomicU64 = AtomicU64::new(0);
static TEXT_SERIAL: AtomicU64 = AtomicU64::new(0);

struct Ring {
    buf: [Record; RING_CAP],
    head: usize,
    len: usize,
}

static RING: Mutex<Ring> = Mutex::new(Ring {
    buf: [Record::ZERO; RING_CAP],
    head: 0,
    len: 0,
});

/// The id of the calling OS thread: `pthread_self` on unix, `GetCurrentThreadId` on Windows.
pub fn current_thread() -> u64 {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn pthread_self() -> usize;
        }
        // SAFETY: `pthread_self` takes no arguments and cannot fail.
        unsafe { pthread_self() as u64 }
    }
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetCurrentThreadId() -> u32;
        }
        // SAFETY: `GetCurrentThreadId` takes no arguments and cannot fail.
        u64::from(unsafe { GetCurrentThreadId() })
    }
}

/// Appends a record (locks and may allocate: not for the audio thread when `QUIET`).
pub(crate) fn push(kind: u32, a: i64, b: i64, c: i64, x: f64, y: f64) {
    let r = Record {
        kind,
        thread: current_thread(),
        a,
        b,
        c,
        x,
        y,
    };
    let mut q = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    if q.len() >= QUEUE_CAP {
        q.pop_front();
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
    q.push_back(r);
}

/// Appends a record from the audio thread: under `QUIET` into the preallocated ring (dropped when the
/// lock is contended or the ring is full), otherwise as [`push`].
pub(crate) fn push_rt(kind: u32, a: i64, b: i64, c: i64, x: f64, y: f64) {
    if EXTS.load(Ordering::Relaxed) & ext::QUIET == 0 {
        push(kind, a, b, c, x, y);
        return;
    }
    let r = Record {
        kind,
        thread: current_thread(),
        a,
        b,
        c,
        x,
        y,
    };
    match RING.try_lock() {
        Ok(mut ring) if ring.len < RING_CAP => {
            let at = (ring.head + ring.len) % RING_CAP;
            ring.buf[at] = r;
            ring.len += 1;
        }
        _ => {
            RING_DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Appends a [`kind::TEXT`] record and queues the text. Allocates.
pub(crate) fn push_text(owner: u32, units: &[u16]) {
    let serial = TEXT_SERIAL.fetch_add(1, Ordering::Relaxed) + 1;
    TEXTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(units.to_vec());
    push(
        kind::TEXT,
        i64::from(owner),
        units.len() as i64,
        serial as i64,
        0.0,
        0.0,
    );
}

/// Moves the ring's records to the queue (control thread).
fn drain_ring() {
    let mut ring = RING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut q = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    while ring.len > 0 {
        let r = ring.buf[ring.head];
        ring.head = (ring.head + 1) % RING_CAP;
        ring.len -= 1;
        if q.len() >= QUEUE_CAP {
            q.pop_front();
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
        q.push_back(r);
    }
}

/// Pops the oldest record (the `QUIET` ring's included, after the queue's).
pub(crate) fn take() -> Option<Record> {
    drain_ring();
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .pop_front()
}

/// Pops the oldest queued text.
pub(crate) fn take_text() -> Option<Vec<u16>> {
    TEXTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .pop_front()
}

/// The record a host call returns.
pub(crate) fn make(kind: u32, a: i64, b: i64, c: i64, x: f64, y: f64) -> Record {
    Record {
        kind,
        thread: current_thread(),
        a,
        b,
        c,
        x,
        y,
    }
}

/// Appends a ready record.
pub(crate) fn push_record(r: Record) {
    push(r.kind, r.a, r.b, r.c, r.x, r.y);
}

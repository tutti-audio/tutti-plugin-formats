//! The crate's error: which call was refused, and why.
//!
//! [`Error`] carries an [`ErrorKind`] (what sort of failure: match on it to decide what to do), a reason, the
//! plugin's raw `tresult` when a call answered one and, when there is one, a source. The reason is the whole
//! text `Display` prints, `"<call>: <what happened>"` ("show the editor: the plugin refused"), so an error that
//! passed through `?` still says which call failed; it omits the source. Walk
//! [`source()`](std::error::Error::source) to print the cause (the loader's error for a library that would
//! not load, an `io::Error` from a stream, a `Utf8Error`).
//!
//! The kinds name who is at fault:
//!
//! - [`Refused`](ErrorKind::Refused), [`Unsupported`](ErrorKind::Unsupported),
//!   [`WrongState`](ErrorKind::WrongState) and [`OutOfMemory`](ErrorKind::OutOfMemory): the plugin
//!   *declined* (a legal answer: `kResultFalse`, `kInternalError`, `kInvalidArgument`, `kNotImplemented`,
//!   `kNotInitialized`, `kOutOfMemory`);
//! - [`Malformed`](ErrorKind::Malformed): the plugin *broke* the ABI or the spec (a `tresult` outside the
//!   set, a count below zero, a value out of its range, text that is not text);
//! - [`InvalidInput`](ErrorKind::InvalidInput), [`Busy`](ErrorKind::Busy), [`Gone`](ErrorKind::Gone),
//!   [`NotProcessing`](ErrorKind::NotProcessing) and [`AlreadyProcessing`](ErrorKind::AlreadyProcessing):
//!   the *caller* called it wrong or at the wrong time;
//! - [`Incompatible`](ErrorKind::Incompatible), [`NotFound`](ErrorKind::NotFound),
//!   [`Panicked`](ErrorKind::Panicked) and [`Io`](ErrorKind::Io): the module, the class, a callback or
//!   a stream.
//!
//! A call that consumes a plugin and fails gives it back in [`Failed<S>`](Failed), one type for
//! `configure`, `activate`, `deactivate` and `close`. It holds a plugin, so it is `!Send`; `Error::from`
//! (as `io::IntoInnerError` converts to `io::Error`) drops the plugin and keeps the `Send + Sync` [`Error`]. It prints a fixed text ("the plugin was not
//! configured", "... activated", "... deactivated", "... closed") and has the [`Error`] as its `source`, so
//! a printed chain shows the cause once.
//!
//! # Examples
//!
//! Decide what to do from the kind, and print the chain:
//!
//! ```
//! use std::error::Error as _;
//! use tutti_vst3::{Error, ErrorKind};
//!
//! fn describe(error: &Error) -> String {
//!     let mut text = error.to_string();
//!     let mut cause = error.source();
//!     while let Some(next) = cause {
//!         text.push_str(&format!(": {next}"));
//!         cause = next.source();
//!     }
//!     text
//! }
//!
//! fn skip(error: &Error) -> bool {
//!     matches!(error.kind(), ErrorKind::Incompatible | ErrorKind::NotFound)
//! }
//! # let _ = (describe, skip);
//! ```

use std::error::Error as StdError;
use std::fmt;
use std::sync::OnceLock;

use crate::plugin::{Plugin, State};

/// The VST 3 call, or the group of calls, an [`Error`] is about. Its `Display` is the start of the error's
/// reason: every error says which call failed, so one that passes through `?` still names it.
///
/// A variant is named for what it does, verb first for an action on the plugin (`Activate`, `SetIoMode`,
/// `ActivateBus`) and by its subject first for a group of reads or writes of one thing (`ViewCreate`,
/// `StateSave`, `ParamsInfo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Call {
    /// Opening a module (`ModuleEntry`, `bundleEntry`, `InitDll`, `GetPluginFactory`).
    Open,
    /// Building a [`Host`](crate::host::Host).
    CreateHost,
    /// Reading the factory's own information (`getFactoryInfo`).
    FactoryInfo,
    /// Reading a class (`countClasses`, `getClassInfo*`).
    ClassInfo,
    /// Creating a plugin: `createInstance`, `initialize`, the controller, `connect`.
    CreatePlugin,
    /// Creating an object of a class without making a plugin of it (`createInstance`).
    CreateInstance,
    /// Storing the app's value in a plugin.
    SetBoundValue,
    /// `setupProcessing` (and `canProcessSampleSize`).
    Configure,
    /// `setActive(true)`.
    Activate,
    /// `setActive(false)`.
    Deactivate,
    /// `activateBus`.
    ActivateBus,
    /// `setBusArrangements` and `getBusArrangement`.
    SetBusArrangements,
    /// Reading a bus (`getBusCount`, `getBusInfo`, `getRoutingInfo`).
    BusInfo,
    /// `setIoMode`.
    SetIoMode,
    /// `IConnectionPoint::connect`.
    Connect,
    /// Taking the audio-thread role.
    Enter,
    /// `setProcessing(true)`.
    StartProcessing,
    /// `setProcessing(false)`.
    StopProcessing,
    /// `process`.
    Process,
    /// Closing a plugin.
    Close,
    /// `setAudioPresentationLatencySamples`.
    SetPresentationLatency,
    /// Reading the latency or the tail.
    Latency,
    /// Reading a parameter's description (`getParameterCount`, `getParameterInfo`).
    ParamsInfo,
    /// Reading a parameter's value (`getParamNormalized`).
    ParamsValue,
    /// Writing a parameter's value (`setParamNormalized`).
    ParamsSetValue,
    /// A parameter's value as text (`getParamStringByValue`).
    ParamsValueToText,
    /// A parameter's text as a value (`getParamValueByString`).
    ParamsTextToValue,
    /// Converting between normalized and plain values (`normalizedParamToPlain`, `plainParamToNormalized`).
    ParamsConvert,
    /// An edit the host makes (`beginEditFromHost`, `endEditFromHost`).
    ParamsEdit,
    /// Telling the controller how knobs respond (`setKnobMode`).
    ParamsKnobMode,
    /// Opening the plugin's help page (`openHelp`).
    ParamsOpenHelp,
    /// Opening the plugin's about box (`openAboutBox`).
    ParamsOpenAbout,
    /// Saving the component's or the controller's state (`getState`).
    StateSave,
    /// Loading a state (`setState`, `setComponentState`).
    StateLoad,
    /// Building a message or an attribute list.
    Message,
    /// Sending a message to a half of the plugin (`IConnectionPoint::notify`).
    SendMessage,
    /// Reading the plugin compatibility JSON.
    Compatibility,
    /// Creating the editor's view (`createView`, `setFrame`).
    ViewCreate,
    /// Giving the view its parent window (`attached`).
    ViewAttach,
    /// Reading the view's size (`getSize`).
    ViewSize,
    /// Setting the view's size (`onSize`).
    ViewSetSize,
    /// Asking the view to fit a size to its constraints (`checkSizeConstraint`).
    ViewAdjustSize,
    /// Sending the view a key (`onKeyDown`, `onKeyUp`).
    ViewKey,
    /// Sending the view the mouse wheel (`onWheel`).
    ViewWheel,
    /// Telling the view the display's scale (`setContentScaleFactor`).
    ViewScale,
    /// Asking the view which parameter is at a point (`findParameter`).
    ViewFindParameter,
    /// Reading a bundle's `moduleinfo.json`.
    #[cfg(feature = "moduleinfo")]
    ModuleInfo,
    /// Reading or selecting a unit (`getUnitCount`, `getUnitInfo`, `getSelectedUnit`, `selectUnit`,
    /// `getUnitByBus`).
    Units,
    /// Reading a program list or a program (`getProgramListCount`, `getProgramListInfo`, `getProgramName`,
    /// `getProgramInfo`, `getProgramPitchName`).
    Programs,
    /// Reading the note expressions of a bus channel or converting their values to text and back.
    NoteExpression,
    /// Reading the key switches of a bus channel.
    Keyswitch,
    /// Reading the physical UI mapping of a bus channel.
    PhysicalUi,
    /// Reading the MIDI controller assignments of the plugin.
    MidiMapping,
    /// Telling the plugin of live MIDI controller input.
    MidiLearn,
    /// Giving the plugin its channel context.
    ChannelContext,
    /// Asking the plugin for its XML representation.
    XmlRepresentation,
    /// Telling the plugin the automation state.
    AutomationState,
    /// Asking the plugin whether it can be prefetched.
    Prefetchable,
    /// Asking the plugin for the parameter of a function name.
    ParamFunction,
    /// Asking the plugin for the parameter that replaces another plugin's.
    RemapParam,
    /// Saving the data of a program or a unit (`getProgramData`, `getUnitData`).
    ProgramDataSave,
    /// Loading the data of a program or a unit (`setProgramData`, `setUnitData`, `setUnitProgramData`).
    ProgramDataLoad,
}

impl fmt::Display for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open the module",
            Self::CreateHost => "create the host",
            Self::FactoryInfo => "read the factory's information",
            Self::ClassInfo => "read a class",
            Self::CreatePlugin => "create the plugin",
            Self::CreateInstance => "create an instance",
            Self::SetBoundValue => "set the bound value",
            Self::Configure => "configure the plugin",
            Self::Activate => "activate",
            Self::Deactivate => "deactivate",
            Self::ActivateBus => "activate a bus",
            Self::SetBusArrangements => "set the bus arrangements",
            Self::BusInfo => "read a bus",
            Self::SetIoMode => "set the io mode",
            Self::Connect => "connect the components",
            Self::Enter => "take the audio-thread role",
            Self::StartProcessing => "start processing",
            Self::StopProcessing => "stop processing",
            Self::Process => "process a block",
            Self::Close => "close the plugin",
            Self::SetPresentationLatency => "set the presentation latency",
            Self::Latency => "read the latency or the tail",
            Self::ParamsInfo => "read a parameter",
            Self::ParamsValue => "read a parameter's value",
            Self::ParamsSetValue => "set a parameter's value",
            Self::ParamsValueToText => "show a parameter's value as text",
            Self::ParamsTextToValue => "read a parameter's value from text",
            Self::ParamsConvert => "convert a parameter's value",
            Self::ParamsEdit => "edit a parameter from the host",
            Self::ParamsKnobMode => "set the knob mode",
            Self::ParamsOpenHelp => "open the plugin's help page",
            Self::ParamsOpenAbout => "open the plugin's about box",
            Self::StateSave => "save the state",
            Self::StateLoad => "load the state",
            Self::Message => "build a message",
            Self::SendMessage => "send a message",
            Self::Compatibility => "read the compatibility information",
            Self::ViewCreate => "create the editor's view",
            Self::ViewAttach => "attach the editor's view",
            Self::ViewSize => "read the view's size",
            Self::ViewSetSize => "set the view's size",
            Self::ViewAdjustSize => "fit a size to the view's constraints",
            Self::ViewKey => "send the view a key",
            Self::ViewWheel => "send the view the mouse wheel",
            Self::ViewScale => "set the view's scale",
            Self::ViewFindParameter => "find the parameter at a point",
            #[cfg(feature = "moduleinfo")]
            Self::ModuleInfo => "read the module info",
            Self::Units => "read or select a unit",
            Self::Programs => "read a program list or a program",
            Self::NoteExpression => "read the note expressions",
            Self::Keyswitch => "read the key switches",
            Self::PhysicalUi => "read the physical UI mapping",
            Self::MidiMapping => "read the MIDI mapping",
            Self::MidiLearn => "send live MIDI input to the plugin",
            Self::ChannelContext => "give the channel context",
            Self::XmlRepresentation => "get the XML representation",
            Self::AutomationState => "set the automation state",
            Self::Prefetchable => "read the prefetch support",
            Self::ParamFunction => "find a parameter by its function",
            Self::RemapParam => "find the compatible parameter",
            Self::ProgramDataSave => "save the data of a program or a unit",
            Self::ProgramDataLoad => "load the data of a program or a unit",
        })
    }
}

/// What sort of failure an [`Error`] is: match on it to decide what to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ErrorKind {
    /// The plugin declined: it answered false (`kResultFalse`, `kInternalError`, `kInvalidArgument`, or an
    /// answer the call does not allow). Where the header makes false the normal "none" (no parameter under a
    /// point), the method says so.
    Refused,
    /// The thing the call needs has ended: a [`Processor`](crate::plugin::Processor) whose plugin was
    /// deactivated.
    Gone,
    /// The audio-thread role, or a resource the call needs, is held: by another thread (transient) or by an
    /// `AudioThread` that was forgotten (permanent).
    Busy,
    /// The call needs `start_processing` first.
    NotProcessing,
    /// The plugin is processing already.
    AlreadyProcessing,
    /// The caller's argument is not valid, and the plugin was not called.
    InvalidInput,
    /// [`Processor::enter`](crate::plugin::Processor::enter) on the plugin's own main thread. It is a setup
    /// error, not a transient one: take the role on this thread with
    /// [`Plugin::enter_on_main_thread`](crate::plugin::Plugin::enter_on_main_thread)`(&mut processor)`, or run the audio callback on
    /// another thread.
    MainThread,
    /// The library is not a VST 3 module this binding can use (no entry or exit hook, no `GetPluginFactory`). It ends
    /// `Module::open` before any factory exists, so there is no plugin version to name.
    Incompatible,
    /// No such id or index: the class, bus, parameter, unit or program named does not exist.
    NotFound,
    /// The plugin does not offer the extension or interface the call needs (`kNotImplemented`, `kNoInterface`,
    /// an interface it lacks).
    Unsupported,
    /// The plugin broke the ABI or the spec: a `tresult` outside the set, a count below zero, a value out
    /// of its range, a null pointer or object where one is required (also an interface it offers with a call
    /// missing), text that is not text. Never `NotFound`, `Refused` or `Unsupported`.
    Malformed,
    /// The plugin answered `kNotInitialized`: the call is out of its state.
    WrongState,
    /// The plugin answered `kOutOfMemory`.
    OutOfMemory,
    /// A callback of the app, or of a stream the app gave, panicked.
    Panicked,
    /// An I/O error: loading a library, or a stream the app gave.
    Io,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Refused => "refused",
            Self::Gone => "gone",
            Self::Busy => "busy",
            Self::NotProcessing => "not processing",
            Self::AlreadyProcessing => "already processing",
            Self::InvalidInput => "invalid input",
            Self::MainThread => "main thread",
            Self::Incompatible => "incompatible",
            Self::NotFound => "not found",
            Self::Unsupported => "unsupported",
            Self::Malformed => "malformed",
            Self::WrongState => "wrong state",
            Self::OutOfMemory => "out of memory",
            Self::Panicked => "panicked",
            Self::Io => "i/o error",
        })
    }
}

/// A call the binding or the plugin refused.
///
/// An error is a [`kind`](Error::kind) (what to do about it), a [`reason`](Error::reason) (the whole text
/// `Display` prints, `"<call>: <what happened>"`, for example `"show the editor: the plugin refused"`), the
/// plugin's raw [`tresult`](Error::tresult) when a call answered one and, when there is one, a
/// [`source`](std::error::Error::source). See the crate-level error table for how to read the kinds.
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    call: Call,
    what: &'static str,
    /// `"{call}: {what}"`, built when first read: an error made on the audio thread allocates nothing.
    reason: OnceLock<Box<str>>,
    tresult: Option<i32>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    /// An error of `call`, whose reason is `"{call}: {what}"`: the call is a required argument, so a reason
    /// without it cannot be written.
    pub(crate) fn new(call: Call, kind: ErrorKind, what: &'static str) -> Self {
        Self {
            kind,
            call,
            what,
            reason: OnceLock::new(),
            tresult: None,
            source: None,
        }
    }

    pub(crate) fn with_source(
        call: Call,
        kind: ErrorKind,
        what: &'static str,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: Some(Box::new(source)),
            ..Self::new(call, kind, what)
        }
    }

    pub(crate) fn malformed(call: Call, what: &'static str) -> Self {
        Self::new(call, ErrorKind::Malformed, what)
    }

    /// The same error for `call`.
    pub(crate) fn in_call(mut self, call: Call) -> Self {
        self.call = call;
        self.reason = OnceLock::new();
        self
    }

    pub(crate) fn with_tresult(mut self, tresult: i32) -> Self {
        self.tresult = Some(tresult);
        self
    }

    /// The sort of failure.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The text that says which call failed and what went wrong, `"<call>: <what happened>"`: all of what
    /// `Display` prints.
    #[must_use]
    pub fn reason(&self) -> &str {
        self.reason
            .get_or_init(|| format!("{}: {}", self.call, self.what).into_boxed_str())
    }

    /// The raw `tresult` the plugin answered, for diagnosis, when the error is a plugin's answer. The value
    /// is the platform's own: `kResultFalse` is 1 everywhere, the others differ between Windows and the rest.
    #[must_use]
    pub fn tresult(&self) -> Option<i32> {
        self.tresult
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.call, self.what)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn StdError + 'static))
    }
}

/// A call that consumed a [`Plugin`] and failed: the plugin, in the state it was in before the call, and why.
///
/// [`configure`](Plugin::configure) and [`close`](Plugin::close) give back the state they were called on,
/// [`activate`](Plugin::activate) gives back [`SetUp`](crate::plugin::SetUp) and [`deactivate`](Plugin::deactivate) gives back
/// [`Active`](crate::plugin::Active). [`close`](Plugin::close) never waits, so while another thread holds the plugin's
/// [`AudioThread`](crate::plugin::AudioThread) (or this one forgot it) it fails with [`ErrorKind::Busy`]:
/// retry later.
///
/// `Display` prints the fixed text of the call ("the plugin was not configured", "... activated",
/// "... deactivated", "... closed") and the [source](StdError::source) is the [`Error`], so a printed chain
/// shows the cause once. It holds a [`Plugin`], so it is `!Send`; `From<Failed<S>> for Error` drops the plugin
/// and keeps the cause, which is `Send + Sync`.
pub struct Failed<S: State> {
    pub(crate) plugin: Plugin<S>,
    pub(crate) error: Error,
    pub(crate) text: &'static str,
}

impl<S: State> Failed<S> {
    /// The plugin, in the state it was in before the call.
    #[must_use]
    pub fn into_inner(self) -> Plugin<S> {
        self.plugin
    }

    /// The plugin and the error.
    #[must_use]
    pub fn into_parts(self) -> (Plugin<S>, Error) {
        (self.plugin, self.error)
    }

    /// What went wrong.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

impl<S: State> fmt::Debug for Failed<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Failed")
            .field("plugin", &self.plugin)
            .field("error", &self.error)
            .finish()
    }
}

impl<S: State> From<Failed<S>> for Error {
    fn from(failed: Failed<S>) -> Self {
        failed.error
    }
}

impl<S: State> fmt::Display for Failed<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text)
    }
}

impl<S: State> StdError for Failed<S> {
    // The cause is reported once, here: `Display` is the fixed text.
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_is_the_call_a_colon_and_what_happened_and_display_prints_it() {
        let error = Error::new(Call::ViewCreate, ErrorKind::Refused, "the plugin refused");
        assert_eq!(
            error.reason(),
            "create the editor's view: the plugin refused"
        );
        assert_eq!(error.to_string(), error.reason());
        // Naming another call rewrites the reason, even after it was read.
        let renamed = error.in_call(Call::ViewAttach);
        assert_eq!(
            renamed.reason(),
            "attach the editor's view: the plugin refused"
        );
    }
}

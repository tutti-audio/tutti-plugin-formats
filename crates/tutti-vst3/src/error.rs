//! The crate's error: which operation was refused, and why.
//!
//! [`Error`] carries an [`Operation`] (which VST 3 call or group of calls), an [`ErrorKind`] (what sort of
//! failure: match on it to decide what to do), a fixed reason, the plugin's raw `tresult` when a call
//! answered one and, when there is one, a source. `Display` is `"{operation}: {reason}"` and omits the
//! source; walk [`source()`](std::error::Error::source) to print the cause (the loader's error for a library
//! that would not load, an `io::Error` from a stream, a `Utf8Error`).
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
//! A call that consumes a plugin and fails gives it back in [`ConfigureError`], [`ActivateError`] or
//! [`DeactivateError`]. They hold a plugin, so they are `!Send`; `into_error` drops the plugin and keeps the
//! `Send + Sync` [`Error`]. Each of these three reports the cause once: its `Display` is the inner error's, and
//! its `source` is the inner error's source, so a printed chain does not repeat the text. [`CloseError`] says
//! "the plugin was not closed" and has the cause as its `source`.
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

use crate::plugin::{Active, Plugin, SetUp, State};

/// The VST 3 call, or the group of calls, an [`Error`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Operation {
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
    /// Reading the process-context requirements.
    ContextRequirements,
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
    /// Asking the view which parameter is at a point (`findParameter`).
    ViewFindParameter,
    /// Reading a bundle's `moduleinfo.json`.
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

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open the module",
            Self::CreateHost => "create the host",
            Self::FactoryInfo => "read the factory's information",
            Self::ClassInfo => "read a class",
            Self::CreatePlugin => "create the plugin",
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
            Self::ContextRequirements => "read the process-context requirements",
            Self::ParamsInfo => "read a parameter",
            Self::ParamsValue => "read a parameter's value",
            Self::ParamsSetValue => "set a parameter's value",
            Self::ParamsValueToText => "show a parameter's value as text",
            Self::ParamsTextToValue => "read a parameter's value from text",
            Self::ParamsConvert => "convert a parameter's value",
            Self::ParamsEdit => "edit a parameter from the host",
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
            Self::ViewFindParameter => "find the parameter at a point",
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
    /// The plugin declined (`kResultFalse`, `kInternalError`, `kInvalidArgument`, or an answer the call
    /// does not allow).
    Refused,
    /// The thing the call needs has ended: a [`Processor`](crate::plugin::Processor) whose plugin was
    /// deactivated.
    Gone,
    /// The audio-thread role, or a resource the call needs, is held.
    Busy,
    /// The call needs `start_processing` first.
    NotProcessing,
    /// The plugin is processing already.
    AlreadyProcessing,
    /// The caller's argument is not valid, and the plugin was not called.
    InvalidInput,
    /// The module or the plugin is not one this binding can use; the error may carry the plugin's version.
    Incompatible,
    /// The class, bus or parameter named does not exist.
    NotFound,
    /// The plugin does not do this: `kNotImplemented` of a call that is not optional, an interface it lacks.
    Unsupported,
    /// The plugin broke the ABI or the spec: a `tresult` outside the set, a count below zero, a value out
    /// of its range, a pointer that cannot be, text that is not text.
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

/// An operation the binding or the plugin refused.
///
/// See the crate-level error table for how to read it.
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    operation: Operation,
    kind: ErrorKind,
    reason: &'static str,
    tresult: Option<i32>,
    plugin_version: Option<String>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    pub(crate) fn new(operation: Operation, kind: ErrorKind, reason: &'static str) -> Self {
        Self {
            operation,
            kind,
            reason,
            tresult: None,
            plugin_version: None,
            source: None,
        }
    }

    pub(crate) fn with_source(
        operation: Operation,
        kind: ErrorKind,
        reason: &'static str,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: Some(Box::new(source)),
            ..Self::new(operation, kind, reason)
        }
    }

    pub(crate) fn malformed(operation: Operation, reason: &'static str) -> Self {
        Self::new(operation, ErrorKind::Malformed, reason)
    }

    pub(crate) fn with_tresult(mut self, tresult: i32) -> Self {
        self.tresult = Some(tresult);
        self
    }

    #[allow(
        dead_code,
        reason = "the compatibility check reports the plugin's version"
    )]
    pub(crate) fn with_plugin_version(mut self, version: Option<String>) -> Self {
        self.plugin_version = version.filter(|v| !v.is_empty());
        self
    }

    /// The call the error is about.
    #[must_use]
    pub fn operation(&self) -> Operation {
        self.operation
    }

    /// The sort of failure.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The fixed text that says what went wrong: what `Display` prints after the operation.
    #[must_use]
    pub fn reason(&self) -> &'static str {
        self.reason
    }

    /// The raw `tresult` the plugin answered, for diagnosis, when the error is a plugin's answer. The value
    /// is the platform's own: `kResultFalse` is 1 everywhere, the others differ between Windows and the rest.
    #[must_use]
    pub fn tresult(&self) -> Option<i32> {
        self.tresult
    }

    /// The version the plugin's class reported (`PClassInfo2::sdkVersion`), reserved for an
    /// [`Incompatible`](ErrorKind::Incompatible) error that names it. No call of this binding fills it yet: it is
    /// always `None`.
    #[must_use]
    pub fn plugin_version(&self) -> Option<&str> {
        self.plugin_version.as_deref()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.operation, self.reason)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn StdError + 'static))
    }
}

macro_rules! move_error {
    ($(#[$doc:meta])* $name:ident<$($gen:ident: $bound:path)?>, $state:ty, $text:literal) => {
        $(#[$doc])*
        pub struct $name$(<$gen: $bound>)? {
            pub(crate) plugin: Plugin<$state>,
            pub(crate) error: Error,
        }

        impl$(<$gen: $bound>)? fmt::Debug for $name$(<$gen>)? {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name))
                    .field("plugin", &self.plugin)
                    .field("error", &self.error)
                    .finish()
            }
        }

        impl$(<$gen: $bound>)? $name$(<$gen>)? {
            /// The plugin, in the state it was in before the call.
            #[must_use]
            pub fn into_inner(self) -> Plugin<$state> {
                self.plugin
            }

            /// The plugin and the error.
            #[must_use]
            pub fn into_parts(self) -> (Plugin<$state>, Error) {
                (self.plugin, self.error)
            }

            /// Drops the plugin and keeps the error, which is `Send + Sync`.
            #[must_use]
            pub fn into_error(self) -> Error {
                self.error
            }

            /// What went wrong.
            #[must_use]
            pub fn error(&self) -> &Error {
                &self.error
            }
        }

        impl$(<$gen: $bound>)? From<$name$(<$gen>)?> for Error {
            fn from(failed: $name$(<$gen>)?) -> Self {
                failed.into_error()
            }
        }

        impl$(<$gen: $bound>)? fmt::Display for $name$(<$gen>)? {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.error, f)
            }
        }

        impl$(<$gen: $bound>)? StdError for $name$(<$gen>)? {
            // The cause is reported once: `Display` is the inner error's, so the chain continues
            // from the inner error's own source.
            fn source(&self) -> Option<&(dyn StdError + 'static)> {
                StdError::source(&self.error)
            }
        }
    };
}

move_error! {
    /// A failed [`configure`](Plugin::configure): the plugin comes back in the state it was in.
    ConfigureError<S: State>, S, "the plugin was not configured"
}

move_error! {
    /// A failed [`activate`](Plugin::activate): the plugin comes back as [`SetUp`].
    ActivateError<>, SetUp, "the plugin was not activated"
}

move_error! {
    /// A failed [`deactivate`](Plugin::deactivate): the plugin comes back as [`Active`]. Only
    /// [`ErrorKind::Busy`] ends here; a plugin that refuses `setActive(false)` is returned beside the
    /// refusal, as a success.
    DeactivateError<>, Active, "the plugin was not deactivated"
}

/// A close that did not happen: the plugin, and why.
///
/// [`Plugin::close`] consumes the plugin and never waits, so while another thread holds its
/// [`AudioThread`](crate::plugin::AudioThread) (or this one does) it gives the plugin back here: retry later.
/// The cause is an [`ErrorKind::Busy`] error with [`Operation::Close`].
///
/// `Display` says what did not happen and the cause is the [source](StdError::source). It holds a
/// [`Plugin`], so it is `!Send`: [`into_error`](Self::into_error) drops the plugin and keeps the cause, an
/// [`Error`], which is `Send + Sync`.
pub struct CloseError<S: State> {
    pub(crate) plugin: Plugin<S>,
    pub(crate) error: Error,
}

impl<S: State> fmt::Debug for CloseError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloseError")
            .field("plugin", &self.plugin)
            .field("error", &self.error)
            .finish()
    }
}

impl<S: State> CloseError<S> {
    /// The plugin, still open.
    #[must_use]
    pub fn into_inner(self) -> Plugin<S> {
        self.plugin
    }

    /// The plugin and the cause.
    #[must_use]
    pub fn into_parts(self) -> (Plugin<S>, Error) {
        (self.plugin, self.error)
    }

    /// The cause, dropping the plugin.
    #[must_use]
    pub fn into_error(self) -> Error {
        self.error
    }

    /// The cause.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

/// Drops the plugin and keeps the cause, as [`CloseError::into_error`]; use [`CloseError::into_parts`] to
/// keep the plugin. It makes `?` work in a function that returns [`Error`].
impl<S: State> From<CloseError<S>> for Error {
    fn from(failed: CloseError<S>) -> Self {
        failed.into_error()
    }
}

impl<S: State> fmt::Display for CloseError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the plugin was not closed")
    }
}

impl<S: State> StdError for CloseError<S> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

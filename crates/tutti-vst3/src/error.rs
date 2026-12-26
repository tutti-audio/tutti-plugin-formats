use std::error::Error as StdError;
use std::fmt;
use std::path::Path;
use std::sync::OnceLock;

use crate::plugin::{Plugin, State};

/// The VST 3 call, or the group of calls, an [`Error`] is about. Its `Display` is the start of the
/// error's reason: every error says which call failed, so one that passes through `?` still names
/// it.
///
/// A variant is named for what it does, verb first for an action on the plugin (`Activate`,
/// `SetIoMode`, `ActivateBus`) and by its subject first for a group of reads or writes of one thing
/// (`ViewCreate`, `StateSave`, `ParamsInfo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Call {
    /// Opening a module (`ModuleEntry`, `bundleEntry`, `InitDll`, `GetPluginFactory`).
    Open,
    /// Building a [`Host`](crate::Host).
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
    KeepUntilDestroyed,
    /// `setupProcessing` (and `canProcessSampleSize`).
    SetupProcessing,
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
    /// Converting between normalized and plain values (`normalizedParamToPlain`,
    /// `plainParamToNormalized`).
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
    /// Reading a preset file.
    PresetRead,
    /// Writing a preset file.
    PresetWrite,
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
    /// Running an item of a context menu (`executeMenuItem`).
    MenuRun,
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
    /// Reading a program list or a program (`getProgramListCount`, `getProgramListInfo`,
    /// `getProgramName`, `getProgramInfo`, `getProgramPitchName`).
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
    /// Loading the data of a program or a unit (`setProgramData`, `setUnitData`,
    /// `setUnitProgramData`).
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
            Self::KeepUntilDestroyed => "keep a value until destroyed",
            Self::SetupProcessing => "set up processing",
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
            Self::PresetRead => "read a preset",
            Self::PresetWrite => "write a preset",
            Self::Message => "build a message",
            Self::SendMessage => "send a message",
            Self::Compatibility => "read the compatibility information",
            Self::ViewCreate => "create the editor's view",
            Self::ViewAttach => "attach the editor's view",
            Self::ViewSize => "read the view's size",
            Self::ViewSetSize => "set the view's size",
            Self::ViewAdjustSize => "fit a size to the view's constraints",
            Self::MenuRun => "run a context menu item",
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

/// What sort of failure an [`Error`] is. Match on it to decide what to do.
///
/// # `Refused` or `Malformed`
///
/// A `Refused` plugin is working and said no. A `Malformed` one answered something the VST 3
/// headers say it must never answer. A host retries or reports the first. It may stop using a
/// plugin after the second.
///
/// A walk over a list (classes, buses, parameters, units, programs, note expressions, mappings)
/// shows the same split. One *item* that breaks a rule is that item's `Err`, and the walk goes on.
/// So `filter_map(Result::ok)` keeps the readable items, where `?` in a loop stops at the first bad
/// one. A *count* that breaks a rule (below zero, or over the binding's bound) fails the call that
/// starts the walk, or is the walk's only item.
///
/// # Who is at fault
///
/// - [`Refused`](Self::Refused), [`Unsupported`](Self::Unsupported),
///   [`WrongState`](Self::WrongState) and [`OutOfMemory`](Self::OutOfMemory): the plugin *declined*
///   (a legal answer: `kResultFalse`, `kInternalError`, `kInvalidArgument`, `kNotImplemented`,
///   `kNotInitialized`, `kOutOfMemory`).
/// - [`Malformed`](Self::Malformed): the plugin *broke* the ABI or the spec (a `tresult` outside
///   the set, a count below zero, a value out of its range, text that is not text).
/// - [`InvalidInput`](Self::InvalidInput), [`Busy`](Self::Busy) and [`Gone`](Self::Gone): the
///   *caller* called it wrong or at the wrong time.
/// - [`Incompatible`](Self::Incompatible), [`NotFound`](Self::NotFound),
///   [`Panicked`](Self::Panicked) and [`Io`](Self::Io): the module, the class, a callback or a
///   stream.
///
/// # Examples
///
/// Telling a caller's mistake from a plugin's:
///
/// ```
/// use tutti_vst3::{ErrorKind, Host};
/// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
///
/// // A host must have a name. No plugin is involved.
/// let error = Host::new(main, "").unwrap_err();
/// match error.kind() {
///     ErrorKind::InvalidInput => {}              // fix the call
///     ErrorKind::Refused => unreachable!(),      // retry, or tell the user
///     ErrorKind::Malformed => unreachable!(),    // stop using the plugin
///     _ => unreachable!(),
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ErrorKind {
    /// The plugin declined: it answered false to a well-formed request.
    ///
    /// That is `kResultFalse`, `kInternalError`, `kInvalidArgument`, or an answer the call does not
    /// allow. Where the header makes false the normal "none" (no parameter under a point), the
    /// method says so.
    ///
    /// *What to do:* retry, or tell the user. Returned by `Module::open` (the entry hook said
    /// `false`), `create_plugin` (`initialize`), `setup_processing`, `activate`,
    /// `start_processing`, `process` and the extension calls.
    Refused,
    /// The thing the call needs has ended.
    ///
    /// Either a [`Processor`](crate::Processor) whose plugin was deactivated, or no context menu
    /// waits for a choice any more.
    ///
    /// *What to do:* stop calling it, or drop the choice. Returned by `Processor::enter` and
    /// [`Plugin::run_menu_item`](Plugin::run_menu_item).
    Gone,
    /// The audio-thread role, or a resource the call needs, is in use.
    ///
    /// The *audio-thread role* is the right to process blocks, which one thread has at a time. If
    /// another thread has it, the state passes and you can retry later. If an `AudioThread` was
    /// forgotten (`mem::forget`), it never ends: fix the code that forgot it.
    ///
    /// Returned by `deactivate`, `close`, `Processor::enter` and `Plugin::enter_on_main_thread`.
    Busy,
    /// The caller's argument is not valid, and the plugin was not called.
    ///
    /// Examples are an empty or over-long host name, a directory that names no bundle binary, an id
    /// VST 3 reserves, a text with a NUL, a capacity the memory cannot hold, and buffers that do
    /// not match the plugin's buses. Events or changes the plugin cannot be given count too, as
    /// does a call out of its place (a second view, a controller blob for a plugin with no edit
    /// controller, a `Processor` of another plugin passed to `enter_on_main_thread`).
    ///
    /// *What to do:* fix the call. Returned by `Host::new`, `Module::open` (only for the naming of
    /// a bundle's binary), `activate`, `process`, the extension setters and `state`.
    InvalidInput,
    /// The call was made on a thread it may not be made on.
    ///
    /// [`Processor::enter`](crate::Processor::enter) returns it on the plugin's own main thread.
    /// This is a setup error, not one that passes. Take the role on that thread with
    /// [`Plugin::enter_on_main_thread`](Plugin::enter_on_main_thread)`(&mut processor)`, or run the
    /// audio callback on another thread.
    WrongThread,
    /// The library is not a VST 3 module this binding can use.
    ///
    /// It has no entry or exit hook, or no `GetPluginFactory`. `Module::open` ends before any
    /// factory exists, so there is no plugin version to name.
    ///
    /// *What to do:* skip the file.
    Incompatible,
    /// No such id or index: the class, bus, parameter, unit or program named does not exist.
    ///
    /// *What to do:* skip it. Returned by `create_plugin`, `Factory::class_info` and the controller
    /// and unit lookups.
    NotFound,
    /// The plugin does not offer what the call needs.
    ///
    /// It answered `kNotImplemented` or `kNoInterface`, or lacks the interface. An editor on a
    /// window system this binding does not host (Wayland) is reported the same way.
    ///
    /// *What to do:* do without. Returned by `setup_processing` (a sample type the plugin cannot
    /// process), `create_plugin`, the editor calls and the controller calls.
    Unsupported,
    /// The plugin broke the ABI or the spec.
    ///
    /// It answered a `tresult` outside the set, a count below zero or a value out of its range. Or
    /// it gave a null pointer where one is required (also an interface it offers with a call
    /// missing), or text that is not text. A file that does not follow its format is `Malformed`
    /// too. It is never `NotFound`, `Refused` or `Unsupported`.
    ///
    /// *What to do:* quarantine the plugin. Returned by class, bus and parameter reads,
    /// `create_plugin`, `Module::open` (a null factory) and the extension calls.
    Malformed,
    /// The plugin answered `kNotInitialized`: by its own account the call is out of its state.
    ///
    /// The binding's types make its own calls out of order impossible to write.
    ///
    /// *What to do:* retry, or tell the user.
    WrongState,
    /// The plugin answered `kOutOfMemory`.
    ///
    /// *What to do:* retry, or tell the user.
    OutOfMemory,
    /// A callback of the app, or of a stream the app gave, panicked.
    ///
    /// *What to do:* fix that code. Returned by the state, compatibility and unit-data calls.
    Panicked,
    /// An I/O error.
    ///
    /// The library path cannot be resolved or the library cannot be loaded (the source is the
    /// loader's error), or a reader or writer the call was given failed (the source is an
    /// `io::Error`).
    ///
    /// *What to do:* report it. Returned by `Module::open` and the state, compatibility and
    /// unit-data calls.
    Io,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Refused => "refused",
            Self::Gone => "gone",
            Self::Busy => "busy",
            Self::InvalidInput => "invalid input",
            Self::WrongThread => "wrong thread",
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

/// Why a call of this crate failed.
///
/// Every fallible call returns it. It has four parts:
///
/// - [`kind`](Error::kind): what sort of failure, which is what a host acts on.
/// - [`reason`](Error::reason): the whole text `Display` prints, such as
///   `"show the editor: the plugin refused"`. It names the call, so an error that passed through
///   `?` still says which one failed. It is text for people.
/// - [`tresult`](Error::tresult): the plugin's raw result code, when a call answered one.
/// - [`source`](std::error::Error::source): the cause, when there is one. The reason does not
///   include it, so walk `source()` to print it.
///
/// # Examples
///
/// The reason names the call that failed:
///
/// ```
/// use tutti_vst3::{ErrorKind, Host};
/// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
///
/// let error = Host::new(main, "").unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::InvalidInput);
/// assert!(error.reason().starts_with("create the host: "));
/// // The plugin was not asked, so there is no result code.
/// assert_eq!(error.tresult(), None);
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    call: Call,
    what: &'static str,
    /// `"{call}: {what}"`, built when first read: an error made on the audio thread allocates
    /// nothing.
    reason: OnceLock<Box<str>>,
    tresult: Option<i32>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    /// An error of `call`, whose reason is `"{call}: {what}"`: the call is a required argument, so
    /// a reason without it cannot be written.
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

    /// Returns what sort of failure this is.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The error with `path`, the file the call was about, after its reason.
    pub(crate) fn naming(mut self, path: &Path) -> Self {
        let reason = format!("{self} ({})", path.display());
        self.reason = OnceLock::from(reason.into_boxed_str());
        self
    }

    /// Returns which call failed and what went wrong, as `"<call>: <what happened>"`.
    ///
    /// It is all of what `Display` prints. An error of [`Module::open`](crate::Module::open) ends
    /// with the path it was given: `"<call>: <what happened> (<path>)"`. See [`Error`] for an
    /// example.
    #[must_use]
    pub fn reason(&self) -> &str {
        self.reason
            .get_or_init(|| format!("{}: {}", self.call, self.what).into_boxed_str())
    }

    /// Returns the raw `tresult` the plugin answered, when the error is a plugin's answer.
    ///
    /// It is for diagnosis. The value is the platform's own: `kResultFalse` is 1 everywhere, and
    /// the others differ between Windows and the rest.
    #[must_use]
    pub fn tresult(&self) -> Option<i32> {
        self.tresult
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.reason.get() {
            Some(reason) => f.write_str(reason),
            None => write!(f, "{}: {}", self.call, self.what),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn StdError + 'static))
    }
}

/// A call that took a [`Plugin`] by value and failed: the plugin, and why.
///
/// The plugin comes back in the state it was in before the call, so nothing is lost.
/// [`setup_processing`](Plugin::setup_processing) and [`close`](Plugin::close) give back the state
/// they were called on. [`activate`](Plugin::activate) gives back [`SetUp`](crate::SetUp), and
/// [`deactivate`](Plugin::deactivate) gives back [`Active`](crate::Active).
///
/// [`close`](Plugin::close) never waits. While another thread has the plugin's
/// [`AudioThread`](crate::AudioThread) (or this one forgot it), it fails with [`ErrorKind::Busy`]:
/// retry later.
///
/// `Display` prints a fixed text for the call ("the plugin was not configured", "... activated",
/// "... deactivated", "... closed"). The [source](StdError::source) is the [`Error`], so a printed
/// chain shows the cause once.
///
/// # Using `?`
///
/// A `Failed` contains a [`Plugin`], so it is `!Send`. Converting it into an [`Error`] drops the
/// plugin and keeps the cause, which is `Send + Sync`. What to write depends on what your function
/// returns:
///
/// - For [`Error`], write `plugin.activate(..)?`.
/// - For `Box<dyn std::error::Error>`, `?` works on the `Failed` itself.
/// - For `anyhow::Result` or `Box<dyn Error + Send + Sync>`, write `.map_err(Error::from)?`. A
///   plain `?` cannot convert a `!Send` error, and the compiler's message is long. `?` makes one
///   conversion only, so it cannot go through [`Error`] on its own.
///
/// To keep the plugin, take it with [`into_inner`](Failed::into_inner) or
/// [`into_parts`](Failed::into_parts) first.
///
/// # Examples
///
/// Retrying a refused activation with smaller lists:
///
/// ```
/// # use tutti_vst3::{ErrorKind, Failed};
/// # use tutti_vst3::{BlockCapacity, ChangeCapacity};
/// # use tutti_vst3::{Active, Plugin, Processor, SetUp};
/// fn activate(mut plugin: Plugin<SetUp>) -> Option<(Plugin<Active>, Processor)> {
///     for queues in [128, 32, 8] {
///         let mut lists = BlockCapacity::default();
///         lists.changes = ChangeCapacity::new(queues, 16);
///         match plugin.activate(lists, lists) {
///             Ok(active) => return Some(active),
///             // The plugin comes back, ready for another try.
///             Err(failed) if failed.error().kind() == ErrorKind::Refused => {
///                 plugin = failed.into_inner();
///             }
///             Err(_) => return None,
///         }
///     }
///     None
/// }
/// # let _: fn(Plugin<SetUp>) -> Option<(Plugin<Active>, Processor)> = activate;
/// # fn _unused(_: Failed<SetUp>) {}
/// ```
pub struct Failed<S: State> {
    pub(crate) plugin: Plugin<S>,
    pub(crate) error: Error,
    pub(crate) text: &'static str,
}

impl<S: State> Failed<S> {
    /// Returns the plugin, in the state it was in before the call, and drops the error.
    ///
    /// See [`Failed`] for an example.
    #[must_use]
    pub fn into_inner(self) -> Plugin<S> {
        self.plugin
    }

    /// Returns the plugin and the error.
    ///
    /// See [`Failed`] for an example.
    #[must_use]
    pub fn into_parts(self) -> (Plugin<S>, Error) {
        (self.plugin, self.error)
    }

    /// Returns what went wrong. See [`Failed`] for an example.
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

//! The crate's error: which operation was refused, and why.
//!
//! [`Error`] carries an [`Operation`] (which CLAP call), an [`ErrorKind`] (what sort of failure: match on it to
//! decide what to do) and, when there is one, a source. `Display` is `"{operation}: {reason}"` and omits the
//! source; walk [`source()`](std::error::Error::source) to print the cause (the loader's error for a library
//! that would not load, an `io::Error` from a state stream, a `Utf8Error`, an
//! [`IncompatibleVersion`]). The table of which operation gives which kind is in the
//! [crate docs](crate#errors); each fallible function's `# Errors` is exact.
//!
//! A call that consumes a plugin and fails gives it back in [`ActivateError`], [`DeactivateError`] or
//! [`CloseError`]. They hold a plugin, so they are `!Send`; `into_error` drops the plugin and keeps the
//! `Send + Sync` [`Error`].
//!
//! ```
//! use std::error::Error as _;
//! use tutti_clap::entry::Entry;
//! use tutti_clap::{ErrorKind, Operation};
//!
//! let error = Entry::open("/no/such/library.clap").unwrap_err();
//! assert_eq!((error.operation(), error.kind()), (Operation::Open, ErrorKind::Io));
//! // `Display` says what was refused; the cause is the source.
//! assert!(error.to_string().starts_with("open the library: "));
//! assert!(error.source().is_some());
//! ```

use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;

use crate::plugin::{Active, Inactive, Plugin, State};
use crate::version::Version;

/// The CLAP operation an [`Error`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Operation {
    /// [`Entry::open`](crate::entry::Entry::open): loading a library and `clap_plugin_entry::init`.
    Open,
    /// Making a [`Host`](crate::host::Host).
    CreateHost,
    /// Reading a plugin's descriptor.
    Descriptor,
    /// Creating a plugin: the factory's `create_plugin` and the plugin's `init`.
    CreatePlugin,
    /// `clap_plugin::activate`.
    Activate,
    /// `clap_plugin::deactivate`.
    Deactivate,
    /// Taking the audio-thread role: [`Processor::enter`](crate::plugin::Processor::enter).
    Enter,
    /// `clap_plugin::start_processing`.
    StartProcessing,
    /// `clap_plugin::stop_processing`.
    StopProcessing,
    /// `clap_plugin::process`.
    Process,
    /// Closing a plugin: [`Plugin::close`].
    Close,
    /// `clap_plugin_audio_ports_activation::set_active`.
    AudioPortsActivationSetActive,
    /// `clap_plugin_audio_ports_config::select`.
    AudioPortsConfigSelect,
    /// `clap_plugin_configurable_audio_ports::apply_configuration`.
    ConfigurableAudioPortsApply,
    /// `clap_plugin_configurable_audio_ports::can_apply_configuration`.
    ConfigurableAudioPortsCanApply,
    /// `clap_plugin_surround::get_channel_map`.
    SurroundChannelMap,
    /// `clap_plugin_surround::is_channel_mask_supported`.
    SurroundMaskSupported,
    /// `clap_plugin_ambisonic::is_config_supported`.
    AmbisonicConfigSupported,
    /// `clap_plugin_params::flush`.
    ParamsFlush,
    /// `clap_plugin_params::text_to_value`.
    ParamsTextToValue,
    /// `clap_plugin_params::get_info`.
    ParamsInfo,
    /// `clap_plugin_note_name::get`.
    NoteNameGet,
    /// `clap_plugin_remote_controls::get`.
    RemoteControlsGet,
    /// `clap_plugin_audio_ports::get`.
    AudioPortsGet,
    /// `clap_plugin_note_ports::get`.
    NotePortsGet,
    /// `clap_plugin_audio_ports_config::get`.
    AudioPortsConfigGet,
    /// `clap_plugin_audio_ports_config_info::get`.
    AudioPortsConfigInfoGet,
    /// [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info), and the track info
    /// [`create_plugin`](crate::factory::plugin_factory::PluginFactory::create_plugin) is given.
    TrackInfo,
    /// `clap_plugin_state::save`.
    StateSave,
    /// `clap_plugin_state::load`.
    StateLoad,
    /// `clap_plugin_state_context::save`.
    StateContextSave,
    /// `clap_plugin_state_context::load`.
    StateContextLoad,
    /// `clap_plugin_render::set`.
    RenderSet,
    /// `clap_plugin_preset_load::from_location`.
    PresetLoadFromLocation,
    /// `clap_preset_discovery_factory::create`.
    PresetDiscoveryCreate,
    /// `clap_preset_discovery_provider::init`.
    PresetDiscoveryInit,
    /// `clap_preset_discovery_provider::get_metadata`.
    PresetDiscoveryMetadata,
    /// `clap_plugin_params_origin::get`.
    ParamsOriginGet,
    /// `clap_plugin_param_indication::set_mapping`.
    ParamIndicationSetMapping,
    /// `clap_plugin_param_indication::set_automation`.
    ParamIndicationSetAutomation,
    /// `clap_plugin_gui::is_api_supported`.
    GuiIsApiSupported,
    /// `clap_plugin_gui::create`.
    GuiCreate,
    /// `clap_plugin_gui::can_resize`.
    GuiCanResize,
    /// `clap_plugin_gui::get_resize_hints`.
    GuiResizeHints,
    /// `clap_plugin_gui::adjust_size`.
    GuiAdjustSize,
    /// `clap_plugin_gui::set_size`.
    GuiSetSize,
    /// `clap_plugin_gui::set_parent`.
    GuiSetParent,
    /// `clap_plugin_gui::set_transient`.
    GuiSetTransient,
    /// `clap_plugin_gui::suggest_title`.
    GuiSuggestTitle,
    /// `clap_plugin_gui::set_scale`.
    GuiSetScale,
    /// `clap_plugin_gui::show`.
    GuiShow,
    /// `clap_plugin_gui::hide`.
    GuiHide,
    /// `clap_plugin_context_menu::populate`.
    ContextMenuPopulate,
    /// `clap_plugin_context_menu::perform`.
    ContextMenuPerform,
    /// `clap_plugin_extensible_audio_ports::add_port` (draft).
    #[cfg(feature = "unstable-drafts")]
    ExtensibleAudioPortsAddPort,
    /// `clap_plugin_extensible_audio_ports::remove_port` (draft).
    #[cfg(feature = "unstable-drafts")]
    ExtensibleAudioPortsRemovePort,
    /// `clap_plugin_flush_events::flush` (draft).
    #[cfg(feature = "unstable-drafts")]
    FlushEventsFlush,
    /// `clap_plugin_mini_curve_display::get_axis_name` (draft).
    #[cfg(feature = "unstable-drafts")]
    MiniCurveDisplayAxisName,
    /// Setting the curve hints a plugin may read (draft).
    #[cfg(feature = "unstable-drafts")]
    MiniCurveDisplayHints,
    /// `clap_plugin_project_location::set` (draft).
    #[cfg(feature = "unstable-drafts")]
    ProjectLocationSet,
    /// `clap_plugin_resource_directory::set_directory` (draft).
    #[cfg(feature = "unstable-drafts")]
    ResourceDirectorySet,
    /// `clap_plugin_undo_delta::undo` and `redo` (draft).
    #[cfg(feature = "unstable-drafts")]
    UndoDelta,
    /// `clap_plugin_undo_delta::can_use_delta_format_version` (draft).
    #[cfg(feature = "unstable-drafts")]
    UndoDeltaFormat,
    /// `clap_plugin_undo_context` (draft).
    #[cfg(feature = "unstable-drafts")]
    UndoContext,
    /// `clap_plugin_webview::receive` (draft): the page's message to the plugin.
    #[cfg(feature = "unstable-drafts")]
    WebviewReceive,
    /// Reading a resource of the webview (draft).
    #[cfg(feature = "unstable-drafts")]
    WebviewResource,
    /// Making a [`ScratchPool`](crate::ext::scratch_memory::ScratchPool) (draft).
    #[cfg(feature = "unstable-drafts")]
    ScratchPool,
    /// Reading a trigger's info (draft).
    #[cfg(feature = "unstable-drafts")]
    TriggersInfo,
    /// `clap_plugin_state_converter_factory::create` (draft).
    #[cfg(feature = "unstable-drafts")]
    StateConverterCreate,
    /// `clap_plugin_state_converter::convert_state` (draft).
    #[cfg(feature = "unstable-drafts")]
    StateConverterConvert,
    /// Reading a descriptor of the plugin-state-converter factory (draft).
    #[cfg(feature = "unstable-drafts")]
    StateConverterDescriptor,
    /// Reading a source of the plugin-invalidation factory (draft).
    #[cfg(feature = "unstable-drafts")]
    PluginInvalidationSource,
    /// Making a [`TuningInfo`](crate::ext::tuning::TuningInfo) (draft).
    #[cfg(feature = "unstable-drafts")]
    TuningInfo,
    /// `clap_plugin_resource_directory::get_file_path` (draft).
    #[cfg(feature = "unstable-drafts")]
    ResourceDirectoryFiles,
    /// `clap_plugin_mini_curve_display::render` (draft).
    #[cfg(feature = "unstable-drafts")]
    MiniCurveDisplayRender,
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open the library",
            Self::CreateHost => "create the host",
            Self::Descriptor => "read a descriptor",
            Self::CreatePlugin => "create the plugin",
            Self::Activate => "activate",
            Self::Deactivate => "deactivate",
            Self::Enter => "take the audio-thread role",
            Self::StartProcessing => "start processing",
            Self::StopProcessing => "stop processing",
            Self::Process => "process a block",
            Self::Close => "close the plugin",
            Self::AudioPortsActivationSetActive => "set an audio port active",
            Self::AudioPortsConfigSelect => "select an audio ports configuration",
            Self::ConfigurableAudioPortsApply => "apply an audio ports configuration",
            Self::ConfigurableAudioPortsCanApply => "test an audio ports configuration",
            Self::SurroundChannelMap => "read the surround channel map",
            Self::SurroundMaskSupported => "ask whether a surround channel mask is supported",
            Self::AmbisonicConfigSupported => "ask whether an ambisonic config is supported",
            Self::ParamsFlush => "flush parameters",
            Self::ParamsTextToValue => "convert parameter text",
            Self::ParamsInfo => "read a parameter's info",
            Self::NoteNameGet => "read a note name",
            Self::RemoteControlsGet => "read a remote controls page",
            Self::AudioPortsGet => "read an audio port",
            Self::NotePortsGet => "read a note port",
            Self::AudioPortsConfigGet => "read an audio ports configuration",
            Self::AudioPortsConfigInfoGet => "read an audio port of a configuration",
            Self::TrackInfo => "update track info",
            Self::StateSave => "save the state",
            Self::StateContextSave => "save the state for a context",
            Self::StateLoad => "load the state",
            Self::StateContextLoad => "load the state for a context",
            Self::RenderSet => "set the render mode",
            Self::PresetLoadFromLocation => "load a preset",
            Self::PresetDiscoveryCreate => "create a preset provider",
            Self::PresetDiscoveryInit => "initialize a preset provider",
            Self::PresetDiscoveryMetadata => "read preset metadata",
            Self::ParamsOriginGet => "read a parameter origin",
            Self::ParamIndicationSetMapping => "set a parameter mapping",
            Self::ParamIndicationSetAutomation => "set a parameter automation",
            Self::GuiIsApiSupported => "ask whether the gui supports a window api",
            Self::GuiCreate => "create the gui",
            Self::GuiCanResize => "ask whether the gui resizes",
            Self::GuiResizeHints => "read the gui resize hints",
            Self::GuiAdjustSize => "adjust the gui size",
            Self::GuiSetSize => "set the gui size",
            Self::GuiSetParent => "set the gui parent",
            Self::GuiSetTransient => "set the gui transient",
            Self::GuiSuggestTitle => "suggest the gui title",
            Self::GuiSetScale => "set the gui scale",
            Self::GuiShow => "show the gui",
            Self::GuiHide => "hide the gui",
            Self::ContextMenuPopulate => "populate the context menu",
            Self::ContextMenuPerform => "perform a context menu action",
            #[cfg(feature = "unstable-drafts")]
            Self::ExtensibleAudioPortsAddPort => "add an audio port",
            #[cfg(feature = "unstable-drafts")]
            Self::ExtensibleAudioPortsRemovePort => "remove an audio port",
            #[cfg(feature = "unstable-drafts")]
            Self::FlushEventsFlush => "flush events",
            #[cfg(feature = "unstable-drafts")]
            Self::MiniCurveDisplayAxisName => "read a curve axis name",
            #[cfg(feature = "unstable-drafts")]
            Self::MiniCurveDisplayHints => "set the curve hints",
            #[cfg(feature = "unstable-drafts")]
            Self::ProjectLocationSet => "set the project location",
            #[cfg(feature = "unstable-drafts")]
            Self::ResourceDirectorySet => "set the resource directory",
            #[cfg(feature = "unstable-drafts")]
            Self::UndoDelta => "apply an undo delta",
            #[cfg(feature = "unstable-drafts")]
            Self::UndoDeltaFormat => "ask whether an undo delta format is supported",
            #[cfg(feature = "unstable-drafts")]
            Self::UndoContext => "set the undo context",
            #[cfg(feature = "unstable-drafts")]
            Self::WebviewReceive => "forward a message to the plugin's webview",
            #[cfg(feature = "unstable-drafts")]
            Self::WebviewResource => "read a webview resource",
            #[cfg(feature = "unstable-drafts")]
            Self::TriggersInfo => "read a trigger",
            #[cfg(feature = "unstable-drafts")]
            Self::ScratchPool => "create a scratch pool",
            #[cfg(feature = "unstable-drafts")]
            Self::StateConverterCreate => "create a state converter",
            #[cfg(feature = "unstable-drafts")]
            Self::StateConverterConvert => "convert a state",
            #[cfg(feature = "unstable-drafts")]
            Self::StateConverterDescriptor => "read a state converter descriptor",
            #[cfg(feature = "unstable-drafts")]
            Self::PluginInvalidationSource => "read an invalidation source",
            #[cfg(feature = "unstable-drafts")]
            Self::TuningInfo => "make a tuning info",
            #[cfg(feature = "unstable-drafts")]
            Self::ResourceDirectoryFiles => "read a resource file path",
            #[cfg(feature = "unstable-drafts")]
            Self::MiniCurveDisplayRender => "render the mini curve",
        })
    }
}

/// What kind of failure an [`Error`] is, in the style of [`std::io::ErrorKind`].
///
/// The kinds split by whose fault the failure is, so a host can apply a policy: retry what was
/// [`Refused`](Self::Refused), fix what was [`InvalidInput`](Self::InvalidInput), and quarantine a plugin
/// that is [`Malformed`](Self::Malformed). [`Error`]'s message says which argument or rule it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ErrorKind {
    /// CLAP's `false` or null from a request that was well formed: the plugin or the library declined.
    Refused,
    /// The activation this handle belongs to has ended.
    Gone,
    /// The audio-thread role is held: by another thread (transient) or by an `AudioThread` that was forgotten
    /// (permanent).
    Busy,
    /// The plugin is not processing.
    NotProcessing,
    /// The plugin is already processing.
    AlreadyProcessing,
    /// An argument breaks a rule CLAP or this crate states: out of range, a NUL, a buffer that does not
    /// match the declared ports, an event outside CLAP's range, a call off the main thread.
    InvalidInput,
    /// [`Processor::enter`](crate::plugin::Processor::enter) on the plugin's own main thread. It is a setup
    /// error, not a transient one: take the role on this thread with
    /// [`Plugin::enter_here`](crate::plugin::Plugin::enter_here)`(&mut processor)`, or run the audio callback on
    /// another thread.
    MainThread,
    /// The library is not one this crate can use because of its CLAP version: the entry's or a
    /// descriptor's `clap_version` is not [compatible](crate::version::Version::is_compatible). The error's
    /// [`plugin_version`](Error::plugin_version) is that version.
    Incompatible,
    /// The library has no `clap_entry` symbol.
    NotFound,
    /// The plugin does not have what the call needs and CLAP makes it optional: an extension the call builds
    /// on (the accessors answer `None` for an extension itself).
    Unsupported,
    /// The plugin or library broke CLAP's ABI or a rule of a header: a null function the extension needs, a
    /// string that is not UTF-8, a null field the header makes mandatory, an answer that cannot be (a
    /// count that is not met, a value out of its range, an unknown status code). It is the plugin's fault,
    /// not a refusal: a host may quarantine such a plugin. The cause is the [error's source](StdError::source)
    /// when there is one (a `Utf8Error`).
    Malformed,
    /// A panic was caught: the plugin's, or the `Write` or `Read` a state stream runs (its message is the
    /// error's source).
    Panicked,
    /// A real I/O failure: the library path could not be resolved or the library could not be loaded, or a
    /// state stream's `Write` or `Read` failed. The error's source is the cause: an `io::Error` for a path or
    /// a stream, the loader's own error for a library that would not load.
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
            Self::Panicked => "panicked",
            Self::Io => "i/o error",
        })
    }
}

/// The CLAP version of a library or plugin this crate cannot use: the source of an
/// [`ErrorKind::Incompatible`] error, found with [`Error::plugin_version`].
///
/// # Examples
///
/// ```
/// use tutti_clap::IncompatibleVersion;
/// use tutti_clap::version::Version;
///
/// let draft = Version { major: 0, minor: 9, revision: 0 };
/// let found = IncompatibleVersion::new(draft);
/// assert_eq!(found.found(), draft);
/// assert_eq!(found.to_string(), "CLAP 0.9.0 is not compatible with CLAP 1.2.10");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IncompatibleVersion {
    found: Version,
}

impl IncompatibleVersion {
    /// The incompatible version `found`; the binding's own is [`Version::CURRENT`].
    #[must_use]
    pub const fn new(found: Version) -> Self {
        Self { found }
    }

    /// The version the plugin or library reports.
    #[must_use]
    pub const fn found(self) -> Version {
        self.found
    }
}

impl fmt::Display for IncompatibleVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "CLAP {} is not compatible with CLAP {}",
            self.found,
            Version::CURRENT
        )
    }
}

impl StdError for IncompatibleVersion {}

/// A refused CLAP operation: which one, what kind, and the cause underneath when there is one.
///
/// `Display` is "operation: reason". It is `Send + Sync`, so it goes into an `anyhow::Error` or a
/// `Box<dyn Error + Send + Sync>`.
///
/// # Examples
///
/// ```
/// use tutti_clap::entry::Entry;
/// use tutti_clap::{ErrorKind, Operation};
///
/// let error = Entry::open("/no/such/library.clap").unwrap_err();
/// assert_eq!(error.operation(), Operation::Open);
/// assert_eq!(error.kind(), ErrorKind::Io);
/// assert!(error.reason().is_some());
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    operation: Operation,
    kind: ErrorKind,
    reason: Cow<'static, str>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    pub(crate) fn new(
        operation: Operation,
        kind: ErrorKind,
        reason: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            operation,
            kind,
            reason: reason.into(),
            source: None,
        }
    }

    pub(crate) fn with_source(
        operation: Operation,
        kind: ErrorKind,
        reason: impl Into<Cow<'static, str>>,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self {
            operation,
            kind,
            reason: reason.into(),
            source: Some(Box::new(source)),
        }
    }

    /// A plugin that broke a rule of CLAP's ABI or of a header.
    pub(crate) fn malformed(operation: Operation, reason: &'static str) -> Self {
        Self::new(operation, ErrorKind::Malformed, reason)
    }

    /// The error of a plugin or library whose `clap_version` is not compatible.
    pub(crate) fn incompatible(operation: Operation, reason: &'static str, found: Version) -> Self {
        Self::with_source(
            operation,
            ErrorKind::Incompatible,
            reason,
            IncompatibleVersion::new(found),
        )
    }

    /// The operation that was refused.
    #[must_use]
    pub fn operation(&self) -> Operation {
        self.operation
    }

    /// What kind of failure it was.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The rule that was broken or the call that was declined, as the error's text says it (the part of
    /// `Display` after the operation); `None` when the text is empty. The text is for people: match on
    /// [`kind`](Self::kind) to decide what to do.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        Some(&*self.reason).filter(|text| !text.is_empty())
    }

    /// The CLAP version of the plugin or library, for an [`ErrorKind::Incompatible`] error.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_clap::entry::Entry;
    /// # use tutti_clap::ErrorKind;
    /// let error = Entry::open("/usr/lib/clap/old.clap").unwrap_err();
    /// if error.kind() == ErrorKind::Incompatible {
    ///     println!("the library speaks CLAP {}", error.plugin_version().unwrap());
    /// }
    /// ```
    #[must_use]
    pub fn plugin_version(&self) -> Option<Version> {
        self.source
            .as_deref()?
            .downcast_ref::<IncompatibleVersion>()
            .map(|found| found.found())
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

/// An activation that did not happen: the inactive plugin, and why.
///
/// [`Plugin::activate`] consumes the plugin, so a refusal gives it back here.
///
/// `Display` says what did not happen and the cause is the [source](StdError::source), so a chain printer
/// shows each once. It holds a [`Plugin`], so it is `!Send`: [`into_error`](Self::into_error) drops the
/// plugin and keeps the cause, an [`Error`], which is `Send + Sync`.
#[derive(Debug)]
pub struct ActivateError {
    pub(crate) plugin: Plugin<Inactive>,
    pub(crate) error: Error,
}

impl ActivateError {
    /// The plugin, still inactive.
    #[must_use]
    pub fn into_inner(self) -> Plugin<Inactive> {
        self.plugin
    }

    /// The plugin and the cause.
    #[must_use]
    pub fn into_parts(self) -> (Plugin<Inactive>, Error) {
        (self.plugin, self.error)
    }

    /// The cause, dropping the plugin: an [`Error`] is `Send + Sync`, so this is the form to give `?` in a
    /// function that returns `anyhow::Error` or `Box<dyn Error + Send + Sync>`.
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

/// Drops the plugin and keeps the cause, as [`ActivateError::into_error`]; use [`ActivateError::into_parts`] to
/// keep the plugin. It makes `?` work in a function that returns [`Error`], and from there into `anyhow` or a
/// `Box<dyn Error + Send + Sync>`.
impl From<ActivateError> for Error {
    fn from(failed: ActivateError) -> Self {
        failed.into_error()
    }
}

impl fmt::Display for ActivateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the plugin was not activated")
    }
}

impl StdError for ActivateError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

/// A deactivation that did not happen: the active plugin, and why.
///
/// [`Plugin::deactivate`] consumes the plugin, so a refusal gives it back here.
///
/// `Display` says what did not happen and the cause is the [source](StdError::source), so a chain printer
/// shows each once. It holds a [`Plugin`], so it is `!Send`: [`into_error`](Self::into_error) drops the
/// plugin and keeps the cause, an [`Error`], which is `Send + Sync`.
#[derive(Debug)]
pub struct DeactivateError {
    pub(crate) plugin: Plugin<Active>,
    pub(crate) error: Error,
}

impl DeactivateError {
    /// The plugin, still active.
    #[must_use]
    pub fn into_inner(self) -> Plugin<Active> {
        self.plugin
    }

    /// The plugin and the cause.
    #[must_use]
    pub fn into_parts(self) -> (Plugin<Active>, Error) {
        (self.plugin, self.error)
    }

    /// The cause, dropping the plugin: an [`Error`] is `Send + Sync`, so this is the form to give `?` in a
    /// function that returns `anyhow::Error` or `Box<dyn Error + Send + Sync>`.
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

/// Drops the plugin and keeps the cause, as [`DeactivateError::into_error`]; use [`DeactivateError::into_parts`] to
/// keep the plugin. It makes `?` work in a function that returns [`Error`], and from there into `anyhow` or a
/// `Box<dyn Error + Send + Sync>`.
impl From<DeactivateError> for Error {
    fn from(failed: DeactivateError) -> Self {
        failed.into_error()
    }
}

impl fmt::Display for DeactivateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the plugin was not deactivated")
    }
}

impl StdError for DeactivateError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

/// A close that did not happen: the plugin, and why.
///
/// [`Plugin::close`] consumes the plugin and never waits, so while another thread holds its
/// [`AudioThread`](crate::plugin::AudioThread) (or this one does) or a background job is in flight, it gives
/// the plugin back here: retry later. The cause is an [`ErrorKind::Busy`] error.
///
/// `Display` says what did not happen and the cause is the [source](StdError::source). It holds a
/// [`Plugin`], so it is `!Send`: [`into_error`](Self::into_error) drops the plugin and keeps the
/// cause, an [`Error`], which is `Send + Sync`.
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
/// keep the plugin. It makes `?` work in a function that returns [`Error`], and from there into `anyhow` or a
/// `Box<dyn Error + Send + Sync>`.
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

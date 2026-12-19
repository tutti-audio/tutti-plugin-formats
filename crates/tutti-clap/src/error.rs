//! The crate's error: which operation was refused, and why.

use std::error::Error as StdError;
use std::fmt;

use crate::plugin::{Active, Inactive, Plugin};

/// The CLAP operation an [`Error`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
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
    /// Building an event.
    Event,
    /// `clap_plugin_audio_ports_activation::set_active`.
    AudioPortsActivationSetActive,
    /// `clap_plugin_audio_ports_config::select`.
    AudioPortsConfigSelect,
    /// `clap_plugin_configurable_audio_ports::apply_configuration`.
    ConfigurableAudioPortsApply,
    /// `clap_plugin_surround::get_channel_map`.
    SurroundChannelMap,
    /// `clap_plugin_params::flush`.
    ParamsFlush,
    /// `clap_plugin_params::text_to_value`.
    ParamsTextToValue,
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
    /// `clap_plugin_invalidation_factory::refresh` (draft).
    #[cfg(feature = "unstable-drafts")]
    PluginInvalidationRefresh,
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
            Self::Open => "open",
            Self::CreateHost => "create host",
            Self::Descriptor => "read descriptor",
            Self::CreatePlugin => "create plugin",
            Self::Activate => "activate",
            Self::Deactivate => "deactivate",
            Self::Enter => "enter",
            Self::StartProcessing => "start processing",
            Self::StopProcessing => "stop processing",
            Self::Process => "process",
            Self::Event => "event",
            Self::AudioPortsActivationSetActive => "set audio port active",
            Self::AudioPortsConfigSelect => "select audio ports config",
            Self::ConfigurableAudioPortsApply => "apply audio ports configuration",
            Self::SurroundChannelMap => "get surround channel map",
            Self::ParamsFlush => "flush params",
            Self::ParamsTextToValue => "read parameter text",
            Self::TrackInfo => "track info",
            Self::StateSave => "save state",
            Self::StateContextSave => "save state for a context",
            Self::StateLoad => "load state",
            Self::StateContextLoad => "load state for a context",
            Self::RenderSet => "set render mode",
            Self::PresetLoadFromLocation => "load preset",
            Self::PresetDiscoveryCreate => "create preset provider",
            Self::PresetDiscoveryInit => "initialize preset provider",
            Self::PresetDiscoveryMetadata => "read preset metadata",
            Self::ParamsOriginGet => "get parameter origin",
            Self::ParamIndicationSetMapping => "set parameter mapping",
            Self::ParamIndicationSetAutomation => "set parameter automation",
            Self::GuiCreate => "create gui",
            Self::GuiCanResize => "ask whether the gui resizes",
            Self::GuiResizeHints => "get gui resize hints",
            Self::GuiAdjustSize => "adjust gui size",
            Self::GuiSetSize => "set gui size",
            Self::GuiSetParent => "set gui parent",
            Self::GuiSetTransient => "set gui transient",
            Self::GuiSuggestTitle => "suggest gui title",
            Self::GuiShow => "show gui",
            Self::GuiHide => "hide gui",
            Self::ContextMenuPopulate => "populate context menu",
            Self::ContextMenuPerform => "perform context menu action",
            #[cfg(feature = "unstable-drafts")]
            Self::ExtensibleAudioPortsAddPort => "add an audio port",
            #[cfg(feature = "unstable-drafts")]
            Self::ExtensibleAudioPortsRemovePort => "remove an audio port",
            #[cfg(feature = "unstable-drafts")]
            Self::FlushEventsFlush => "flush events",
            #[cfg(feature = "unstable-drafts")]
            Self::MiniCurveDisplayAxisName => "get curve axis names",
            #[cfg(feature = "unstable-drafts")]
            Self::MiniCurveDisplayHints => "set curve hints",
            #[cfg(feature = "unstable-drafts")]
            Self::ProjectLocationSet => "set project location",
            #[cfg(feature = "unstable-drafts")]
            Self::ResourceDirectorySet => "set resource directory",
            #[cfg(feature = "unstable-drafts")]
            Self::UndoDelta => "apply undo delta",
            #[cfg(feature = "unstable-drafts")]
            Self::UndoContext => "set undo context",
            #[cfg(feature = "unstable-drafts")]
            Self::WebviewReceive => "forward a message to the plugin's webview",
            #[cfg(feature = "unstable-drafts")]
            Self::WebviewResource => "read webview resource",
            #[cfg(feature = "unstable-drafts")]
            Self::TriggersInfo => "get trigger info",
            #[cfg(feature = "unstable-drafts")]
            Self::ScratchPool => "create scratch pool",
            #[cfg(feature = "unstable-drafts")]
            Self::PluginInvalidationRefresh => "refresh plugin invalidation",
            #[cfg(feature = "unstable-drafts")]
            Self::StateConverterCreate => "create state converter",
            #[cfg(feature = "unstable-drafts")]
            Self::StateConverterConvert => "convert state",
            #[cfg(feature = "unstable-drafts")]
            Self::StateConverterDescriptor => "read a state converter descriptor",
            #[cfg(feature = "unstable-drafts")]
            Self::PluginInvalidationSource => "read an invalidation source",
            #[cfg(feature = "unstable-drafts")]
            Self::TuningInfo => "make tuning info",
            #[cfg(feature = "unstable-drafts")]
            Self::ResourceDirectoryFiles => "read a resource file path",
            #[cfg(feature = "unstable-drafts")]
            Self::MiniCurveDisplayRender => "render the mini curve",
        })
    }
}

/// What kind of failure an [`Error`] is, in the style of [`std::io::ErrorKind`].
///
/// [`Error`]'s message says which argument or rule it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// CLAP's `false` or null: the plugin or the library declined.
    Refused,
    /// The activation this handle belongs to has ended.
    Gone,
    /// The audio-thread role is held, by another thread or by this one.
    Busy,
    /// The plugin is not processing.
    NotProcessing,
    /// The plugin is already processing.
    AlreadyProcessing,
    /// An argument breaks a rule CLAP or this crate states: out of range, a NUL, a buffer that does not
    /// match the declared ports, an event outside CLAP's range, a call off the main thread.
    InvalidInput,
    /// The library or the plugin is not one this crate can use: an entry whose `clap_version` is not
    /// compatible, or a status code CLAP does not define.
    Incompatible,
    /// The library has no `clap_entry`, or a name or id names nothing.
    NotFound,
    /// The plugin does not have the extension the call needs.
    Unsupported,
    /// A panic was caught: the plugin's, or the `Write` or `Read` a state stream runs (its message is the
    /// error's source).
    Panicked,
    /// An I/O error: the library could not be opened, a path does not exist, text is not UTF-8, or a state
    /// stream's `Write` or `Read` failed (the `io::Error` is the error's source).
    Io,
}

/// A refused CLAP operation: which one, what kind, and the cause underneath when there is one.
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
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    operation: Operation,
    kind: ErrorKind,
    reason: &'static str,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    pub(crate) fn new(operation: Operation, kind: ErrorKind, reason: &'static str) -> Self {
        Self {
            operation,
            kind,
            reason,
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
            operation,
            kind,
            reason,
            source: Some(Box::new(source)),
        }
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

    /// Why the activation was refused.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

impl fmt::Display for ActivateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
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

    /// Why the deactivation was refused.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

impl fmt::Display for DeactivateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl StdError for DeactivateError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

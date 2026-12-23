use clap_sys::ext::log::{
    CLAP_LOG_DEBUG, CLAP_LOG_ERROR, CLAP_LOG_FATAL, CLAP_LOG_HOST_MISBEHAVING, CLAP_LOG_INFO,
    CLAP_LOG_PLUGIN_MISBEHAVING, CLAP_LOG_WARNING,
};
use std::cell::RefCell;
use std::ffi::CString;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use bitflags::bitflags;
use tutti_param::ParamId;
use tutti_rt_main_thread::MainThreadMarker;

use crate::error::{Error, ErrorKind};
use crate::events::EventCapacity;
use crate::ext::audio_ports::AudioPortsRescan;
use crate::ext::context_menu::HostContextMenu;
use crate::ext::gui::{GuiNotices, HostGui};
use crate::ext::note_ports::{NoteDialects, NotePortsRescan};
use crate::ext::params::{ParamClear, ParamRescan};
use crate::ext::preset_load::PresetLocationOwned;
use crate::ext::thread_pool::HostThreadPool;
use crate::id::Id;
use crate::plugin::InstanceId;

/// The default capacity of a plugin's command queue, in commands: [`Host::with_command_capacity`].
pub const DEFAULT_COMMAND_CAPACITY: usize = 256;

/// The default capacity of a plugin's log ring, in messages: [`Host::with_log_capacity`].
pub const DEFAULT_LOG_CAPACITY: usize = 256;
/// The most messages [`Host::with_log_capacity`] may ask for: the ring is allocated whole.
pub const MAX_LOG_CAPACITY: usize = 65_536;
/// The most bytes of one `clap.log` message: a longer one is counted lost.
pub const MAX_LOG_MESSAGE_BYTES: usize = 1024;

/// The default most bytes of plugin data one queued command may copy: [`Host::with_max_command_bytes`], 64 KiB.
pub const DEFAULT_MAX_COMMAND_BYTES: usize = 64 * 1024;

/// The default input-event capacity of a flush on an inactive plugin: 64 events and no raw payload bytes
/// ([`Host::with_flush_capacity`]).
pub const DEFAULT_FLUSH_CAPACITY: EventCapacity = EventCapacity {
    count: 64,
    raw_bytes: 0,
};

pub(crate) type Notify = Arc<dyn Fn(InstanceId) + Send + Sync>;

/// A host: the facts every plugin made with it is told, and the wake it gives the app.
///
/// A `Host` is made on the main thread and never leaves it (`!Send`), so every plugin of one `Host` shares
/// one main thread. It is also `!Sync`.
///
/// # Examples
///
/// A host that wakes the app's own loop when a plugin raises a notice, and offers the duties it serves:
///
/// ```
/// use std::sync::mpsc;
///
/// use tutti_clap::{Host, HostExtensions};
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// // The marker is the proof that this is the main thread: make it where the app's main-thread code starts.
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let (wake, woken) = mpsc::sync_channel(1);
/// let host = Host::new(main, "my-host", "0.1")?.with_vendor("me")?
///     // May run on the audio thread: `try_send` neither allocates nor waits.
///     .with_notify(move |plugin| {
///         let _ = wake.try_send(plugin);
///     })
///     .with_extensions(HostExtensions::PARAMS | HostExtensions::STATE)
///     .with_command_capacity(64);
///
/// # drop(woken);
/// # Ok(())
/// # }
/// ```
pub struct Host {
    pub(crate) main: MainThreadMarker,
    pub(crate) name: CString,
    pub(crate) vendor: Option<CString>,
    pub(crate) url: Option<CString>,
    pub(crate) version: CString,
    pub(crate) notify: Option<Notify>,
    command_capacity: usize,
    log_capacity: usize,
    max_command_bytes: usize,
    pub(crate) flush_capacity: EventCapacity,
    pub(crate) extensions: HostExtensions,
    pub(crate) audio_rescans: Option<AudioPortsRescan>,
    pub(crate) note_dialects: Option<NoteDialects>,
    // Shared by every plugin made with this host, which is main-thread: the traits run on that thread only.
    pub(crate) gui: Option<Rc<RefCell<dyn HostGui>>>,
    pub(crate) context_menu: Option<Rc<RefCell<dyn HostContextMenu>>>,
    pub(crate) thread_pool: Option<Arc<dyn HostThreadPool>>,
    /// The directory accesses the app serves: `[shared, exclusive]`.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) resource_directories: crate::ext::resource_directory::DirectoryAccesses,
    #[cfg(feature = "unstable-drafts")]
    pub(crate) scratch: Option<crate::ext::scratch_memory::ScratchPool>,
    #[cfg(feature = "unstable-drafts")]
    pub(crate) tuning: Option<crate::callbacks::TuningHost>,
}

fn c_string(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(|e| {
        Error::with_source(
            ErrorKind::InvalidInput,
            "create the host",
            "a host string holds a NUL byte",
            e,
        )
    })
}

impl Host {
    /// A host called `name` at `version` (`clap_host`'s mandatory `name` and `version`), made on the main
    /// thread `main` proves, with no vendor and no url.
    ///
    /// Every builder method is `with_x`: it sets a value, or offers a host extension to the plugins, draft
    /// or not.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `name` or `version` holds a NUL byte.
    pub fn new(main: MainThreadMarker, name: &str, version: &str) -> Result<Host, Error> {
        Ok(Host {
            main,
            name: c_string(name)?,
            vendor: None,
            url: None,
            version: c_string(version)?,
            notify: None,
            command_capacity: DEFAULT_COMMAND_CAPACITY,
            log_capacity: DEFAULT_LOG_CAPACITY,
            max_command_bytes: DEFAULT_MAX_COMMAND_BYTES,
            flush_capacity: DEFAULT_FLUSH_CAPACITY,
            extensions: HostExtensions::empty(),
            audio_rescans: None,
            note_dialects: None,
            gui: None,
            context_menu: None,
            thread_pool: None,
            #[cfg(feature = "unstable-drafts")]
            resource_directories: crate::ext::resource_directory::DirectoryAccesses::empty(),
            #[cfg(feature = "unstable-drafts")]
            scratch: None,
            #[cfg(feature = "unstable-drafts")]
            tuning: None,
        })
    }

    /// Sets the vendor the plugins are told (`clap_host`'s `vendor`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `vendor` holds a NUL byte.
    pub fn with_vendor(mut self, vendor: &str) -> Result<Host, Error> {
        self.vendor = Some(c_string(vendor)?);
        Ok(self)
    }

    /// Sets the url the plugins are told (`clap_host`'s `url`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `url` holds a NUL byte.
    pub fn with_url(mut self, url: &str) -> Result<Host, Error> {
        self.url = Some(c_string(url)?);
        Ok(self)
    }

    /// Sets the wake the app gets when a plugin raises a notice off the main thread: `f` is called with the
    /// plugin's id after a notice is raised, at most once between two
    /// [`take_notices`](crate::Plugin::take_notices). It is also called, on the main thread, when a plugin asks for
    /// another [`on_main_thread`](crate::Plugin::on_main_thread) from inside one.
    ///
    /// `f` may run on the audio thread (`request_process` and `request_callback` come from `process`), so
    /// it must not allocate, lock or wait: unpark a thread, write an eventfd. A panic in `f` is caught and
    /// counted in [`Counts::panics`](crate::Counts::panics).
    #[must_use]
    pub fn with_notify(mut self, f: impl Fn(InstanceId) + Send + Sync + 'static) -> Host {
        self.notify = Some(Arc::new(f));
        self
    }

    /// Sets the capacity of the main-thread command queue of each plugin made with this host (the default is
    /// [`DEFAULT_COMMAND_CAPACITY`]).
    ///
    /// The queue holds [`HostEvent`]s: a command made while it is full is lost and counted in
    /// [`host_events_lost`](crate::Counts::host_events_lost), and a capacity of 0 loses every command.
    /// Each plugin reserves that many slots when it is made, so a larger value costs memory per plugin. Size it
    /// for the most commands (`params.clear`, preset notices) the app lets accumulate between two polls.
    #[must_use]
    pub fn with_command_capacity(mut self, capacity: usize) -> Host {
        self.command_capacity = capacity;
        self
    }

    /// Sets how many `clap.log` messages each plugin made with this host holds until the app takes them with
    /// [`plugin_logs`](crate::Plugin::plugin_logs) (the default is [`DEFAULT_LOG_CAPACITY`]). Each is a slot of
    /// [`MAX_LOG_MESSAGE_BYTES`] bytes, all allocated when the plugin is made, so that logging never allocates:
    /// the default takes about 300 KiB a plugin. A message logged while the ring is full is lost and counted
    /// in [`plugin_logs_lost`](crate::Counts::plugin_logs_lost). Above [`MAX_LOG_CAPACITY`],
    /// [`create_plugin`](crate::PluginFactory::create_plugin) is refused.
    #[must_use]
    pub fn with_log_capacity(mut self, capacity: usize) -> Host {
        self.log_capacity = capacity;
        self
    }

    /// Sets the most bytes of plugin data one queued command may copy (the default is
    /// [`DEFAULT_MAX_COMMAND_BYTES`]): a webview message, an undo change's name and delta, a preset
    /// location's strings. A plugin call past it is refused (it answers false where CLAP lets it) and counted
    /// in [`host_events_lost`](crate::Counts::host_events_lost); nothing is copied for it.
    #[must_use]
    pub fn with_max_command_bytes(mut self, bytes: usize) -> Host {
        self.max_command_bytes = bytes;
        self
    }

    /// Sets the input-event capacity of a [`flush`](crate::PluginParams::flush) on an inactive
    /// plugin made with this host: the C event structs the plugin reads are built in adapters reserved when
    /// the plugin is made (the default is [`DEFAULT_FLUSH_CAPACITY`], 64 events and no raw payload bytes). A
    /// flush on an activation uses the activation's capacity instead.
    #[must_use]
    pub fn with_flush_capacity(mut self, capacity: EventCapacity) -> Host {
        self.flush_capacity = capacity;
        self
    }

    /// Declares the host duties the app takes on: each flag offers one host extension to the plugins made
    /// with this host, and `get_extension` answers null for the extensions that need an offer and were not.
    ///
    /// The binding always offers `clap.log` and `clap.thread-check`, which carry no duty, and
    /// `clap.event-registry` (and, with the `unstable-drafts` feature, `clap.background-progress`): they are
    /// not flags. A plugin's log messages, from any thread, are values the app takes with
    /// [`plugin_logs`](crate::Plugin::plugin_logs).
    ///
    /// Offering an extension promises the plugin that the app acts on it (it re-reads the parameters after
    /// [`Notices::params`], say). Each call adds to what was offered before.
    #[must_use]
    pub fn with_extensions(mut self, extensions: HostExtensions) -> Host {
        self.extensions |= extensions;
        self
    }

    /// Offers `clap.audio-ports` and says which rescans the host performs: `is_rescan_flag_supported` answers
    /// for exactly these. What a plugin asks arrives in [`Notices::audio_ports`].
    #[must_use]
    pub fn with_audio_ports(mut self, rescans: AudioPortsRescan) -> Host {
        self.audio_rescans = Some(rescans);
        self
    }

    /// Offers `clap.note-ports` and says which dialects the host can send: `supported_dialects` answers with
    /// them (one host, one answer). What a plugin asks arrives in [`Notices::note_ports`].
    #[must_use]
    pub fn with_note_ports(mut self, dialects: NoteDialects) -> Host {
        self.note_dialects = Some(dialects);
        self
    }

    /// Offers `clap.gui` and registers the app's answers to a plugin's gui requests: [`HostGui`]. One object
    /// serves every plugin made with this host; each call names its plugin. `resize_hints_changed` and
    /// `closed` arrive in [`Notices::gui`] and [`Changed::GUI_RESIZE_HINTS`].
    #[must_use]
    pub fn with_gui(mut self, gui: impl HostGui + 'static) -> Host {
        self.gui = Some(Rc::new(RefCell::new(gui)));
        self
    }

    /// Offers `clap.context-menu/1` and registers the app's side of it: [`HostContextMenu`].
    #[must_use]
    pub fn with_context_menu(mut self, menu: impl HostContextMenu + 'static) -> Host {
        self.context_menu = Some(Rc::new(RefCell::new(menu)));
        self
    }

    /// Offers `clap.thread-pool` and registers the app's threads: [`HostThreadPool`]. It is called on the
    /// audio thread.
    #[must_use]
    pub fn with_thread_pool(mut self, pool: impl HostThreadPool + 'static) -> Host {
        self.thread_pool = Some(Arc::new(pool));
        self
    }

    /// Offers `clap.resource-directory/1` for the directory accesses in `accesses`; an empty set offers
    /// nothing. A plugin's request for another access is answered false and is not queued (it is not a loss: the
    /// app never offered it); the ones served arrive as [`HostEvent::RequestDirectory`] and
    /// [`HostEvent::ReleaseDirectory`].
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn with_resource_directories(
        mut self,
        accesses: crate::ext::resource_directory::DirectoryAccesses,
    ) -> Host {
        self.resource_directories = accesses;
        self
    }

    /// Offers `clap.scratch-memory/1` and lends every plugin made with this host the app's pool; see
    /// [`scratch_memory`](#scratch-memory-draft).
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn with_scratch(mut self, pool: crate::ext::scratch_memory::ScratchPool) -> Host {
        self.scratch = Some(pool);
        self
    }

    /// Offers `clap.tuning/2` and registers the app's two halves of it: the audio thread's
    /// [`HostTuning`](crate::HostTuning) and the main thread's
    /// [`HostTuningPool`](crate::HostTuningPool).
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn with_tuning(
        mut self,
        audio: impl crate::ext::tuning::HostTuning + 'static,
        pool: impl crate::ext::tuning::HostTuningPool + 'static,
    ) -> Host {
        self.tuning = Some(crate::callbacks::TuningHost::new(audio, pool));
        self
    }

    pub(crate) fn max_command_bytes(&self) -> usize {
        self.max_command_bytes
    }

    pub(crate) fn log_capacity(&self) -> usize {
        self.log_capacity
    }

    pub(crate) fn command_capacity(&self) -> usize {
        self.command_capacity
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host")
            .field("name", &self.name)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// What `param_hovered.update` (draft) said is under the pointer: [`Notices::hovered`].
#[cfg(feature = "unstable-drafts")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Hover {
    /// A call with `CLAP_INVALID_ID`: nothing is hovered.
    Nothing,
    /// The parameter under the pointer.
    Param(ParamId),
}

bitflags! {
    /// What a plugin asked of the host through `clap_host` itself (host.h).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Requests: u32 {
        /// `request_restart`: deactivate and activate the plugin.
        const RESTART = 1;
        /// `request_process`: the plugin wants `process` to be called (it is asleep).
        const PROCESS = 2;
        /// `request_callback`: call [`on_main_thread`](Plugin::on_main_thread). Every take says so until that
        /// call.
        const CALLBACK = 4;
        /// `params.request_flush`: call `flush` on the plugin's parameters, or `process`.
        const PARAMS_FLUSH = 8;
        /// `flush_events.request_flush` (draft): call `flush` on the plugin's flush events, or `process`.
        #[cfg(feature = "unstable-drafts")]
        const FLUSH_EVENTS = 16;
    }
}

bitflags! {
    /// The host extensions whose duty is the app's alone, which [`Host::with_extensions`] offers to plugins.
    ///
    /// An extension that carries a fact has its own builder ([`Host::with_audio_ports`], [`Host::with_note_ports`]).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct HostExtensions: u32 {
        /// `clap.params`: re-read the parameters after [`Notices::params`], clear what
        /// [`HostEvent::ParamsClear`] names, and schedule a flush after [`Requests::PARAMS_FLUSH`].
        const PARAMS = 1;
        /// `clap.audio-ports-config`: rescan the configurations after [`Changed::AUDIO_PORTS_CONFIG`].
        const AUDIO_PORTS_CONFIG = 2;
        /// `clap.surround/4`: read the channel map again after [`Changed::SURROUND`].
        const SURROUND = 4;
        /// `clap.ambisonic/3`: read the ambisonic config again after [`Changed::AMBISONIC`].
        const AMBISONIC = 8;
        /// `clap.track-info/1`: the plugin reads the track the app gave
        /// ([`Plugin::update_track_info`](Plugin::update_track_info)).
        const TRACK_INFO = 16;
        /// `clap.latency`: re-read the latency after [`Changed::LATENCY`]; if the plugin is active,
        /// restart it (latency.h).
        const LATENCY = 32;
        /// `clap.tail`: re-read the tail after [`Changed::TAIL`].
        const TAIL = 64;
        /// `clap.state`: save the plugin's state again after [`Changed::STATE_DIRTY`].
        const STATE = 128;
        /// `clap.note-name`: re-read the note names after [`Changed::NOTE_NAME`].
        const NOTE_NAME = 256;
        /// `clap.voice-info`: re-read the voice info after [`Changed::VOICE_INFO`].
        const VOICE_INFO = 512;
        /// `clap.remote-controls/2`: re-read the pages after [`Changed::REMOTE_CONTROLS`], and show the page
        /// [`Notices::suggest_page`] names.
        const REMOTE_CONTROLS = 1024;
        /// `clap.preset-load/2`: take [`HostEvent::PresetError`] and [`HostEvent::PresetLoaded`].
        const PRESET_LOAD = 2048;
        /// `clap.timer-support`: call [`Plugin::poll_timers`](Plugin::poll_timers) at the deadline of
        /// [`Plugin::timers`](Plugin::timers), read again after [`Changed::TIMERS`].
        const TIMER_SUPPORT = 4096;
        /// `clap.posix-fd-support` (unix only; a no-op elsewhere): watch the descriptors in
        /// `Plugin::fds` after [`Changed::FDS`], and call `Plugin::fd_ready` when one is ready.
        const POSIX_FD_SUPPORT = 8192;
        /// `clap.param-hovered/1` (draft): show the parameter [`Notices::hovered`] names.
        #[cfg(feature = "unstable-drafts")]
        const PARAM_HOVERED = 1 << 14;
        /// `clap.transport-control/2` (draft): take [`HostEvent::Transport`].
        #[cfg(feature = "unstable-drafts")]
        const TRANSPORT_CONTROL = 1 << 15;
        /// `clap.undo/4` (draft): take [`HostEvent::Undo`].
        #[cfg(feature = "unstable-drafts")]
        const UNDO = 1 << 16;
        /// `clap.triggers/1` (draft): rescan after [`Notices::triggers`] and clear what
        /// [`HostEvent::TriggersClear`] names.
        #[cfg(feature = "unstable-drafts")]
        const TRIGGERS = 1 << 17;
        /// `clap.mini-curve-display/3` (draft): redraw after [`Notices::mini_curve`], and follow
        /// [`Notices::mini_curve_dynamic`].
        #[cfg(feature = "unstable-drafts")]
        const MINI_CURVE_DISPLAY = 1 << 18;
        /// `clap.params-origin/1` (draft): re-read the origins after [`Changed::PARAMS_ORIGIN`].
        #[cfg(feature = "unstable-drafts")]
        const PARAMS_ORIGIN = 1 << 19;
        /// `clap.flush-events/1` (draft): schedule a flush after [`Requests::FLUSH_EVENTS`].
        #[cfg(feature = "unstable-drafts")]
        const FLUSH_EVENTS = 1 << 20;
        /// `clap.webview/3` (draft): take [`HostEvent::WebviewMessage`], the plugin's messages to its page.
        #[cfg(feature = "unstable-drafts")]
        const WEBVIEW = 1 << 21;
    }
}

bitflags! {
    /// What a plugin said changed on its side, for the app to re-read.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Changed: u32 {
        /// `surround.changed`: the channel map changed (the plugin is deactivated).
        const SURROUND = 1;
        /// `ambisonic.changed`: the ambisonic config changed (the plugin is deactivated).
        const AMBISONIC = 2;
        /// `audio_ports_config.rescan`: rescan the list of configurations.
        const AUDIO_PORTS_CONFIG = 4;
        /// `latency.changed`: read the latency again. The plugin says it from `activate`; if it is active,
        /// it also asks for a restart.
        const LATENCY = 8;
        /// `tail.changed`: read the tail again. The plugin may say it from `process`.
        const TAIL = 16;
        /// `state.mark_dirty`: the state changed and should be saved again.
        const STATE_DIRTY = 32;
        /// `voice_info.changed`: read the voice info again.
        const VOICE_INFO = 64;
        /// `note_name.changed`: read the note names again.
        const NOTE_NAME = 128;
        /// `remote_controls.changed`: read the pages again.
        const REMOTE_CONTROLS = 256;
        /// `timer_support.register_timer` or `unregister_timer`: read [`Plugin::timers`](Plugin::timers)
        /// again.
        const TIMERS = 512;
        /// `posix_fd_support.register_fd`, `modify_fd` or `unregister_fd`: read `Plugin::fds` again
        /// (unix).
        const FDS = 1024;
        /// `gui.resize_hints_changed`: read the plugin's
        /// [`resize_hints`](PluginGui::resize_hints) again.
        const GUI_RESIZE_HINTS = 2048;
        /// `params_origin.changed` (draft): read the parameters' origins again.
        #[cfg(feature = "unstable-drafts")]
        const PARAMS_ORIGIN = 4096;
    }
}

/// One message a plugin logged through `clap.log`, read with
/// [`Plugin::plugin_logs`](crate::Plugin::plugin_logs).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginLog {
    /// How severe the plugin says it is.
    pub severity: LogSeverity,
    /// The message, as the plugin wrote it.
    pub text: String,
}

/// CLAP's `clap_log_severity` (ext/log.h).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LogSeverity {
    /// `CLAP_LOG_DEBUG`.
    Debug,
    /// `CLAP_LOG_INFO`.
    Info,
    /// `CLAP_LOG_WARNING`.
    Warning,
    /// `CLAP_LOG_ERROR`.
    Error,
    /// `CLAP_LOG_FATAL`.
    Fatal,
    /// `CLAP_LOG_HOST_MISBEHAVING`: the plugin says the host broke a rule.
    HostMisbehaving,
    /// `CLAP_LOG_PLUGIN_MISBEHAVING`: the plugin says a plugin broke a rule.
    PluginMisbehaving,
    /// A value CLAP does not define.
    Other(i32),
}

/// The header's name for the level in lowercase; a value CLAP does not define as `severity N`.
///
/// ```
/// use tutti_clap::LogSeverity;
///
/// assert_eq!(LogSeverity::HostMisbehaving.to_string(), "host misbehaving");
/// assert_eq!(LogSeverity::Other(9).to_string(), "severity 9");
/// ```
impl fmt::Display for LogSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Fatal => "fatal",
            Self::HostMisbehaving => "host misbehaving",
            Self::PluginMisbehaving => "plugin misbehaving",
            Self::Other(value) => return write!(f, "severity {value}"),
        })
    }
}

impl LogSeverity {
    pub(crate) fn from_clap(value: i32) -> Self {
        match value {
            CLAP_LOG_DEBUG => Self::Debug,
            CLAP_LOG_INFO => Self::Info,
            CLAP_LOG_WARNING => Self::Warning,
            CLAP_LOG_ERROR => Self::Error,
            CLAP_LOG_FATAL => Self::Fatal,
            CLAP_LOG_HOST_MISBEHAVING => Self::HostMisbehaving,
            CLAP_LOG_PLUGIN_MISBEHAVING => Self::PluginMisbehaving,
            other => Self::Other(other),
        }
    }
}

/// What a plugin asked of the app, in order: the calls that carry data whose order matters, read with
/// [`Plugin::host_events`](crate::Plugin::host_events).
///
/// The queue is bounded ([`Host::with_command_capacity`], each plugin reserves that many slots when it is
/// made): a command made while it is full is lost, and counted in
/// [`Counts::host_events_lost`](crate::Counts::host_events_lost). A capacity of 0 loses every
/// command.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostEvent {
    /// `params.clear`: clear what the app holds for a parameter.
    ParamsClear {
        /// The parameter.
        param_id: ParamId,
        /// What to clear.
        flags: ParamClear,
    },
    /// `preset_load.on_error`: the plugin could not load a preset
    /// ([`from_location`](crate::PluginPresetLoad::from_location) failed).
    PresetError {
        /// The preset's location.
        location: PresetLocationOwned,
        /// The key within a container file, if the preset was in one; `None` too when the plugin's text was
        /// not UTF-8 (the binding never repairs it).
        load_key: Option<String>,
        /// The operating system's error, or 0 when there is none to give.
        os_error: i32,
        /// What went wrong; `None` when the plugin gave none or it was not UTF-8.
        message: Option<String>,
    },
    /// `preset_load.loaded`: the plugin loaded a preset by itself, which keeps the host's preset browser in
    /// step with the plugin's.
    PresetLoaded {
        /// The preset's location.
        location: PresetLocationOwned,
        /// The key within a container file, set when the preset was in one; `None` too when the plugin's text
        /// was not UTF-8.
        load_key: Option<String>,
    },
    /// `triggers.clear` (draft): clear what the app holds for a trigger.
    #[cfg(feature = "unstable-drafts")]
    TriggersClear {
        /// The trigger.
        trigger_id: Id,
        /// What to clear.
        flags: crate::ext::triggers::TriggerClear,
    },
    /// An undo request (draft `clap.undo/4`).
    #[cfg(feature = "unstable-drafts")]
    Undo(crate::ext::undo::UndoEvent),
    /// A transport request (draft `clap.transport-control/2`).
    #[cfg(feature = "unstable-drafts")]
    Transport(crate::ext::transport_control::TransportRequest),
    /// `resource_directory.request_directory` (draft): the plugin wants a directory; answer with
    /// [`set_directory`](crate::PluginResourceDirectory::set_directory).
    #[cfg(feature = "unstable-drafts")]
    RequestDirectory {
        /// Which directory.
        access: crate::ext::resource_directory::DirectoryAccess,
    },
    /// `resource_directory.release_directory` (draft): the plugin is done with a directory, so the app may
    /// clean it up.
    #[cfg(feature = "unstable-drafts")]
    ReleaseDirectory {
        /// Which directory.
        access: crate::ext::resource_directory::DirectoryAccess,
    },
    /// `webview.send` (draft): the plugin sent a message to its page; the app posts it to the page.
    #[cfg(feature = "unstable-drafts")]
    WebviewMessage(Vec<u8>),
}

/// What a plugin told the host since the last [`take_notices`](crate::Plugin::take_notices).
///
/// A notice is a level, not a count: raising one twice before a take is one notice. A take clears what it
/// names, except [`Requests::CALLBACK`], which every take names until
/// [`Plugin::on_main_thread`](crate::Plugin::on_main_thread) is called.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Notices {
    /// The plugin's requests of the host.
    pub requests: Requests,
    /// What the plugin said changed, to be re-read.
    pub changed: Changed,
    /// `audio_ports.rescan`: the flags of every call, ORed, exactly as the plugin sent them: a flag the host
    /// did not say it supports can appear, since the binding does not repair a plugin's call. A call with no
    /// flag raises nothing.
    pub audio_ports: AudioPortsRescan,
    /// `note_ports.rescan`: the flags of every call, ORed, exactly as the plugin sent them (see
    /// [`audio_ports`](Self::audio_ports)). A call with no flag raises nothing.
    pub note_ports: NotePortsRescan,
    /// `params.rescan`: the flags of every call, ORed. A [`ParamRescan::ALL`] has also invalidated every
    /// [`Cookie`](crate::Cookie) issued before it, even while the plugin is active (a cookie that
    /// arrives null is always safe; the app re-reads the parameters).
    pub params: ParamRescan,
    /// `remote_controls.suggest_page`: the id of the page the plugin suggested last, because it is what the
    /// user is editing in the plugin's GUI. A call with `CLAP_INVALID_ID` is not a page and is ignored.
    pub suggest_page: Option<Id>,
    /// What the plugin asked of its gui off the main thread, and `closed`.
    pub gui: GuiNotices,
    /// `param_hovered.update` (draft): the last call; `None` is no call.
    #[cfg(feature = "unstable-drafts")]
    pub hovered: Option<Hover>,
    /// `mini_curve_display.changed` (draft): the flags of every call, ORed.
    #[cfg(feature = "unstable-drafts")]
    pub mini_curve: crate::ext::mini_curve_display::MiniCurveChanged,
    /// `mini_curve_display.set_dynamic` (draft): the last call; `None` is no call.
    #[cfg(feature = "unstable-drafts")]
    pub mini_curve_dynamic: Option<bool>,
    /// `triggers.rescan` (draft): the flags of every call, ORed. A [`TriggerRescan::ALL`] has also
    /// invalidated every trigger [`Cookie`](crate::Cookie) issued before it.
    ///
    /// [`TriggerRescan::ALL`]: crate::TriggerRescan::ALL
    #[cfg(feature = "unstable-drafts")]
    pub triggers: crate::ext::triggers::TriggerRescan,
}

impl Notices {
    /// Whether nothing was raised.
    ///
    /// # Examples
    ///
    /// ```
    /// assert!(tutti_clap::Notices::default().is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Notices::default()
    }
}

//! `clap_host` (host.h): what a host tells a plugin about itself, and what the plugin asks of it.
//!
//! A [`Host`] is built once on the main thread and passed to
//! [`create_plugin`](crate::factory::plugin_factory::PluginFactory::create_plugin); every plugin made with it
//! shares its facts, its command-queue size and the host extensions it offers. Then the traffic is one-way
//! from the plugin to the app, and **pull**: the binding records what a plugin calls, and the app reads it
//! (the poll loop is in the [crate docs](crate#the-host-side-a-poll-loop)).
//!
//! | Plugin said | Carrier | The app reads it with |
//! |---|---|---|
//! | restart, process, callback, params flush | level: [`Requests`] in [`Notices`] | [`Plugin::take_notices`](crate::plugin::Plugin::take_notices) |
//! | latency, tail, state, timers, ... changed | level: [`Changed`] in [`Notices`] | the same |
//! | a rescan of audio ports, note ports, parameters | level: the flags ORed in [`Notices`] | the same |
//! | `params.clear`, preset results, drafts' undo and transport requests | ordered queue: [`HostEvent`] | [`Plugin::next_host_event`](crate::plugin::Plugin::next_host_event) |
//! | a gui, context-menu or thread-pool request that needs an answer | a trait the app registered: [`HostGui`], [`HostContextMenu`], [`HostThreadPool`] | called by the binding on the thread CLAP names |
//! | a log message | `tracing`, or the real-time log of `tutti_rt_log` on the audio thread | see [`Host::offer`] |
//!
//! # Offering extensions
//!
//! An extension is offered by a [`HostExtensions`] flag ([`Host::offer`]; a pure duty of the app), a builder
//! that takes a fact ([`offer_audio_ports`](Host::offer_audio_ports), [`offer_note_ports`](Host::offer_note_ports))
//! or a builder that registers a trait ([`offer_gui`](Host::offer_gui),
//! [`offer_context_menu`](Host::offer_context_menu), [`offer_thread_pool`](Host::offer_thread_pool)). Offering
//! is a promise that the app does the duty; `get_extension` answers null for an extension that was not
//! offered. The flags and their duties:
//!
//! | Flag | The plugin may call | The app must |
//! |---|---|---|
//! | `PARAMS` | `rescan`, `clear`, `request_flush` | re-read the parameters after [`Notices::params`], clear what [`HostEvent::ParamsClear`] names, flush after [`Requests::PARAMS_FLUSH`] |
//! | `AUDIO_PORTS_CONFIG`, `SURROUND`, `AMBISONIC` | `rescan`, `changed` | re-read after the matching [`Changed`] flag |
//! | `LATENCY`, `TAIL` | `changed` | re-read after [`Changed::LATENCY`] (restart an active plugin) or [`Changed::TAIL`] |
//! | `STATE` | `mark_dirty` | save again after [`Changed::STATE_DIRTY`] |
//! | `NOTE_NAME`, `VOICE_INFO`, `REMOTE_CONTROLS` | `changed`, `suggest_page` | re-read after the flag; show [`Notices::suggest_page`] |
//! | `PRESET_LOAD` | `on_error`, `loaded` | take [`HostEvent::PresetError`] and [`HostEvent::PresetLoaded`] |
//! | `TIMER_SUPPORT`, `POSIX_FD_SUPPORT` | `register_timer`, `register_fd`, ... | schedule [`Plugin::timers`](crate::plugin::Plugin::timers) / watch `Plugin::fds` after [`Changed::TIMERS`] / [`Changed::FDS`], call `on_timer` / `on_fd` |
//! | `TRACK_INFO` | `get` | give the track with [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info) |
//!
//! # Always offered
//!
//! The extensions whose duty is the binding's own are offered whatever the app says: `clap.log`,
//! `clap.thread-check`, `clap.event-registry` and, with the `unstable-drafts` feature,
//! `clap.background-progress`.
//!
//! - **Logging.** A message from a thread that does not hold the audio-thread role becomes a `tracing` event,
//!   target `tutti_clap::plugin`, fields `instance` and `severity` (CLAP's value), at `DEBUG`, `INFO` or
//!   `WARN` for the severities of those names and `ERROR` for every other. A message from a thread inside
//!   `process` goes to the real-time log of `tutti_rt_log` instead (the audio thread must not call a
//!   subscriber), with the same target and fields and at most 1024 bytes of text. The app's audio thread
//!   sets its level with `tutti_rt_log::set_max_level` (a thread starts at `OFF`), flushes it into a ring
//!   after its call, and a control thread emits the records. A null or non-UTF-8 message is dropped.
//! - **Thread checks.** `is_main_thread` is true on the plugin's main thread (also while that thread holds the role
//!   offline, where both answers are true); `is_audio_thread` is true on the thread that holds the role.
//!
//! # Loss
//!
//! Nothing the plugin calls ever blocks. What cannot be recorded is counted:
//! [`host_events_lost`](crate::plugin::Plugin::host_events_lost) (a full queue, an oversize or unreadable
//! command), [`misthreaded`](crate::plugin::Plugin::misthreaded) (a call from the wrong thread),
//! [`refused_while_borrowed`](crate::plugin::Plugin::refused_while_borrowed) (a call refused because the app
//! holds the state it needs, a [`Timers`](crate::ext::timer_support::Timers) or
//! [`Fds`](crate::ext::posix_fd_support::Fds) guard, or the call is re-entrant) and
//! [`panicked`](crate::plugin::Plugin::panicked). A call is counted in one of them only. A level is never lost.

use std::cell::RefCell;
use std::ffi::CString;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use bitflags::bitflags;
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::ParamId;

use crate::error::{Error, ErrorKind, Operation};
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

/// The default most bytes of plugin data one queued command may copy: [`Host::with_max_message_bytes`], 64 KiB.
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// The default input-event capacity of a flush on an inactive plugin: 64 events and no raw payload bytes
/// ([`Host::with_flush_capacity`]).
pub const DEFAULT_FLUSH_CAPACITY: EventCapacity = EventCapacity {
    count: 64,
    raw_bytes: 0,
};

pub(crate) type Notify = Arc<dyn Fn(InstanceId) + Send + Sync>;

/// What a host tells its plugins about itself (`clap_host`'s `name`, `vendor`, `url` and `version`).
///
/// host.h makes the name and the version mandatory, so [`new`](Self::new) takes them; the vendor and the url
/// are optional and set with [`with_vendor`](Self::with_vendor) and [`with_url`](Self::with_url).
///
/// ```
/// use tutti_clap::host::HostInfo;
///
/// let info = HostInfo::new("my-host", "0.1").with_url("https://example.org");
/// assert_eq!((info.name(), info.version()), ("my-host", "0.1"));
/// assert_eq!(info.vendor(), None);
/// assert_eq!(info.url(), Some("https://example.org"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HostInfo {
    name: String,
    vendor: Option<String>,
    url: Option<String>,
    version: String,
}

impl HostInfo {
    /// The info of a host called `name` at `version`, with no vendor and no url.
    #[must_use]
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            vendor: None,
            url: None,
            version: version.into(),
        }
    }

    /// Sets the vendor.
    #[must_use]
    pub fn with_vendor(mut self, vendor: impl Into<String>) -> Self {
        self.vendor = Some(vendor.into());
        self
    }

    /// Sets the url.
    #[must_use]
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    /// The host's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The host's version text.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The host's vendor, if set.
    #[must_use]
    pub fn vendor(&self) -> Option<&str> {
        self.vendor.as_deref()
    }

    /// The host's url, if set.
    #[must_use]
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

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
/// use tutti_clap::host::{Host, HostExtensions, HostInfo};
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// // The marker is the proof that this is the main thread: make it where the app's main-thread code starts.
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let (wake, woken) = mpsc::sync_channel(1);
/// let host = Host::new(main, &HostInfo::new("my-host", "0.1").with_vendor("me"))?
///     // May run on the audio thread: `try_send` neither allocates nor waits.
///     .with_notify(move |plugin| {
///         let _ = wake.try_send(plugin);
///     })
///     .offer(HostExtensions::PARAMS | HostExtensions::STATE)
///     .with_command_capacity(64);
/// assert_eq!(host.command_capacity(), 64);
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
    max_message_bytes: usize,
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
            Operation::CreateHost,
            ErrorKind::InvalidInput,
            "a host string holds a NUL byte",
            e,
        )
    })
}

impl Host {
    /// A host described by `info`, made on the main thread `main` proves.
    ///
    /// The builder methods follow one scheme: `with_x` sets a value and `x()` reads it back; `offer` and
    /// `offer_*` offer a host extension, draft or not.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when a string of `info` holds a NUL byte.
    pub fn new(main: MainThreadMarker, info: &HostInfo) -> Result<Host, Error> {
        Ok(Host {
            main,
            name: c_string(info.name())?,
            vendor: info.vendor().map(c_string).transpose()?,
            url: info.url().map(c_string).transpose()?,
            version: c_string(info.version())?,
            notify: None,
            command_capacity: DEFAULT_COMMAND_CAPACITY,
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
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

    /// Sets the wake the app gets when a plugin raises a notice off the main thread: `f` is called with the
    /// plugin's id after a notice is raised, at most once between two
    /// [`take_notices`](crate::plugin::Plugin::take_notices).
    ///
    /// `f` may run on the audio thread (`request_process` and `request_callback` come from `process`), so
    /// it must not allocate, lock or wait: unpark a thread, write an eventfd. A panic in `f` is caught and
    /// counted in [`Plugin::panicked`](crate::plugin::Plugin::panicked).
    #[must_use]
    pub fn with_notify(mut self, f: impl Fn(InstanceId) + Send + Sync + 'static) -> Host {
        self.notify = Some(Arc::new(f));
        self
    }

    /// Sets the capacity of the main-thread command queue of each plugin made with this host (the default is
    /// [`DEFAULT_COMMAND_CAPACITY`]).
    ///
    /// The queue holds [`HostEvent`]s: a command made while it is full is lost and counted in
    /// [`host_events_lost`](crate::plugin::Plugin::host_events_lost), and a capacity of 0 loses every command.
    /// Each plugin reserves that many slots when it is made, so a larger value costs memory per plugin. Size it
    /// for the most commands (`params.clear`, preset notices) the app lets accumulate between two polls.
    #[must_use]
    pub fn with_command_capacity(mut self, capacity: usize) -> Host {
        self.command_capacity = capacity;
        self
    }

    /// Sets the most bytes of plugin data one queued command may copy (the default is
    /// [`DEFAULT_MAX_MESSAGE_BYTES`]): a webview message, an undo change's name and delta, a preset
    /// location's strings. A plugin call past it is refused (it answers false where CLAP lets it) and counted
    /// in [`host_events_lost`](crate::plugin::Plugin::host_events_lost); nothing is copied for it.
    #[must_use]
    pub fn with_max_message_bytes(mut self, bytes: usize) -> Host {
        self.max_message_bytes = bytes;
        self
    }

    /// Sets the input-event capacity of a [`flush`](crate::ext::params::PluginParams::flush) on an inactive
    /// plugin made with this host: the C event structs the plugin reads are built in adapters reserved when
    /// the plugin is made (the default is [`DEFAULT_FLUSH_CAPACITY`], 64 events and no raw payload bytes). A
    /// flush on an activation uses the activation's capacity instead.
    #[must_use]
    pub fn with_flush_capacity(mut self, capacity: EventCapacity) -> Host {
        self.flush_capacity = capacity;
        self
    }

    /// The flush capacity set with [`with_flush_capacity`](Self::with_flush_capacity).
    #[must_use]
    pub fn flush_capacity(&self) -> EventCapacity {
        self.flush_capacity
    }

    /// Declares the host duties the app takes on: each flag offers one host extension to the plugins made
    /// with this host, and `get_extension` answers null for the extensions that need an offer and were not.
    ///
    /// The binding always offers `clap.log` and `clap.thread-check`, which carry no duty, and
    /// `clap.event-registry` (and, with the `unstable-drafts` feature, `clap.background-progress`): they are
    /// not flags. A plugin's log messages go to `tracing` with the target `tutti_clap::plugin` and the fields
    /// `instance` and `severity` (CLAP's value), at `DEBUG`, `INFO` or `WARN` for the severities of those
    /// names and `ERROR` for every other; a message logged from a thread inside `process` goes instead to
    /// the realtime log of `tutti_rt_log`, which the app drains, with the same target and fields.
    ///
    /// Offering an extension promises the plugin that the app acts on it (it re-reads the parameters after
    /// [`Notices::params`], say). Each call adds to what was offered before.
    #[must_use]
    pub fn offer(mut self, extensions: HostExtensions) -> Host {
        self.extensions |= extensions;
        self
    }

    /// Offers `clap.audio-ports` and says which rescans the host performs: `is_rescan_flag_supported` answers
    /// for exactly these. What a plugin asks arrives in [`Notices::audio_ports`].
    #[must_use]
    pub fn offer_audio_ports(mut self, rescans: AudioPortsRescan) -> Host {
        self.audio_rescans = Some(rescans);
        self
    }

    /// Offers `clap.note-ports` and says which dialects the host can send: `supported_dialects` answers with
    /// them (one host, one answer). What a plugin asks arrives in [`Notices::note_ports`].
    #[must_use]
    pub fn offer_note_ports(mut self, dialects: NoteDialects) -> Host {
        self.note_dialects = Some(dialects);
        self
    }

    /// Offers `clap.gui` and registers the app's answers to a plugin's gui requests: [`HostGui`]. One object
    /// serves every plugin made with this host; each call names its plugin. `resize_hints_changed` and
    /// `closed` arrive in [`Notices::gui`] and [`Changed::GUI_RESIZE_HINTS`].
    #[must_use]
    pub fn offer_gui(mut self, gui: impl HostGui + 'static) -> Host {
        self.gui = Some(Rc::new(RefCell::new(gui)));
        self
    }

    /// Offers `clap.context-menu/1` and registers the app's side of it: [`HostContextMenu`].
    #[must_use]
    pub fn offer_context_menu(mut self, menu: impl HostContextMenu + 'static) -> Host {
        self.context_menu = Some(Rc::new(RefCell::new(menu)));
        self
    }

    /// Offers `clap.thread-pool` and registers the app's threads: [`HostThreadPool`]. It is called on the
    /// audio thread.
    #[must_use]
    pub fn offer_thread_pool(mut self, pool: impl HostThreadPool + 'static) -> Host {
        self.thread_pool = Some(Arc::new(pool));
        self
    }

    /// Offers `clap.resource-directory/1` for the directory accesses in `accesses`; an empty set offers
    /// nothing. A plugin's request for another access is answered false and is not queued (it is not a loss: the
    /// app never offered it); the ones served arrive as [`HostEvent::RequestDirectory`] and
    /// [`HostEvent::ReleaseDirectory`].
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn offer_resource_directories(
        mut self,
        accesses: crate::ext::resource_directory::DirectoryAccesses,
    ) -> Host {
        self.resource_directories = accesses;
        self
    }

    /// Offers `clap.scratch-memory/1` and lends every plugin made with this host the app's pool; see
    /// [`scratch_memory`](crate::ext::scratch_memory).
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn offer_scratch(mut self, pool: crate::ext::scratch_memory::ScratchPool) -> Host {
        self.scratch = Some(pool);
        self
    }

    /// Offers `clap.tuning/2` and registers the app's two halves of it: the audio thread's
    /// [`HostTuning`](crate::ext::tuning::HostTuning) and the main thread's
    /// [`HostTuningPool`](crate::ext::tuning::HostTuningPool).
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn offer_tuning(
        mut self,
        audio: impl crate::ext::tuning::HostTuning + 'static,
        pool: impl crate::ext::tuning::HostTuningPool + 'static,
    ) -> Host {
        self.tuning = Some(crate::callbacks::TuningHost::new(audio, pool));
        self
    }

    /// The byte cap set with [`with_max_message_bytes`](Self::with_max_message_bytes).
    #[must_use]
    pub fn max_message_bytes(&self) -> usize {
        self.max_message_bytes
    }

    /// The command-queue capacity set with [`with_command_capacity`](Self::with_command_capacity).
    #[must_use]
    pub fn command_capacity(&self) -> usize {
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

bitflags! {
    /// What a plugin asked of the host through `clap_host` itself (host.h).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Requests: u32 {
        /// `request_restart`: deactivate and activate the plugin.
        const RESTART = 1;
        /// `request_process`: the plugin wants `process` to be called (it is asleep).
        const PROCESS = 2;
        /// `request_callback`: call [`on_main_thread`](crate::plugin::Plugin::on_main_thread).
        const CALLBACK = 4;
        /// `params.request_flush`: call `flush` on the plugin's parameters, or `process`.
        const PARAMS_FLUSH = 8;
        /// `flush_events.request_flush` (draft): call `flush` on the plugin's flush events, or `process`.
        #[cfg(feature = "unstable-drafts")]
        const FLUSH_EVENTS = 16;
    }
}

bitflags! {
    /// The host extensions whose duty is the app's alone, which [`Host::offer`] offers to plugins.
    ///
    /// An extension that carries a fact has its own builder ([`Host::offer_audio_ports`], [`Host::offer_note_ports`]).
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
        /// ([`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info)).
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
        /// `clap.timer-support`: schedule the timers in [`Plugin::timers`](crate::plugin::Plugin::timers)
        /// after [`Changed::TIMERS`], and call
        /// [`on_timer`](crate::ext::timer_support::PluginTimerSupport::on_timer) when one is due.
        const TIMER_SUPPORT = 4096;
        /// `clap.posix-fd-support` (unix only; a no-op elsewhere): watch the descriptors in
        /// `Plugin::fds` after [`Changed::FDS`], and call `on_fd` when one is ready.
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
        /// `timer_support.register_timer` or `unregister_timer`: read [`Plugin::timers`](crate::plugin::Plugin::timers)
        /// again.
        const TIMERS = 512;
        /// `posix_fd_support.register_fd`, `modify_fd` or `unregister_fd`: read `Plugin::fds` again
        /// (unix).
        const FDS = 1024;
        /// `gui.resize_hints_changed`: read the plugin's
        /// [`resize_hints`](crate::ext::gui::PluginGui::resize_hints) again.
        const GUI_RESIZE_HINTS = 2048;
        /// `params_origin.changed` (draft): read the parameters' origins again.
        #[cfg(feature = "unstable-drafts")]
        const PARAMS_ORIGIN = 4096;
    }
}

/// What a plugin asked of the app, in order: the calls that carry data whose order matters, read with
/// [`Plugin::next_host_event`](crate::plugin::Plugin::next_host_event).
///
/// The queue is bounded ([`Host::with_command_capacity`], each plugin reserves that many slots when it is
/// made): a command made while it is full is lost, and counted in
/// [`Plugin::host_events_lost`](crate::plugin::Plugin::host_events_lost). A capacity of 0 loses every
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
    /// ([`from_location`](crate::ext::preset_load::PluginPresetLoad::from_location) failed).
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
    /// [`set_directory`](crate::ext::resource_directory::PluginResourceDirectory::set_directory).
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

/// What a plugin told the host since the last [`take_notices`](crate::plugin::Plugin::take_notices).
///
/// A notice is a level, not a count: raising one twice before a take is one notice.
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
    /// [`Cookie`](crate::events::Cookie) issued before it, even while the plugin is active (a cookie that
    /// arrives null is always safe; the app re-reads the parameters).
    pub params: ParamRescan,
    /// `remote_controls.suggest_page`: the id of the page the plugin suggested last, because it is what the
    /// user is editing in the plugin's GUI. A call with `CLAP_INVALID_ID` is not a page and is ignored.
    pub suggest_page: Option<Id>,
    /// What the plugin asked of its gui off the main thread, and `closed`.
    pub gui: GuiNotices,
    /// `param_hovered.update` (draft): the last call. `Some(None)` is a call with `CLAP_INVALID_ID`, nothing
    /// is hovered; `None` is no call.
    #[cfg(feature = "unstable-drafts")]
    pub hovered: Option<Option<ParamId>>,
    /// `mini_curve_display.changed` (draft): the flags of every call, ORed.
    #[cfg(feature = "unstable-drafts")]
    pub mini_curve: crate::ext::mini_curve_display::MiniCurveChanged,
    /// `mini_curve_display.set_dynamic` (draft): the last call; `None` is no call.
    #[cfg(feature = "unstable-drafts")]
    pub mini_curve_dynamic: Option<bool>,
    /// `triggers.rescan` (draft): the flags of every call, ORed. A [`TriggerRescan::ALL`] has also
    /// invalidated every trigger [`Cookie`](crate::events::Cookie) issued before it.
    ///
    /// [`TriggerRescan::ALL`]: crate::ext::triggers::TriggerRescan::ALL
    #[cfg(feature = "unstable-drafts")]
    pub triggers: crate::ext::triggers::TriggerRescan,
}

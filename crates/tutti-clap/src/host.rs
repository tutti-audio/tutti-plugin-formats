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
pub const DEFAULT_LOG_CAPACITY: usize = 64;
/// The most messages [`Host::with_log_capacity`] may ask for: the ring is allocated whole.
pub const MAX_LOG_CAPACITY: usize = 65_536;
/// The most bytes of one `clap.log` message: a longer one is counted lost.
pub const MAX_LOG_MESSAGE_BYTES: usize = 1024;

/// The default most bytes of plugin data one queued command may copy:
/// [`Host::with_max_command_bytes`], 64 KiB.
pub const DEFAULT_MAX_COMMAND_BYTES: usize = 64 * 1024;

/// The default input-event capacity of a flush on an inactive plugin: 64 events and no raw payload
/// bytes ([`Host::with_flush_capacity`]).
pub const DEFAULT_FLUSH_CAPACITY: EventCapacity = EventCapacity {
    count: 64,
    raw_bytes: 0,
};

pub(crate) type Notify = Arc<dyn Fn(InstanceId) + Send + Sync>;

/// Your program, as plugins see it: its name, and what it can do for them.
///
/// Make one with [`new`](Self::new), add to it with the `with_*` methods, then pass it to
/// [`PluginFactory::create_plugin`](crate::PluginFactory::create_plugin). Each plugin made with it
/// is told its name and which host extensions it offers.
///
/// It is made on the main thread and never leaves it (`!Send`), so every plugin of one `Host`
/// shares one main thread. It is also `!Sync`.
///
/// # Examples
///
/// A host that wakes your loop when a plugin raises a notice, and offers to act on parameter and
/// state changes:
///
/// ```
/// use std::sync::mpsc;
///
/// use tutti_clap::{AudioPortsRescan, EventCapacity, Host, HostExtensions, NoteDialects};
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// // The marker proves this is the main thread: make it where your main-thread code starts.
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let (wake, woken) = mpsc::sync_channel(1);
/// let host = Host::new(main, "my-host", "0.1")?
///     .with_vendor("me")?
///     .with_url("https://example.com")?
///     // May run on the audio thread: `try_send` neither allocates nor waits.
///     .with_notify(move |plugin| {
///         let _ = wake.try_send(plugin);
///     })
///     .with_extensions(HostExtensions::PARAMS | HostExtensions::STATE)
///     .with_audio_ports(AudioPortsRescan::NAMES)
///     .with_note_ports(NoteDialects::CLAP | NoteDialects::MIDI)
///     .with_command_capacity(64)
///     .with_log_capacity(128)
///     .with_max_command_bytes(16 * 1024)
///     .with_flush_capacity(EventCapacity::new(32, 0));
///
/// # drop((host, woken));
/// # Ok(())
/// # }
/// ```
///
/// # Reading what plugins tell you
///
/// A plugin tells its host things: "call me back on the main thread", "my latency changed", "read
/// my parameters again". CLAP delivers these as host callbacks. The binding runs none of your code
/// in them: it **records** each call, and you **read** the record after the call returns.
///
/// There are two kinds of record:
///
/// - **Notices** ([`Notices`], read by [`Plugin::take_notices`](crate::Plugin::take_notices)) say
///   that something needs attention: [`Requests`], [`Changed`] and the flags of a rescan. Raising
///   one twice before you read it is one notice, and raising never waits. A take clears what it
///   returns, except [`Requests::CALLBACK`], which every take returns until
///   [`Plugin::on_main_thread`](crate::Plugin::on_main_thread) is called.
/// - **Commands** ([`HostEvent`], read by [`Plugin::host_events`](crate::Plugin::host_events))
///   carry data whose order matters. They go in a queue of [`Host::with_command_capacity`] slots. A
///   command made while it is full is **lost** and counted in
///   [`Counts::host_events_lost`](crate::Counts::host_events_lost).
///
/// A [`Host::with_notify`] wake says that a notice was raised off the main thread. It fires at most
/// once between two takes. It may run on the audio thread (a plugin asks for a callback or for
/// processing from inside `process`), so it must not allocate, lock or wait.
///
/// A notice raised on the main thread has no wake: read after your call returns. The one exception
/// is a request for a callback made inside [`on_main_thread`](crate::Plugin::on_main_thread), which
/// wakes when that call returns.
///
/// So **after every call into the plugin on the main thread, after every block**, and when the wake
/// fires:
///
/// 1. [`take_notices`](crate::Plugin::take_notices), and act on what it names;
/// 2. on [`Requests::CALLBACK`], call [`on_main_thread`](crate::Plugin::on_main_thread);
/// 3. read [`host_events`](crate::Plugin::host_events) and
///    [`plugin_logs`](crate::Plugin::plugin_logs) until they return `None` (a log message raises no
///    wake).
///
/// In code:
///
/// ```
/// use tutti_clap::{Changed, HostEvent, Notices, Requests};
/// use tutti_clap::{Plugin, State};
///
/// /// What an app does when the plugin's wake fires, or after a call into the plugin.
/// fn poll<S: State>(plugin: &mut Plugin<S>) -> Notices {
///     let notices = plugin.take_notices();
///     if notices.requests.contains(Requests::CALLBACK) {
///         plugin.on_main_thread();
///     }
///     if notices.changed.contains(Changed::STATE_DIRTY) {
///         // `Host::offer(HostExtensions::STATE)` promised this: save the state again.
///     }
///     for event in plugin.host_events() {
///         match event {
///             HostEvent::ParamsClear { param_id, flags } => {
///                 println!("clear {flags:?} of {param_id:?}")
///             }
///             // `HostEvent` is `#[non_exhaustive]`, and a variant exists only for a duty the app offered.
///             _ => {}
///         }
///     }
///     for log in plugin.plugin_logs() {
///         println!("{:?}: {}", log.severity, log.text);
///     }
///     // What else a plugin lost is a count, not an event.
///     let _lost = plugin.counts().host_events_lost;
///     notices
/// }
/// # let _ = poll::<tutti_clap::Inactive>;
/// ```
///
/// # Where each thing arrives
///
/// | Plugin said | Carrier | The app reads it with |
/// |---|---|---|
/// | restart, process, callback, params flush | level: [`Requests`] in [`Notices`] | [`Plugin::take_notices`](crate::Plugin::take_notices) |
/// | latency, tail, state, timers, ... changed | level: [`Changed`] in [`Notices`] | the same |
/// | a rescan of audio ports, note ports, parameters | level: the flags ORed in [`Notices`] | the same |
/// | `params.clear`, preset results, drafts' undo and transport requests | ordered queue: [`HostEvent`] | [`Plugin::host_events`](crate::Plugin::host_events) |
/// | a gui, context-menu or thread-pool request that needs an answer | a trait the app registered: [`HostGui`], [`HostContextMenu`], [`HostThreadPool`] | called by the binding on the thread CLAP names |
/// | a log message | ordered queue, of fixed slots: [`PluginLog`] | [`Plugin::plugin_logs`](crate::Plugin::plugin_logs), [`Plugin::close`](crate::Plugin::close), [`Error::plugin_logs`] |
///
/// # What is offered
///
/// [`Host::with_extensions`] and the other `with_*` methods tell a plugin what your program can do.
/// **Offering is a promise**: a plugin told that timers exist waits to be called. Each
/// [`HostExtensions`] flag says what you must then do. An extension you do not offer is answered
/// `null`.
///
/// These are always offered, because the binding does their work:
///
/// | Extension | What the plugin gets |
/// |---|---|
/// | `clap.log` | its messages are stored for [`Plugin::plugin_logs`](crate::Plugin::plugin_logs) |
/// | `clap.thread-check` | `is_main_thread` is true on the plugin's main thread (also while that thread has the role offline, where both answers are true); `is_audio_thread` is true on the thread that has the plugin's [`AudioThread`](crate::AudioThread), and on the main thread while it takes the role to deactivate |
/// | `clap.event-registry` | the id of an event space by name: `clap.core` is space 0, and with the drafts, the draft event spaces; any other name answers `false` and `UINT16_MAX` |
/// | `clap.background-progress` (drafts) | the progress and cancel of a background job |
///
/// Some calls of a plugin need an answer at once. For those you implement a trait ([`HostGui`],
/// [`HostContextMenu`], [`HostThreadPool`] and, with the drafts, the tuning traits) and register it
/// with a `with_*` method. Each runs on the thread CLAP gives it, which the trait's page names. A
/// [`HostGui`] call made while another is running is answered `false`.
///
/// The binding logs nothing itself. A message the plugin logs, from any thread, is a [`PluginLog`]
/// that waits until you take it with [`Plugin::plugin_logs`](crate::Plugin::plugin_logs) or get it
/// from [`Plugin::close`](crate::Plugin::close) ([`PluginClosed`](crate::PluginClosed)). Logging
/// never allocates, locks or waits.
///
/// A message logged while the slots are full, or longer than [`MAX_LOG_MESSAGE_BYTES`], is counted
/// lost. A null or non-UTF-8 one is refused. Both are in
/// [`Counts::plugin_logs_lost`](crate::Counts::plugin_logs_lost). What a plugin logged while
/// [`create_plugin`](crate::PluginFactory::create_plugin) failed is on the error
/// ([`Error::plugin_logs`]). Dropping a plugin drops the messages you have not taken.
///
/// # Threads it may move between
///
/// A `Host` stays on the main thread:
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_clap::Host>();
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
    /// Creates a host called `name` at `version`, with no vendor and no url.
    ///
    /// These are `clap_host`'s mandatory `name` and `version`. `main` proves that this is the main
    /// thread.
    ///
    /// Every builder method is `with_x`: it sets a value, or offers a host extension to the
    /// plugins, draft or not.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidInput`] if `name` or `version` has a NUL byte.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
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
    /// Returns [`ErrorKind::InvalidInput`] if `vendor` has a NUL byte.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    pub fn with_vendor(mut self, vendor: &str) -> Result<Host, Error> {
        self.vendor = Some(c_string(vendor)?);
        Ok(self)
    }

    /// Sets the url the plugins are told (`clap_host`'s `url`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidInput`] if `url` has a NUL byte.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    pub fn with_url(mut self, url: &str) -> Result<Host, Error> {
        self.url = Some(c_string(url)?);
        Ok(self)
    }

    /// Sets a function to call when a plugin raises a notice off the main thread.
    ///
    /// It is called with the plugin's id after a notice is raised, at most once between two
    /// [`take_notices`](crate::Plugin::take_notices). It is also called, on the main thread, when a
    /// plugin asks for another [`on_main_thread`](crate::Plugin::on_main_thread) from inside one.
    ///
    /// `f` may run on the audio thread (`request_process` and `request_callback` come from
    /// `process`), so it must not allocate, lock or wait: unpark a thread, or write an eventfd. A
    /// panic in `f` is caught and counted in [`Counts::panics`](crate::Counts::panics).
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_notify(mut self, f: impl Fn(InstanceId) + Send + Sync + 'static) -> Host {
        self.notify = Some(Arc::new(f));
        self
    }

    /// Sets how many commands each plugin can queue before you take them (default
    /// [`DEFAULT_COMMAND_CAPACITY`]).
    ///
    /// The queue has [`HostEvent`]s. A command made while it is full is lost and counted in
    /// [`host_events_lost`](crate::Counts::host_events_lost), and a capacity of 0 loses every
    /// command. Each plugin reserves that many slots when it is made, so a larger value costs
    /// memory per plugin. Size it for the most commands (`params.clear`, preset notices) you let
    /// pile up between two polls.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_command_capacity(mut self, capacity: usize) -> Host {
        self.command_capacity = capacity;
        self
    }

    /// Sets how many log messages each plugin can store before you take them (default
    /// [`DEFAULT_LOG_CAPACITY`]).
    ///
    /// You take them with [`plugin_logs`](crate::Plugin::plugin_logs). Each is a slot of
    /// [`MAX_LOG_MESSAGE_BYTES`] bytes, all allocated when the plugin is made, so that logging
    /// never allocates: the default takes about 80 KiB a plugin. A message logged while the ring is
    /// full is lost and counted in [`plugin_logs_lost`](crate::Counts::plugin_logs_lost). Above
    /// [`MAX_LOG_CAPACITY`], [`create_plugin`](crate::PluginFactory::create_plugin) is refused.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_log_capacity(mut self, capacity: usize) -> Host {
        self.log_capacity = capacity;
        self
    }

    /// Sets the most bytes of plugin data one queued command may copy (default
    /// [`DEFAULT_MAX_COMMAND_BYTES`]).
    ///
    /// Such data is a webview message, an undo change's name and delta, or a preset location's
    /// strings. A plugin call past it is refused (it answers false where CLAP lets it) and counted
    /// in [`host_events_lost`](crate::Counts::host_events_lost); nothing is copied for it.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_max_command_bytes(mut self, bytes: usize) -> Host {
        self.max_command_bytes = bytes;
        self
    }

    /// Sets how many events a [`flush`](crate::PluginParams::flush) of an inactive plugin may take
    /// (default
    /// [`DEFAULT_FLUSH_CAPACITY`]: 64 events and no raw payload bytes).
    ///
    /// A *flush* delivers parameter changes without processing audio. Its memory is reserved when
    /// the plugin is made. A flush on an activation uses the activation's capacity instead.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_flush_capacity(mut self, capacity: EventCapacity) -> Host {
        self.flush_capacity = capacity;
        self
    }

    /// Offers host extensions to the plugins: each flag is a job you agree to do.
    ///
    /// `get_extension` answers null for an extension that needs an offer and was not given one.
    /// Offering one promises the plugin that you act on it (you read the parameters again after
    /// [`Notices::params`], say). Each call adds to what was offered before.
    ///
    /// `clap.log`, `clap.thread-check` and `clap.event-registry` (and, with the `unstable-drafts`
    /// feature, `clap.background-progress`) are always offered and are not flags. A plugin's log
    /// messages, from any thread, are values you take with
    /// [`plugin_logs`](crate::Plugin::plugin_logs).
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_extensions(mut self, extensions: HostExtensions) -> Host {
        self.extensions |= extensions;
        self
    }

    /// Offers `clap.audio-ports` and says which rescans you carry out.
    ///
    /// `is_rescan_flag_supported` answers true for exactly these. What a plugin asks arrives in
    /// [`Notices::audio_ports`].
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_audio_ports(mut self, rescans: AudioPortsRescan) -> Host {
        self.audio_rescans = Some(rescans);
        self
    }

    /// Offers `clap.note-ports` and says which note *dialects* (ways of encoding notes) you can
    /// send.
    ///
    /// `supported_dialects` answers with them. What a plugin asks arrives in
    /// [`Notices::note_ports`].
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_note_ports(mut self, dialects: NoteDialects) -> Host {
        self.note_dialects = Some(dialects);
        self
    }

    /// Offers `clap.gui` and registers your answers to a plugin's requests about its window:
    /// [`HostGui`].
    ///
    /// One object serves every plugin made with this host; each call names its plugin.
    /// `resize_hints_changed` and `closed` arrive in [`Notices::gui`] and
    /// [`Changed::GUI_RESIZE_HINTS`].
    ///
    /// # Examples
    ///
    /// See the [`HostGui`] page.
    #[must_use]
    pub fn with_gui(mut self, gui: impl HostGui + 'static) -> Host {
        self.gui = Some(Rc::new(RefCell::new(gui)));
        self
    }

    /// Offers `clap.context-menu/1` and registers your side of the right-click menu:
    /// [`HostContextMenu`].
    ///
    /// # Examples
    ///
    /// See the [`HostContextMenu`] page.
    #[must_use]
    pub fn with_context_menu(mut self, menu: impl HostContextMenu + 'static) -> Host {
        self.context_menu = Some(Rc::new(RefCell::new(menu)));
        self
    }

    /// Offers `clap.thread-pool` and registers your worker threads: [`HostThreadPool`].
    ///
    /// It is called on the audio thread.
    ///
    /// # Examples
    ///
    /// See the [`HostThreadPool`] page.
    #[must_use]
    pub fn with_thread_pool(mut self, pool: impl HostThreadPool + 'static) -> Host {
        self.thread_pool = Some(Arc::new(pool));
        self
    }

    /// Offers `clap.resource-directory/1` for the directory accesses in `accesses`; an empty set
    /// offers nothing. A plugin's request for another access is answered false and is not queued
    /// (it is not a loss: the app never offered it); the ones you offered arrive as
    /// [`HostEvent::RequestDirectory`] and [`HostEvent::ReleaseDirectory`].
    ///
    /// # Examples
    ///
    /// See the [resource directory examples](crate::PluginResourceDirectory).
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn with_resource_directories(
        mut self,
        accesses: crate::ext::resource_directory::DirectoryAccesses,
    ) -> Host {
        self.resource_directories = accesses;
        self
    }

    /// Offers `clap.scratch-memory/1` and lends every plugin made with this host the app's pool;
    /// see [scratch memory examples](crate::ScratchPool).
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn with_scratch(mut self, pool: crate::ext::scratch_memory::ScratchPool) -> Host {
        self.scratch = Some(pool);
        self
    }

    /// Offers `clap.tuning/2` and registers the app's two halves of it: the audio thread's
    /// [`HostTuning`](crate::HostTuning) and the main thread's
    /// [`HostTuningPool`](crate::HostTuningPool).
    ///
    /// # Examples
    ///
    /// See the [tuning examples](crate::HostTuning).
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

/// What the plugin says is under the mouse pointer (`param_hovered.update`, draft).
///
/// This is CLAP's `param-hovered.h`. Use it to highlight your own control for the parameter under
/// the mouse, or to show a help line for it. It arrives in [`Notices::hovered`].
///
/// # Examples
///
/// ```no_run
/// use tutti_clap::{Hover, Inactive, Plugin};
///
/// fn hovered(plugin: &Plugin<Inactive>) -> Option<Hover> {
///     plugin.take_notices().hovered
/// }
/// # let _ = hovered;
/// ```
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
    /// What a plugin asks of you through `clap_host` itself (host.h).
    ///
    /// # Acting on them
    ///
    /// What to do for each [`Requests`] flag:
    ///
    /// | Notice | What you do |
    /// |---|---|
    /// | `CALLBACK` | call [`on_main_thread`](Plugin::on_main_thread) on the main thread, once |
    /// | `RESTART` | deactivate and activate again, as below |
    /// | `PROCESS` | the plugin is asleep ([`ProcessStatus::Sleep`]) and wants blocks again: if you stopped calling it, start again |
    /// | `PARAMS_FLUSH` | the plugin has parameter changes to deliver: while active, *run a block* (a `Plugin<Active>` has no main-thread flush); while inactive, call [`PluginParams::flush`] |
    ///
    /// `deactivate` and `activate` consume the plugin, and the old [`Processor`] is on the audio
    /// thread. So store the plugin in an enum by state. Then get the `Processor` back,
    /// `deactivate`, read the ports again (they may have changed), `activate`, and hand the new
    /// `Processor` over. A failed call returns the plugin, so no branch loses it:
    ///
    /// ```no_run
    /// use tutti_clap::Error;
    /// use tutti_clap::EventCapacity;
    /// use tutti_clap::Requests;
    /// use tutti_clap::{Active, Inactive, Plugin, Processor};
    /// use tutti_clap::tutti_buffers::MaxBlock;
    /// use tutti_clap::tutti_units::{SampleRate, Samples};
    ///
    /// /// The plugin, in the state it is in. A transition takes it out by value and puts what comes back in.
    /// enum Slot {
    ///     Inactive(Plugin<Inactive>),
    ///     Active(Plugin<Active>),
    ///     /// Between two states, inside a transition.
    ///     Moving,
    /// }
    ///
    /// /// Restarts the plugin when it asked to.
    /// ///
    /// /// `end_audio` stops the audio thread's blocks and returns the `Processor` it had (a `join`);
    /// /// `start_audio` hands the new one over.
    /// fn restart_if_asked(
    ///     slot: &mut Slot,
    ///     rate: SampleRate,
    ///     max_block: MaxBlock,
    ///     end_audio: impl FnOnce() -> Processor,
    ///     start_audio: impl FnOnce(Processor),
    /// ) -> Result<(), Error> {
    ///     let Slot::Active(plugin) = std::mem::replace(slot, Slot::Moving) else {
    ///         return Ok(());
    ///     };
    ///     if !plugin.take_notices().requests.contains(Requests::RESTART) {
    ///         *slot = Slot::Active(plugin);
    ///         return Ok(());
    ///     }
    ///     let old = end_audio();
    ///     let mut inactive = match plugin.deactivate() {
    ///         Ok(inactive) => inactive,
    ///         Err(failed) => {
    ///             // Still active; the audio thread would need its `Processor` back to go on.
    ///             let (plugin, error) = failed.into_parts();
    ///             *slot = Slot::Active(plugin);
    ///             return Err(error);
    ///         }
    ///     };
    ///     drop(old); // on a control thread: the old activation is over
    ///     // Here: read `inactive.audio_ports()` again and size the buffers.
    ///     let _ = &mut inactive;
    ///     match inactive.activate::<f32>(rate, Samples::new(1), max_block, EventCapacity::new(64, 4096)) {
    ///         Ok((plugin, processor)) => {
    ///             *slot = Slot::Active(plugin);
    ///             start_audio(processor);
    ///             Ok(())
    ///         }
    ///         Err(failed) => {
    ///             let (plugin, error) = failed.into_parts();
    ///             *slot = Slot::Inactive(plugin); // retry later, or drop it
    ///             Err(error)
    ///         }
    ///     }
    /// }
    /// ```
    ///
    /// The `clap_realtime_host` example does this with a real audio thread (pass `restart` as its
    /// last argument).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Requests: u32 {
        /// `request_restart`: deactivate and activate the plugin.
        const RESTART = 1;
        /// `request_process`: the plugin wants `process` to be called (it is asleep).
        const PROCESS = 2;
        /// `request_callback`: call [`on_main_thread`](Plugin::on_main_thread). Every take says so
        /// until that call.
        const CALLBACK = 4;
        /// `params.request_flush`: call `flush` on the plugin's parameters, or `process`.
        const PARAMS_FLUSH = 8;
        /// `flush_events.request_flush` (draft): call `flush` on the plugin's flush events, or
        /// `process`.
        #[cfg(feature = "unstable-drafts")]
        const FLUSH_EVENTS = 16;
    }
}

bitflags! {
    /// The jobs you agree to do for plugins: [`Host::with_extensions`] offers them.
    ///
    /// An extension that carries a fact has its own builder ([`Host::with_audio_ports`],
    /// [`Host::with_note_ports`]).
    ///
    /// # What each flag asks of you
    ///
    /// An extension is offered by a flag here (a pure duty of yours), by a `with_*` method of
    /// [`Host`] that takes a fact ([`with_audio_ports`](Host::with_audio_ports),
    /// [`with_note_ports`](Host::with_note_ports)), or by one that registers a trait
    /// ([`with_gui`](Host::with_gui), [`with_context_menu`](Host::with_context_menu),
    /// [`with_thread_pool`](Host::with_thread_pool)).
    ///
    /// | Flag | The plugin may call | The app must |
    /// |---|---|---|
    /// | `PARAMS` | `rescan`, `clear`, `request_flush` | re-read the parameters after [`Notices::params`], clear what [`HostEvent::ParamsClear`] names, flush after [`Requests::PARAMS_FLUSH`] |
    /// | `AUDIO_PORTS_CONFIG`, `SURROUND`, `AMBISONIC` | `rescan`, `changed` | re-read after the matching [`Changed`] flag |
    /// | `LATENCY`, `TAIL` | `changed` | re-read after [`Changed::LATENCY`] (restart an active plugin) or [`Changed::TAIL`] |
    /// | `STATE` | `mark_dirty` | save again after [`Changed::STATE_DIRTY`] |
    /// | `NOTE_NAME`, `VOICE_INFO`, `REMOTE_CONTROLS` | `changed`, `suggest_page` | re-read after the flag; show [`Notices::suggest_page`] |
    /// | `PRESET_LOAD` | `on_error`, `loaded` | take [`HostEvent::PresetError`] and [`HostEvent::PresetLoaded`] |
    /// | `TIMER_SUPPORT`, `POSIX_FD_SUPPORT` | `register_timer`, `register_fd`, ... | schedule [`Plugin::timers`] / wait on `Plugin::fds` after [`Changed::TIMERS`] / [`Changed::FDS`], call `on_timer` / `on_fd` |
    /// | `TRACK_INFO` | `get` | give the track with [`Plugin::update_track_info`] |
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct HostExtensions: u32 {
        /// `clap.params`: re-read the parameters after [`Notices::params`], clear what
        /// [`HostEvent::ParamsClear`] names, and schedule a flush after [`Requests::PARAMS_FLUSH`].
        const PARAMS = 1;
        /// `clap.audio-ports-config`: rescan the configurations after
        /// [`Changed::AUDIO_PORTS_CONFIG`].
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
        /// `clap.remote-controls/2`: re-read the pages after [`Changed::REMOTE_CONTROLS`], and show
        /// the page [`Notices::suggest_page`] names.
        const REMOTE_CONTROLS = 1024;
        /// `clap.preset-load/2`: take [`HostEvent::PresetError`] and [`HostEvent::PresetLoaded`].
        const PRESET_LOAD = 2048;
        /// `clap.timer-support`: call [`Plugin::poll_timers`](Plugin::poll_timers) at the deadline
        /// of [`Plugin::timers`](Plugin::timers), read again after [`Changed::TIMERS`].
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
        /// `clap.webview/3` (draft): take [`HostEvent::WebviewMessage`], the plugin's messages to
        /// its page.
        #[cfg(feature = "unstable-drafts")]
        const WEBVIEW = 1 << 21;
    }
}

bitflags! {
    /// What a plugin says has changed, so that you read it again.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Changed: u32 {
        /// `surround.changed`: the channel map changed (the plugin is deactivated).
        const SURROUND = 1;
        /// `ambisonic.changed`: the ambisonic config changed (the plugin is deactivated).
        const AMBISONIC = 2;
        /// `audio_ports_config.rescan`: rescan the list of configurations.
        const AUDIO_PORTS_CONFIG = 4;
        /// `latency.changed`: read the latency again. The plugin says it from `activate`; if it is
        /// active, it also asks for a restart.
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
        /// `timer_support.register_timer` or `unregister_timer`: read
        /// [`Plugin::timers`](Plugin::timers) again.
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

/// One message a plugin wrote to its log (`clap.log`).
///
/// [`Plugin::plugin_logs`](crate::Plugin::plugin_logs) returns them.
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

/// One command a plugin gave you, in order.
///
/// These are the calls that carry data whose order matters.
/// [`Plugin::host_events`](crate::Plugin::host_events) returns them, and has an example.
///
/// The queue is bounded ([`Host::with_command_capacity`], each plugin reserves that many slots when
/// it is made): a command made while it is full is lost, and counted in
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
        /// The key within a container file, if the preset was in one; `None` too when the plugin's
        /// text was not UTF-8 (the binding never repairs it).
        load_key: Option<String>,
        /// The operating system's error, or 0 when there is none to give.
        os_error: i32,
        /// What went wrong; `None` when the plugin gave none or it was not UTF-8.
        message: Option<String>,
    },
    /// `preset_load.loaded`: the plugin loaded a preset by itself, which keeps the host's preset
    /// browser in step with the plugin's.
    PresetLoaded {
        /// The preset's location.
        location: PresetLocationOwned,
        /// The key within a container file, set when the preset was in one; `None` too when the
        /// plugin's text was not UTF-8.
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
    /// `resource_directory.release_directory` (draft): the plugin is done with a directory, so the
    /// app may clean it up.
    #[cfg(feature = "unstable-drafts")]
    ReleaseDirectory {
        /// Which directory.
        access: crate::ext::resource_directory::DirectoryAccess,
    },
    /// `webview.send` (draft): the plugin sent a message to its page; the app posts it to the page.
    #[cfg(feature = "unstable-drafts")]
    WebviewMessage(Vec<u8>),
}

/// What a plugin has told you since you last asked.
///
/// [`Plugin::take_notices`](crate::Plugin::take_notices) returns it. A notice is a level, not a
/// count: raising one twice before you take it is one notice. A take clears what it returns, except
/// [`Requests::CALLBACK`], which every take returns until
/// [`Plugin::on_main_thread`](crate::Plugin::on_main_thread) is called.
///
/// # Examples
///
/// ```
/// use tutti_clap::{Changed, Notices, Requests};
///
/// fn act(notices: Notices) {
///     if notices.requests.contains(Requests::RESTART) {
///         // deactivate and activate the plugin again
///     }
///     if notices.changed.contains(Changed::LATENCY) {
///         // read the latency again
///     }
/// }
/// assert!(Notices::default().is_empty());
/// act(Notices::default());
/// ```
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Notices {
    /// The plugin's requests of the host.
    pub requests: Requests,
    /// What the plugin said changed, to be re-read.
    pub changed: Changed,
    /// `audio_ports.rescan`: the flags of every call, ORed, exactly as the plugin sent them: a flag
    /// the host did not say it supports can appear, since the binding does not repair a plugin's
    /// call. A call with no flag raises nothing.
    pub audio_ports: AudioPortsRescan,
    /// `note_ports.rescan`: the flags of every call, ORed, exactly as the plugin sent them (see
    /// [`audio_ports`](Self::audio_ports)). A call with no flag raises nothing.
    pub note_ports: NotePortsRescan,
    /// `params.rescan`: the flags of every call, ORed. A [`ParamRescan::ALL`] has also invalidated
    /// every [`Cookie`](crate::Cookie) issued before it, even while the plugin is active (a cookie
    /// that arrives null is always safe; the app re-reads the parameters).
    pub params: ParamRescan,
    /// `remote_controls.suggest_page`: the id of the page the plugin suggested last, because it is
    /// what the user is editing in the plugin's GUI. A call with `CLAP_INVALID_ID` is not a page
    /// and is ignored.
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
    /// Returns `true` if nothing was raised.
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

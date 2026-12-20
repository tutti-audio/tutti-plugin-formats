//! `ivsthostapplication.h`, `ivstpluginterfacesupport.h` and the handler half of `ivsteditcontroller.h`: what
//! the host is to a plugin, and what the plugin asked of it.
//!
//! A plugin reaches the host through objects the binding implements. Three mechanisms:
//!
//! 1. **Recorded.** What the plugin said is kept for the app to read between blocks: levels in
//!    [`Notices`] ([`take_notices`](crate::plugin::Plugin::take_notices)), ordered commands as [`HostEvent`]s
//!    ([`host_events`](crate::plugin::Plugin::host_events)), the latest value of each edited parameter
//!    in [`Plugin::take_edits`](crate::plugin::Plugin::take_edits).
//! 2. **Answered by the binding**: `IHostApplication` (the host's name and `createInstance` of messages and
//!    attribute lists), `IPlugInterfaceSupport` and `IComponentHandlerSystemTime`.
//! 3. **Host traits** where the plugin needs the app's answer during its call (a view's `IPlugFrame`).
//!
//! A callback runs on the thread the plugin chose. A call that must be on the main thread and is not is
//! refused, not acted on, and counted in [`Counts::wrong_thread_calls`](crate::plugin::Counts::wrong_thread_calls); a call that
//! arrives while the app holds the state it needs is counted in
//! [`Counts::busy_calls`](crate::plugin::Counts::busy_calls); a command the queue could not
//! take is counted in [`Counts::host_events_lost`](crate::plugin::Counts::host_events_lost).
//!
//! ```no_run
//! # use tutti_vst3::host::{Host, HostExtensions};
//! # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
//! let host = Host::new(main, "my host")?
//!     .with_command_capacity(64)
//!     .with_extensions(HostExtensions::COMPONENT_HANDLER_2 | HostExtensions::UNIT_HANDLER);
//! # let _ = host;
//! # Ok(()) }
//! ```

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use bitflags::bitflags;
use tutti_param::ParamId;
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::Normalized;
use web_time::Instant;

use crate::bus::{Direction, MediaType};
use crate::error::{Call, Error, ErrorKind};
use crate::ext::context_menu::HostContextMenu;
use crate::ext::data_exchange::DataExchangeLimit;
use crate::ext::gui::{HostGui, ViewRect};
use crate::id::{ProgramListId, UnitId};
use crate::plugin::InstanceId;

pub(crate) type Notify = Arc<dyn Fn(InstanceId) + Send + Sync>;
pub(crate) type GuiHost = Rc<RefCell<dyn HostGui>>;
pub(crate) type MenuHost = Rc<RefCell<dyn HostContextMenu>>;

/// The default capacity of the command queue.
pub const DEFAULT_COMMAND_CAPACITY: usize = 256;
/// The default slack of the edit carrier beyond the plugin's parameter count.
pub const DEFAULT_EDIT_CAPACITY: usize = 16;

/// The host a plugin is made with: its name, and what the app offers.
///
/// Make it on the main thread, once for as many plugins as the app likes: each plugin made with it takes its
/// own copy of the settings. The host, and so every plugin made with it, is `!Send`.
///
/// # Examples
///
/// A host that wakes a thread when a plugin raises something, offers the interfaces its poll loop reads, and
/// keeps room for 64 commands:
///
/// ```no_run
/// use std::sync::mpsc;
/// use tutti_vst3::host::{Host, HostExtensions};
///
/// # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
/// let (wake, woken) = mpsc::sync_channel(1);
/// let host = Host::new(main, "my host")?
///     // The wake may run on any thread: a bounded `try_send` allocates, locks and waits for nothing.
///     .with_notify(move |instance| {
///         let _ = wake.try_send(instance);
///     })
///     .with_command_capacity(64)
///     .with_extensions(HostExtensions::COMPONENT_HANDLER_2 | HostExtensions::UNIT_HANDLER);
/// # let _ = (host, woken);
/// # Ok(()) }
/// ```
pub struct Host {
    pub(crate) name: String,
    pub(crate) notify: Option<Notify>,
    pub(crate) command_capacity: usize,
    pub(crate) edit_capacity: usize,
    pub(crate) extensions: HostExtensions,
    pub(crate) gui: Option<GuiHost>,
    pub(crate) context_menu: Option<MenuHost>,
    pub(crate) data_exchange_limit: DataExchangeLimit,
}

impl Host {
    /// A host named `name`, made on the main thread `main` proves. The name goes to
    /// `IHostApplication::getName` as at most 127 UTF-16 units.
    ///
    /// The builder methods follow one scheme: `with_x` sets a value (`with_extensions`, `with_gui` and
    /// `with_context_menu` offer host interfaces) and `x()` reads it back.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `name` is empty or does not fit `String128`.
    pub fn new(_main: MainThreadMarker, name: &str) -> Result<Host, Error> {
        let units = name.encode_utf16().count();
        if name.is_empty() || units > 127 {
            return Err(Error::new(
                Call::CreateHost,
                ErrorKind::InvalidInput,
                "the host's name is empty or longer than 127 UTF-16 units",
            ));
        }
        Ok(Host {
            name: name.to_owned(),
            notify: None,
            command_capacity: DEFAULT_COMMAND_CAPACITY,
            edit_capacity: DEFAULT_EDIT_CAPACITY,
            extensions: HostExtensions::empty(),
            gui: None,
            context_menu: None,
            data_exchange_limit: DataExchangeLimit::default(),
        })
    }

    /// Sets the wake the app gets when a plugin raises a notice, a command or an edit, whatever thread the
    /// raise ran on (an editor raises them from its own UI events on the main thread, outside any host call):
    /// `f` is called with the plugin's id after the raise, at most once between two drains
    /// ([`take_notices`](crate::plugin::Plugin::take_notices),
    /// [`host_events`](crate::plugin::Plugin::host_events) or
    /// [`take_edits`](crate::plugin::Plugin::take_edits)). A call from a thread the callback does not allow is refused
    /// and counted, and raises nothing.
    ///
    /// `f` may run on any thread, so it must not allocate, lock or wait: unpark a thread, write an eventfd.
    /// A panic in `f` is caught and counted in [`Counts::panics`](crate::plugin::Counts::panics).
    #[must_use]
    pub fn with_notify(mut self, f: impl Fn(InstanceId) + Send + Sync + 'static) -> Host {
        self.notify = Some(Arc::new(f));
        self
    }

    /// Sets the capacity of the main-thread command queue of each plugin made with this host (the default is
    /// [`DEFAULT_COMMAND_CAPACITY`]).
    ///
    /// A command made while the queue is full is lost and counted in
    /// [`Counts::host_events_lost`](crate::plugin::Counts::host_events_lost); with `0` every command is.
    #[must_use]
    pub fn with_command_capacity(mut self, capacity: usize) -> Host {
        self.command_capacity = capacity;
        self
    }

    /// Sets how many parameter ids beyond the plugin's own count the edit carrier of each plugin has room
    /// for (the default is [`DEFAULT_EDIT_CAPACITY`]): an edit of an id the carrier has no slot for is
    /// counted in [`Counts::edits_lost`](crate::plugin::Counts::edits_lost).
    #[must_use]
    pub fn with_edit_capacity(mut self, capacity: usize) -> Host {
        self.edit_capacity = capacity;
        self
    }

    /// Offers host interfaces: what `isPlugInterfaceSupported` says and what each face's calls do.
    ///
    /// Every face answers `queryInterface` whatever is offered; a face not offered answers each call as its
    /// header allows (`kNotImplemented`) and records nothing.
    #[must_use]
    pub fn with_extensions(mut self, extensions: HostExtensions) -> Host {
        self.extensions |= extensions;
        self
    }

    /// Registers the app's answers to a plugin's editor: the [`HostGui`] the plugin's `IPlugFrame` calls when
    /// it asks to resize its view. A plugin made with this host and no `HostGui` has its `resizeView` answered
    /// `kResultFalse`.
    ///
    /// The host, and so the plugins made with it, are `!Send`: the trait object lives on the main thread.
    #[must_use]
    pub fn with_gui(mut self, gui: impl HostGui + 'static) -> Host {
        self.gui = Some(Rc::new(RefCell::new(gui)));
        self
    }

    /// Registers the app's context menus: the [`HostContextMenu`] `IComponentHandler3::createContextMenu`
    /// calls. It offers [`HostExtensions::COMPONENT_HANDLER_3`].
    #[must_use]
    pub fn with_context_menu(mut self, menu: impl HostContextMenu + 'static) -> Host {
        self.context_menu = Some(Rc::new(RefCell::new(menu)));
        self.extensions |= HostExtensions::COMPONENT_HANDLER_3;
        self
    }

    /// The command queue's capacity.
    #[must_use]
    pub fn command_capacity(&self) -> usize {
        self.command_capacity
    }

    /// The edit carrier's slack.
    #[must_use]
    pub fn edit_capacity(&self) -> usize {
        self.edit_capacity
    }

    /// The host's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What is offered.
    #[must_use]
    pub fn extensions(&self) -> HostExtensions {
        self.extensions
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host")
            .field("name", &self.name)
            .field("extensions", &self.extensions)
            .field("gui", &self.gui.is_some())
            .field("context_menu", &self.context_menu.is_some())
            .field("data_exchange_limit", &self.data_exchange_limit)
            .finish_non_exhaustive()
    }
}

bitflags! {
    /// The host interfaces [`Host::with_extensions`] offers to plugins.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct HostExtensions: u32 {
        /// `IComponentHandler2`: read [`Changed::STATE_DIRTY`], [`HostEvent::OpenEditor`] and the group-edit
        /// events.
        const COMPONENT_HANDLER_2 = 1;
        /// `IComponentHandler3`: the plugin may ask for a context menu. [`Host::with_context_menu`] sets it.
        const COMPONENT_HANDLER_3 = 1 << 1;
        /// `IComponentHandlerBusActivation`: read [`HostEvent::RequestBusActivation`].
        const BUS_ACTIVATION = 1 << 2;
        /// `IProgress`: read [`HostEvent::ProgressStart`], `ProgressUpdate` and `ProgressFinish`.
        const PROGRESS = 1 << 3;
        /// `IUnitHandler` and `IUnitHandler2`: read [`Notices::unit`], [`Changed::UNIT_BY_BUS`] and
        /// [`HostEvent::ProgramListChange`].
        const UNIT_HANDLER = 1 << 4;
        /// `Linux::IRunLoop`, on Linux: the plugin's timers and descriptors are registered with the binding, and
        /// the app drives them with [`RunLoop`](crate::ext::run_loop::RunLoop). Without it the run loop's calls
        /// answer `kNotImplemented`.
        const RUN_LOOP = 1 << 5;
        /// `IDataExchangeHandler`: the host context answers it, and a plugin may open queues and send blocks to
        /// its controller; read [`Changed::DATA_BLOCKS`] and deliver them with
        /// [`Plugin::dispatch_data`](crate::plugin::Plugin::dispatch_data). Without it the interface is not
        /// answered at all, which is what makes the SDK's helper send its blocks as messages instead. See
        /// [`ext::data_exchange`](crate::ext::data_exchange).
        const DATA_EXCHANGE = 1 << 6;
        /// `IComponentHandlerSystemTime`.
        const SYSTEM_TIME = 1 << 7;
    }
}

bitflags! {
    /// What the plugin said changed, to be re-read.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Changed: u32 {
        /// `setDirty(true)`: the plugin's state differs from what was saved.
        const STATE_DIRTY = 1;
        /// `notifyUnitByBusChange`: the unit assignment of the buses changed.
        const UNIT_BY_BUS = 1 << 1;
        /// `notifyProgramListChange`: a program list changed (see [`HostEvent::ProgramListChange`]).
        const PROGRAM_LIST = 1 << 2;
        /// The plugin's timers changed (Linux; see [`RunLoop`](crate::ext::run_loop::RunLoop)): read the
        /// deadline again.
        const TIMERS = 1 << 3;
        /// The plugin's descriptors changed (Linux; see [`RunLoop`](crate::ext::run_loop::RunLoop)): watch
        /// them again.
        const FDS = 1 << 4;
        /// A plugin sent a data-exchange block (`freeBlock` with `sendToController`): deliver it with
        /// [`Plugin::dispatch_data`](crate::plugin::Plugin::dispatch_data) or
        /// [`Plugin::data_job`](crate::plugin::Plugin::data_job).
        const DATA_BLOCKS = 1 << 5;
    }
}

bitflags! {
    /// `restartComponent` flags (`RestartFlags`): unknown bits are kept.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct RestartFlags: u32 {
        /// Unload and reload the component (`kReloadComponent`).
        const RELOAD_COMPONENT = 1;
        /// Deactivate, ask the new bus configuration, adapt, reactivate (`kIoChanged`).
        const IO_CHANGED = 1 << 1;
        /// Invalidate value caches (`kParamValuesChanged`).
        const PARAM_VALUES_CHANGED = 1 << 2;
        /// Deactivate, reactivate, then ask the latency (`kLatencyChanged`).
        const LATENCY_CHANGED = 1 << 3;
        /// Invalidate parameter info caches (`kParamTitlesChanged`).
        const PARAM_TITLES_CHANGED = 1 << 4;
        /// Rebuild the MIDI controller mapping (`kMidiCCAssignmentChanged`).
        const MIDI_CC_ASSIGNMENT_CHANGED = 1 << 5;
        /// Re-read the note expression types (`kNoteExpressionChanged`).
        const NOTE_EXPRESSION_CHANGED = 1 << 6;
        /// Re-read the bus and channel names (`kIoTitlesChanged`).
        const IO_TITLES_CHANGED = 1 << 7;
        /// Deactivate, re-read the prefetchable support, reactivate (`kPrefetchableSupportChanged`).
        const PREFETCHABLE_SUPPORT_CHANGED = 1 << 8;
        /// Re-read the routing info (`kRoutingInfoChanged`).
        const ROUTING_INFO_CHANGED = 1 << 9;
        /// Re-read the key switches (`kKeyswitchChanged`).
        const KEYSWITCH_CHANGED = 1 << 10;
        /// Remap parameter ids (`kParamIDMappingChanged`).
        const PARAM_ID_MAPPING_CHANGED = 1 << 11;
    }
}

impl RestartFlags {
    /// The flags after which the plugin is to be deactivated and activated again.
    pub const REACTIVATE: RestartFlags = RestartFlags::RELOAD_COMPONENT
        .union(RestartFlags::IO_CHANGED)
        .union(RestartFlags::LATENCY_CHANGED)
        .union(RestartFlags::PREFETCHABLE_SUPPORT_CHANGED);
}

/// A kind of progress (`IProgress::ProgressType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ProgressKind {
    /// The plugin restores its state in the background (`AsyncStateRestoration`).
    AsyncStateRestoration,
    /// The plugin's UI works in the background, for instance loading a file (`UIBackgroundTask`).
    UiBackgroundTask,
    /// A kind this binding does not know; the raw number. The binding makes it with [`From<u32>`], which
    /// never gives this variant for `0` or `1`; an app that builds one by hand does the same.
    Other(u32),
}

impl From<u32> for ProgressKind {
    fn from(raw: u32) -> Self {
        match raw {
            0 => ProgressKind::AsyncStateRestoration,
            1 => ProgressKind::UiBackgroundTask,
            n => ProgressKind::Other(n),
        }
    }
}

/// The ordered commands a plugin gave the main thread.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostEvent {
    /// A gesture on a parameter starts (`beginEdit`).
    BeginEdit(ParamId),
    /// A gesture ends (`endEdit`); `last` is the parameter's value at that moment, when an edit was made.
    EndEdit {
        /// The parameter.
        id: ParamId,
        /// Its last value.
        last: Option<Normalized>,
    },
    /// `startGroupEdit`.
    StartGroupEdit,
    /// `finishGroupEdit`.
    FinishGroupEdit,
    /// `requestOpenEditor`: the plugin asks the app to open its editor of kind `name`.
    OpenEditor {
        /// The view type (`"editor"` by default).
        name: String,
    },
    /// `requestBusActivation`.
    RequestBusActivation {
        /// Audio or events.
        media: MediaType,
        /// Input or output.
        direction: Direction,
        /// The bus.
        index: u32,
        /// Whether to activate it.
        state: bool,
    },
    /// `IProgress::start`.
    ProgressStart {
        /// The id the plugin will update with.
        id: u64,
        /// What kind of progress.
        kind: ProgressKind,
        /// The description, when given.
        text: Option<String>,
    },
    /// `IProgress::update`.
    ProgressUpdate {
        /// The progress.
        id: u64,
        /// How far.
        value: Normalized,
    },
    /// `IProgress::finish`.
    ProgressFinish {
        /// The progress.
        id: u64,
    },
    /// `notifyProgramListChange`.
    ProgramListChange {
        /// The list.
        list: ProgramListId,
        /// The program, or `None` for all of them (`kAllProgramInvalid`).
        program: Option<u32>,
    },
}

/// What the plugin raised since the last [`take_notices`](crate::plugin::Plugin::take_notices): levels, so a
/// notice raised twice is one.
///
/// What the app does for each field is in the crate guide ("Acting on notices").
///
/// # Examples
///
/// ```
/// use tutti_vst3::host::{Notices, RestartFlags};
///
/// let none = Notices::default();
/// assert!(none.is_empty() && !none.needs_reactivation());
/// // A restart that only asks for a re-read does not deactivate the plugin.
/// assert!(!RestartFlags::PARAM_VALUES_CHANGED.intersects(RestartFlags::REACTIVATE));
/// assert!(RestartFlags::IO_CHANGED.intersects(RestartFlags::REACTIVATE));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Notices {
    /// `restartComponent`'s flags, ORed: the one reading of "the plugin asked for a restart".
    pub restart: RestartFlags,
    /// What the plugin said changed.
    pub changed: Changed,
    /// The latest `notifyUnitSelection`.
    pub unit: Option<UnitId>,
    /// The raw `tresult` of the latest `setActive(false)` the plugin refused (the platform's own value, as
    /// [`Error::tresult`](crate::Error::tresult) gives). The plugin was deactivated all the same:
    /// [`Plugin::deactivate`](crate::plugin::Plugin::deactivate) returned it set up. The call is the one of the
    /// field's name; [`Counts::deactivate_refusals`](crate::plugin::Counts::deactivate_refusals) counts them.
    pub deactivate_refused: Option<i32>,
    /// The latest size the plugin's editor asked for (`IPlugFrame::resizeView`) from a thread other than the
    /// main thread, where the host answered `kResultFalse` and did not resize. The app that wants the editor
    /// to have it applies it on the main thread with
    /// [`PluginGui::set_size`](crate::ext::gui::PluginGui::set_size) (after
    /// [`adjust_size`](crate::ext::gui::PluginGui::adjust_size) if it constrains the size). A request on the
    /// main thread goes to [`HostGui::resize_view`] instead. The carrier never waits: a request that finds it
    /// held is dropped and counted in [`Counts::view_resizes_lost`](crate::plugin::Counts::view_resizes_lost).
    pub view_resize: Option<ViewRect>,
}

impl Notices {
    /// Whether the plugin is to be deactivated and activated again: [`RestartFlags::REACTIVATE`].
    #[must_use]
    pub fn needs_reactivation(&self) -> bool {
        self.restart.intersects(RestartFlags::REACTIVATE)
    }

    /// Whether anything was raised.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Notices::default()
    }
}

/// The clock `getSystemTime` answers: nanoseconds on a monotonic clock since the first call in this process.
///
/// It is `web_time::Instant`, the clock of the run loop, so the crate reads one clock.
#[must_use]
pub fn system_time() -> i64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let epoch = EPOCH.get_or_init(Instant::now);
    i64::try_from(epoch.elapsed().as_nanos()).unwrap_or(i64::MAX)
}

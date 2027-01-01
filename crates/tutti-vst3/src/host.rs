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
pub(crate) type EditStamp = Arc<dyn Fn(InstanceId) -> u64 + Send + Sync>;
pub(crate) type GuiHost = Rc<RefCell<dyn HostGui>>;
pub(crate) type MenuHost = Rc<RefCell<dyn HostContextMenu>>;

/// How many commands the queue of each plugin has room for, unless
/// [`Host::with_command_capacity`] says otherwise.
pub const DEFAULT_COMMAND_CAPACITY: usize = 256;
/// How many parameter ids beyond the plugin's own count have room for an edit, unless
/// [`Host::with_edit_capacity`] says otherwise.
pub const DEFAULT_EDIT_CAPACITY: usize = 16;

/// Your application, as a plugin sees it: its name, and what it offers to plugins.
///
/// A *host* is the program that loads plugins and runs them. Make one `Host` on the main thread and
/// use it for as many plugins as you like. Each plugin takes its own copy of the settings. The
/// `Host`, and so every plugin made with it, is `!Send`.
///
/// # Offering is a promise
///
/// The `with_` methods that offer an interface tell a plugin that it exists. A plugin told that a
/// run loop exists registers timers and waits for them to fire. So each flag of
/// [`HostExtensions`] says what your app then reads and does.
///
/// # Which threads a plugin may call from
///
/// Plugins commonly break VST 3's thread annotations. A plugin may call a host callback on any
/// thread. The binding *records* what it can from any thread: raising a notice is a wait-free
/// atomic write. The host context's `createInstance`, the view frame and the other `[UI-thread]`
/// callbacks run only on the plugin's main thread, outside a block.
///
/// A call from another thread, or from inside `process` on the offline path where the main thread
/// also has the audio role, is refused with the interface's own refusal (`kResultFalse`, or a null
/// object). It is counted in [`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls):
/// such a plugin has a bug. Your own calls to [`host_events`](crate::Plugin::host_events) and
/// [`take_edits`](crate::Plugin::take_edits) are main-thread calls whatever role the thread also
/// has, and are never counted.
///
/// `IComponentHandler` and `IComponentHandler2` are `[UI-thread]` too, yet are taken from any
/// thread but a real-time one, as other hosts take them. A JUCE plugin on Linux with no editor open
/// runs its messages on a thread of its own, and reports latency changes and edits from there. A
/// restart and a changed state are notices at once. An edit or a command waits, in order, for the
/// main thread's next `host_events` or `take_edits`, within the same capacities. From `process`
/// they are refused and counted.
///
/// The other exceptions are the calls VST 3 puts on the audio thread (the data-exchange
/// `lockBlock` and `freeBlock`, answered on the thread that has the role) and a view's
/// `resizeView`, which off the main thread is refused and counted.
///
/// # How a plugin reaches the host
///
/// A plugin reaches the host through objects the binding implements, in three ways:
///
/// 1. **Recorded.** What the plugin said is kept for your app to read between blocks: levels in
///    [`Notices`] ([`take_notices`](crate::Plugin::take_notices)), ordered commands as
///    [`HostEvent`]s ([`host_events`](crate::Plugin::host_events)), and the latest value of each
///    edited parameter in [`take_edits`](crate::Plugin::take_edits).
/// 2. **Answered by the binding**: `IHostApplication` (the host's name, and `createInstance` of
///    messages and attribute lists), `IPlugInterfaceSupport` and `IComponentHandlerSystemTime`.
/// 3. **Host traits**, where the plugin needs your answer during its call (such as
///    [`HostGui`] for a view's `IPlugFrame`).
///
/// A callback runs on the thread the plugin chose. One that must be on the main thread and is not
/// is refused and counted in [`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls). One
/// that arrives while your app holds the state it needs is counted in
/// [`Counts::busy_calls`](crate::Counts::busy_calls), and a command the queue could not take in
/// [`Counts::host_events_lost`](crate::Counts::host_events_lost).
///
/// The headers are `ivsthostapplication.h`, `ivstpluginterfacesupport.h` and the handler half of
/// `ivsteditcontroller.h`.
///
/// # Examples
///
/// Setting a host up and reading the settings back:
///
/// ```
/// use tutti_vst3::{DEFAULT_COMMAND_CAPACITY, Host, HostContextMenu, HostExtensions, HostGui};
/// use tutti_vst3::{HostMenu, InstanceId, ViewRect};
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
///
/// /// Lets a plugin resize its window.
/// struct Windows;
/// impl HostGui for Windows {
///     fn resize_view(&mut self, _plugin: InstanceId, _size: ViewRect) -> bool {
///         true // resize the window here
///     }
/// }
///
/// /// Offers no context menu.
/// struct Menus;
/// impl HostContextMenu for Menus {
///     fn create_menu(&mut self, _: InstanceId, _: Option<ParamId>) -> Option<Box<dyn HostMenu>> {
///         None
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let host = Host::new(main, "my host")?;
/// assert_eq!(host.command_capacity(), DEFAULT_COMMAND_CAPACITY);
///
/// let host = host
///     .with_command_capacity(64)
///     .with_edit_capacity(4)
///     .with_extensions(HostExtensions::UNIT_HANDLER)
///     .with_gui(Windows)
///     .with_context_menu(Menus);
/// assert_eq!(host.name(), "my host");
/// assert_eq!(host.command_capacity(), 64);
/// assert_eq!(host.edit_capacity(), 4);
/// // Registering context menus offers their interface.
/// assert!(host.extensions().contains(HostExtensions::COMPONENT_HANDLER_3));
/// assert!(host.extensions().contains(HostExtensions::UNIT_HANDLER));
/// # Ok(())
/// # }
/// ```
///
/// A host that wakes a thread when a plugin raises something:
///
/// ```no_run
/// use std::sync::mpsc;
/// use tutti_vst3::{Host, HostExtensions};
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
    pub(crate) edit_stamp: Option<EditStamp>,
    pub(crate) command_capacity: usize,
    pub(crate) edit_capacity: usize,
    pub(crate) extensions: HostExtensions,
    pub(crate) gui: Option<GuiHost>,
    pub(crate) context_menu: Option<MenuHost>,
    pub(crate) data_exchange_limit: DataExchangeLimit,
}

impl Host {
    /// Creates a host named `name`, on the main thread that `_main` proves.
    ///
    /// The name goes to the plugin (`IHostApplication::getName`) as at most 127 UTF-16 units.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] if `name` is empty or does not fit `String128`.
    ///
    /// See [`Host`] for an example.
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
            edit_stamp: None,
            command_capacity: DEFAULT_COMMAND_CAPACITY,
            edit_capacity: DEFAULT_EDIT_CAPACITY,
            extensions: HostExtensions::empty(),
            gui: None,
            context_menu: None,
            data_exchange_limit: DataExchangeLimit::default(),
        })
    }

    /// Sets the function that is called when a plugin has something for your app to read.
    ///
    /// A *notice*, a command or a parameter edit that a plugin raises is recorded, and `f` is
    /// called with the plugin's id to say so. It is called at most once between two reads
    /// ([`take_notices`](crate::Plugin::take_notices), [`host_events`](crate::Plugin::host_events)
    /// or [`take_edits`](crate::Plugin::take_edits)).
    ///
    /// Nearly every raise happens on the main thread, from the plugin's editor or inside a call
    /// your app made. A plugin's own threads may raise too, and `f` then runs on them. A call from
    /// a thread the callback does not allow is refused and counted, and raises nothing.
    ///
    /// `f` may run on any thread, including the audio thread (a data block sent from `process`). So
    /// it must not allocate, lock or wait: unpark a thread, or write an eventfd. A panic in `f` is
    /// caught and counted in [`Counts::panics`](crate::Counts::panics).
    ///
    /// Once the plugin has ended ([`Plugin::close`](crate::Plugin::close) returned `Ok`, or its drop
    /// tore it down), no call of `f` starts for it, whatever the plugin does with what it kept. One
    /// that a thread of the plugin's own had already begun may still be running, or about to run,
    /// as that returns.
    ///
    /// **Do not wait for `f`, or what it captured, to be dropped** as a sign that a plugin has
    /// ended: `close` returning `Ok`, or a drop that tore the plugin down, is the sign. While a
    /// plugin holds a count on an object it was lent, such as the editor's frame or a context menu,
    /// also after its end, that object is never freed and neither is `f`, so a captured channel
    /// sender never disconnects and a captured [`Arc`](std::sync::Arc) keeps its count
    /// ([`Counts`](crate::Counts#objects-lent-to-a-plugin)).
    ///
    /// See [`Host`] for an example.
    #[must_use]
    pub fn with_notify(mut self, f: impl Fn(InstanceId) + Send + Sync + 'static) -> Host {
        self.notify = Some(Arc::new(f));
        self
    }

    /// Sets a function that stamps each parameter edit as the plugin makes it.
    ///
    /// Your app reads edits later than the plugin makes them, so the read does not say whether an
    /// edit came before or after something your app did itself. `f` is called with the plugin's id
    /// when the plugin makes an edit, and what it returns is kept with the edited value:
    /// [`Edits::stamped`](crate::Edits::stamped) gives it back. If your app draws the stamp from
    /// the count it also draws from for its own changes, the two are in order. The number means
    /// nothing to the host. Of several edits of one parameter, the value and the stamp are the
    /// last one's.
    ///
    /// `f` runs inside the plugin's `performEdit`, on whatever thread the plugin calls it from (a
    /// realtime one is refused before `f`), under a lock of the plugin's. So it must not call
    /// back into the instance, and must do nothing slow: draw from an atomic, do not allocate or
    /// wait. A panic in it is caught and counted in [`Counts::panics`](crate::Counts::panics), and
    /// the edit has no stamp.
    ///
    /// As with [`with_notify`](Self::with_notify), no call of `f` starts once the plugin has ended,
    /// and `f` is not dropped while the plugin holds a count on an object it was lent.
    #[must_use]
    pub fn with_edit_stamp(
        mut self,
        f: impl Fn(InstanceId) -> u64 + Send + Sync + 'static,
    ) -> Host {
        self.edit_stamp = Some(Arc::new(f));
        self
    }

    /// Sets how many commands each plugin's queue has room for.
    ///
    /// The default is [`DEFAULT_COMMAND_CAPACITY`]. A command made while the queue is full is lost
    /// and counted in [`Counts::host_events_lost`](crate::Counts::host_events_lost). With `0`,
    /// every command is.
    ///
    /// The end of a gesture, a group edit or a progress goes the way of its start. A full queue
    /// takes it when it took the start, and loses it when it lost the start.
    ///
    /// See [`Host`] for an example.
    #[must_use]
    pub fn with_command_capacity(mut self, capacity: usize) -> Host {
        self.command_capacity = capacity;
        self
    }

    /// Sets how many parameter ids beyond the plugin's own count each plugin has room for.
    ///
    /// A plugin reports the parameters its editor moved as *edits*, one slot per parameter. The
    /// default for the spare slots is [`DEFAULT_EDIT_CAPACITY`]. An edit of an id with no slot is
    /// counted in [`Counts::edits_lost`](crate::Counts::edits_lost).
    ///
    /// See [`Host`] for an example.
    #[must_use]
    pub fn with_edit_capacity(mut self, capacity: usize) -> Host {
        self.edit_capacity = capacity;
        self
    }

    /// Offers host interfaces, which `isPlugInterfaceSupported` then reports.
    ///
    /// The flags are added to those already set. Every interface answers `queryInterface` whatever
    /// is offered. One that is not offered answers each call as its header allows
    /// (`kNotImplemented`) and records nothing.
    ///
    /// The component handler's own calls (`beginEdit`, `performEdit`, `endEdit`,
    /// `restartComponent`) and the host context (`IHostApplication`, `IPlugInterfaceSupport`) are
    /// always answered.
    ///
    /// See [`Host`] for an example.
    #[must_use]
    pub fn with_extensions(mut self, extensions: HostExtensions) -> Host {
        self.extensions |= extensions;
        self
    }

    /// Registers what your app does when a plugin's editor asks to change size.
    ///
    /// The plugin's `IPlugFrame` calls the [`HostGui`]. A plugin made with a host that has none has
    /// its `resizeView` answered `kResultFalse`. The object stays on the main thread, so the host
    /// is `!Send`.
    ///
    /// A call made while another of the trait's calls is running is not re-entered: it answers the
    /// interface's refusal and is counted in [`Counts::busy_calls`](crate::Counts::busy_calls).
    ///
    /// See [`Host`] for an example.
    #[must_use]
    pub fn with_gui(mut self, gui: impl HostGui + 'static) -> Host {
        self.gui = Some(Rc::new(RefCell::new(gui)));
        self
    }

    /// Registers the menus your app shows when a plugin asks for a context menu.
    ///
    /// The [`HostContextMenu`] is what `IComponentHandler3::createContextMenu` calls. It offers
    /// [`HostExtensions::COMPONENT_HANDLER_3`]. A call made while another of the trait's calls is
    /// running answers the interface's refusal and is counted in
    /// [`Counts::busy_calls`](crate::Counts::busy_calls).
    ///
    /// See [`Host`] for an example.
    #[must_use]
    pub fn with_context_menu(mut self, menu: impl HostContextMenu + 'static) -> Host {
        self.context_menu = Some(Rc::new(RefCell::new(menu)));
        self.extensions |= HostExtensions::COMPONENT_HANDLER_3;
        self
    }

    /// Returns how many commands each plugin's queue has room for.
    #[must_use]
    pub fn command_capacity(&self) -> usize {
        self.command_capacity
    }

    /// Returns how many spare parameter ids each plugin has room for.
    #[must_use]
    pub fn edit_capacity(&self) -> usize {
        self.edit_capacity
    }

    /// Returns the host's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the interfaces that are offered.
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
    /// The interfaces a host offers to plugins, through [`Host::with_extensions`].
    ///
    /// Each flag names what your app reads once it is set.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct HostExtensions: u32 {
        /// `IComponentHandler2`: the plugin can say its state changed, ask for its editor and group
        /// edits.
        ///
        /// Read [`Changed::STATE_DIRTY`], [`HostEvent::OpenEditor`] and the group-edit events.
        const COMPONENT_HANDLER_2 = 1;
        /// `IComponentHandler3`: the plugin may ask for a context menu.
        ///
        /// [`Host::with_context_menu`] sets it.
        const COMPONENT_HANDLER_3 = 1 << 1;
        /// `IComponentHandlerBusActivation`: the plugin may ask for a bus to be switched on or off.
        ///
        /// Read [`HostEvent::RequestBusActivation`].
        const BUS_ACTIVATION = 1 << 2;
        /// `IProgress`: the plugin may report the progress of long work.
        ///
        /// Read [`HostEvent::ProgressStart`], `ProgressUpdate` and `ProgressFinish`.
        const PROGRESS = 1 << 3;
        /// `IUnitHandler` and `IUnitHandler2`: the plugin may report changes to its units and
        /// programs.
        ///
        /// A *unit* is a named group of a plugin's parameters, and a *program* is a preset built
        /// into it. Read [`Notices::unit`], [`Changed::UNIT_BY_BUS`], [`Changed::PROGRAM_LIST`] and
        /// [`HostEvent::ProgramListChange`].
        const UNIT_HANDLER = 1 << 4;
        /// `Linux::IRunLoop`, on Linux: your app drives the plugin's timers and file descriptors.
        ///
        /// The plugin registers them with the binding, and the app drives them with
        /// [`RunLoop`](RunLoop). Without this flag the run loop's calls answer `kNotImplemented`.
        const RUN_LOOP = 1 << 5;
        /// `IDataExchangeHandler`: the plugin's processor may send blocks of data to its
        /// controller.
        ///
        /// The host context answers the interface. Read [`Changed::DATA_BLOCKS`] and deliver the
        /// blocks with [`Plugin::dispatch_data`](Plugin::dispatch_data). Without the flag the
        /// interface is not answered at all, which makes the SDK's helper send its blocks as
        /// messages instead. See [`DataExchangeLimit`](crate::DataExchangeLimit).
        const DATA_EXCHANGE = 1 << 6;
        /// `IComponentHandlerSystemTime`: the plugin may ask the time ([`system_time`]).
        const SYSTEM_TIME = 1 << 7;
    }
}

bitflags! {
    /// What a plugin said changed, and your app should read again.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Changed: u32 {
        /// The plugin's state differs from what was saved (`setDirty(true)`).
        ///
        /// Mark the project modified, or save the state again. Offered by
        /// [`HostExtensions::COMPONENT_HANDLER_2`].
        const STATE_DIRTY = 1;
        /// The unit assignment of the buses changed (`notifyUnitByBusChange`).
        ///
        /// Read [`units().by_bus(..)`](crate::PluginUnits::by_bus) again. Offered by
        /// [`HostExtensions::UNIT_HANDLER`].
        const UNIT_BY_BUS = 1 << 1;
        /// A program list changed (`notifyProgramListChange`).
        ///
        /// The [`HostEvent::ProgramListChange`] commands say which. Offered by
        /// [`HostExtensions::UNIT_HANDLER`].
        const PROGRAM_LIST = 1 << 2;
        /// The plugin's timers changed (Linux).
        ///
        /// Read the [`deadline`](RunLoop::deadline) of its [`RunLoop`](RunLoop) again, and call
        /// [`poll`](RunLoop::poll) when it is due. Offered by [`HostExtensions::RUN_LOOP`].
        const TIMERS = 1 << 3;
        /// The plugin's file descriptors changed (Linux).
        ///
        /// Read the [`fds`](RunLoop::fds) of its [`RunLoop`](RunLoop) again, poll them, and call
        /// [`fd_ready`](RunLoop::fd_ready) when one is readable. Offered by
        /// [`HostExtensions::RUN_LOOP`].
        const FDS = 1 << 4;
        /// The plugin sent a block of data (`freeBlock` with `sendToController`).
        ///
        /// Deliver it with [`Plugin::dispatch_data`](Plugin::dispatch_data), or run
        /// [`Plugin::data_job`](Plugin::data_job) if there is one. Offered by
        /// [`HostExtensions::DATA_EXCHANGE`].
        const DATA_BLOCKS = 1 << 5;
    }
}

bitflags! {
    /// What a plugin asked to have restarted or read again (`restartComponent`). Unknown bits are
    /// kept.
    ///
    /// The flags in [`REACTIVATE`](Self::REACTIVATE) need the plugin deactivated and activated
    /// again. The others ask only for something to be read again, and need no restart.
    /// [`Notices::needs_reactivation`] tells them apart and shows the restart.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct RestartFlags: u32 {
        /// Unload and reload the component (`kReloadComponent`).
        ///
        /// Restart, then read again everything your app caches: parameters, buses, latency and the
        /// extension views.
        const RELOAD_COMPONENT = 1;
        /// The buses changed (`kIoChanged`).
        ///
        /// Restart. Between `deactivate` and `activate`, read the buses again
        /// ([`buses`](crate::Plugin::buses)), choose which to activate and size the audio buffers.
        const IO_CHANGED = 1 << 1;
        /// Parameter values changed (`kParamValuesChanged`): drop cached values.
        ///
        /// Read every value again (`params().iter()` and [`value`](crate::PluginParams::value)). No
        /// restart.
        const PARAM_VALUES_CHANGED = 1 << 2;
        /// The latency changed (`kLatencyChanged`). *Latency* is how late the output is, in frames.
        ///
        /// Restart, then read [`latency`](crate::Plugin::latency) again.
        const LATENCY_CHANGED = 1 << 3;
        /// Parameter descriptions changed (`kParamTitlesChanged`).
        ///
        /// Read the parameter records again ([`iter`](crate::PluginParams::iter)). No restart.
        const PARAM_TITLES_CHANGED = 1 << 4;
        /// The MIDI controller mapping changed (`kMidiCCAssignmentChanged`).
        ///
        /// Read [`midi_mapping`](crate::Plugin::midi_mapping) again.
        const MIDI_CC_ASSIGNMENT_CHANGED = 1 << 5;
        /// The note expression types changed (`kNoteExpressionChanged`). A *note expression* is a
        /// value that changes one note, such as its pitch bend.
        ///
        /// Read [`note_expressions`](crate::Plugin::note_expressions) again.
        const NOTE_EXPRESSION_CHANGED = 1 << 6;
        /// The bus or channel names changed (`kIoTitlesChanged`).
        ///
        /// Read the bus names again ([`buses`](crate::Plugin::buses)). No restart.
        const IO_TITLES_CHANGED = 1 << 7;
        /// Whether the plugin can be prefetched changed (`kPrefetchableSupportChanged`).
        ///
        /// Restart, then read [`prefetchable`](crate::Plugin::prefetchable) again.
        const PREFETCHABLE_SUPPORT_CHANGED = 1 << 8;
        /// The routing changed (`kRoutingInfoChanged`).
        ///
        /// Read [`routing_info`](crate::Plugin::routing_info) again.
        const ROUTING_INFO_CHANGED = 1 << 9;
        /// The key switches changed (`kKeyswitchChanged`). A *key switch* is a note that changes
        /// how an instrument plays.
        ///
        /// Read [`keyswitches`](crate::Plugin::keyswitches) again.
        const KEYSWITCH_CHANGED = 1 << 10;
        /// Parameter ids changed (`kParamIDMappingChanged`).
        ///
        /// Read [`remap_param`](crate::Plugin::remap_param) again, and the parameters.
        const PARAM_ID_MAPPING_CHANGED = 1 << 11;
    }
}

impl RestartFlags {
    /// The flags after which the plugin must be deactivated and activated again.
    pub const REACTIVATE: RestartFlags = RestartFlags::RELOAD_COMPONENT
        .union(RestartFlags::IO_CHANGED)
        .union(RestartFlags::LATENCY_CHANGED)
        .union(RestartFlags::PREFETCHABLE_SUPPORT_CHANGED);
}

/// What a progress report is about (`IProgress::ProgressType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ProgressKind {
    /// The plugin restores its state in the background (`AsyncStateRestoration`).
    AsyncStateRestoration,
    /// The plugin's UI works in the background, for instance loading a file (`UIBackgroundTask`).
    UiBackgroundTask,
    /// A kind this binding does not know; the raw number. The binding makes it with [`From<u32>`],
    /// which never gives this variant for `0` or `1`; an app that builds one by hand does the same.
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

/// A command a plugin gave your app, in the order it gave them.
///
/// Read them with [`Plugin::host_events`](crate::Plugin::host_events). A variant arrives only for
/// an interface the app offered in [`HostExtensions`], except the two gesture commands, which are
/// always answered.
///
/// They wait in a bounded queue of [`Host::command_capacity`] slots. One made while it is full is
/// lost and counted in [`Counts::host_events_lost`](crate::Counts::host_events_lost). An end
/// (`EndEdit`, `FinishGroupEdit`, `ProgressFinish`) is lost only with its start.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostEvent {
    /// A gesture on a parameter starts (`beginEdit`), for instance a finger on a knob.
    ///
    /// Start an automation touch.
    BeginEdit(ParamId),
    /// A gesture ends (`endEdit`). End the automation touch.
    EndEdit {
        /// The parameter.
        id: ParamId,
        /// The parameter's value at that moment, when an edit was made.
        last: Option<Normalized>,
    },
    /// The gestures from here to `FinishGroupEdit` are one undo step (`startGroupEdit`).
    StartGroupEdit,
    /// The group of gestures ends (`finishGroupEdit`).
    FinishGroupEdit,
    /// The plugin asks your app to open its editor window of kind `name` (`requestOpenEditor`).
    OpenEditor {
        /// The view type (`"editor"` by default).
        name: String,
    },
    /// The plugin asks for a bus to be switched on or off (`requestBusActivation`).
    ///
    /// The plugin must be deactivated first ([`activate_bus`](crate::Plugin::activate_bus) belongs
    /// to the states before activation), then activated again, as in
    /// [`Notices::needs_reactivation`].
    RequestBusActivation {
        /// Audio or events.
        media: MediaType,
        /// Input or output.
        direction: Direction,
        /// The bus, as [`activate_bus`](crate::Plugin::activate_bus) takes it.
        index: usize,
        /// Whether to activate it.
        state: bool,
    },
    /// The plugin started long work (`IProgress::start`). Show a progress indicator keyed by `id`.
    ProgressStart {
        /// The id the plugin will update with.
        id: u64,
        /// What kind of progress.
        kind: ProgressKind,
        /// The description, when given.
        text: Option<String>,
    },
    /// The work went further (`IProgress::update`).
    ProgressUpdate {
        /// The progress.
        id: u64,
        /// How far.
        value: Normalized,
    },
    /// The work ended (`IProgress::finish`). Remove the indicator.
    ProgressFinish {
        /// The progress.
        id: u64,
    },
    /// A program list changed (`notifyProgramListChange`). Read it again from
    /// [`Plugin::units`](crate::Plugin::units).
    ProgramListChange {
        /// The list.
        list: ProgramListId,
        /// The program, or `None` for all of them (`kAllProgramInvalid`).
        program: Option<u32>,
    },
}

/// What a plugin asked for since the last [`take_notices`](crate::Plugin::take_notices).
///
/// These are levels, not a queue: a notice raised twice before a read is one notice.
///
/// # The host's loop
///
/// A plugin tells its host things: "restart me", "my state changed", "I am editing this parameter".
/// The binding never runs app code inside such a call. It records it, and the app reads the record
/// afterwards, in three forms:
///
/// - *levels* (this type): that something needs attention;
/// - *commands* ([`HostEvent`]): calls whose data and order matter;
/// - *edits* ([`Plugin::take_edits`](crate::Plugin::take_edits)): the latest value of each
///   parameter the plugin's editor moved, one per parameter.
///
/// So after every call into the plugin on the main thread, after every block, and when the
/// [`Host::with_notify`] wake fires:
///
/// 1. call [`take_notices`](crate::Plugin::take_notices) and act on what it names;
/// 2. read [`host_events`](crate::Plugin::host_events);
/// 3. read [`take_edits`](crate::Plugin::take_edits), after the commands, so that a gesture's
///    `BeginEdit` comes before its edits and its `EndEdit` after them;
/// 4. if [`Changed::DATA_BLOCKS`] was raised, call
///    [`dispatch_data`](crate::Plugin::dispatch_data) and run the
///    [`data_job`](crate::Plugin::data_job), if there is one;
/// 5. on Linux, if [`Changed::TIMERS`] or [`Changed::FDS`] was raised, or the plugin's deadline
///    arrived, drive [`run_loop`](crate::Plugin::run_loop).
///
/// The app must do this. A command that is not read is lost when the queue fills, and an offered
/// interface that the app does not serve is a broken promise to the plugin.
///
/// # Carrying edits to the processor
///
/// When the plugin's editor moves a parameter, the host is to carry the value to the plugin's
/// *processor* (the part that makes the sound) as a change of the next block. So send each
/// `(id, value)` of `take_edits` to the audio thread, through a bounded queue, and let it put the
/// value in the next block's [`in_changes`](crate::Process::in_changes). An edit provoked by the
/// app's own [`set_value`](crate::PluginParams::set_value) is not reported.
///
/// # Examples
///
/// What an app does when the wake fires:
///
/// ```
/// use tutti_vst3::{Changed, HostEvent, Notices};
/// use tutti_vst3::{Plugin, State};
///
/// fn poll<S: State>(plugin: &mut Plugin<S>) -> Notices {
///     let notices = plugin.take_notices();
///     if notices.changed.contains(Changed::STATE_DIRTY) {
///         // The project is modified.
///     }
///     for event in plugin.host_events() {
///         match event {
///             HostEvent::BeginEdit(id) => println!("gesture on {id} starts"),
///             HostEvent::EndEdit { id, last } => println!("gesture on {id} ends at {last:?}"),
///             // `HostEvent` is `#[non_exhaustive]`.
///             _ => {}
///         }
///     }
///     for (id, value) in plugin.take_edits() {
///         println!("the plugin set {id} to {value}"); // forward it to the audio thread
///     }
///     // What a plugin lost is a count, not an event.
///     let _lost = plugin.counts();
///     notices
/// }
/// # let _ = poll::<tutti_vst3::Inactive>;
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Notices {
    /// The flags of every `restartComponent` since the last read, combined.
    ///
    /// This is the one reading of "the plugin asked for a restart".
    pub restart: RestartFlags,
    /// What the plugin said changed.
    pub changed: Changed,
    /// The latest unit the plugin selected (`notifyUnitSelection`): show it as selected.
    pub unit: Option<UnitId>,
    /// The latest size the plugin's editor asked for from a thread other than the main thread.
    ///
    /// The request (`IPlugFrame::resizeView`) was answered `kResultFalse`, counted in
    /// [`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls), and nothing was resized.
    /// Apply it on the main thread with [`PluginGui::set_size`](crate::PluginGui::set_size), after
    /// [`adjust_size`](crate::PluginGui::adjust_size) if the view constrains its size.
    /// ([`PluginGui::size`](crate::PluginGui::size) still answers the old size.) A request on the
    /// main thread goes to [`HostGui::resize_view`] instead.
    ///
    /// The carrier never waits: a request that finds it in use is dropped and counted in
    /// [`Counts::view_resizes_lost`](crate::Counts::view_resizes_lost). A size not taken when its
    /// view ends is forgotten.
    pub view_resize: Option<ViewRect>,
}

impl Notices {
    /// Returns `true` if the plugin must be deactivated and activated again.
    ///
    /// That is, if [`restart`](Self::restart) has a flag of [`RestartFlags::REACTIVATE`].
    ///
    /// # Restarting
    ///
    /// `deactivate` and `activate` take the plugin by value, and the old
    /// [`Processor`](crate::Processor) is on the audio thread. So keep the plugin in an enum you
    /// can take apart. Then:
    ///
    /// 1. end the audio thread's use of the `Processor` and get it back;
    /// 2. `deactivate`;
    /// 3. read the buses again, which a restart may have changed, and choose the active ones;
    /// 4. `setup_processing` again if the sample rate or the largest block changed;
    /// 5. `activate`, and give the new `Processor` to the audio thread.
    ///
    /// A failed call gives the plugin back, so no arm loses it.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::Error;
    /// use tutti_vst3::BlockCapacity;
    /// use tutti_vst3::{Active, Plugin, Processor, SetUp};
    ///
    /// /// The plugin, in the state it is in.
    /// enum Slot {
    ///     SetUp(Plugin<SetUp>),
    ///     Active(Plugin<Active>),
    ///     /// Between two states, inside a transition.
    ///     Moving,
    /// }
    ///
    /// /// Call it when `take_notices().needs_reactivation()` was true.
    /// /// `end_audio` stops the audio thread's blocks and returns its `Processor` (a `join`).
    /// fn restart(
    ///     slot: &mut Slot,
    ///     end_audio: impl FnOnce() -> Processor,
    ///     start_audio: impl FnOnce(Processor),
    /// ) -> Result<(), Error> {
    ///     let Slot::Active(plugin) = std::mem::replace(slot, Slot::Moving) else {
    ///         return Ok(());
    ///     };
    ///     let old = end_audio();
    ///     let stopped = match plugin.deactivate() {
    ///         Ok(stopped) => stopped,
    ///         Err(failed) => {
    ///             // Still active.
    ///             let (plugin, error) = failed.into_parts();
    ///             *slot = Slot::Active(plugin);
    ///             return Err(error);
    ///         }
    ///     };
    ///     drop(old); // on a control thread: the old activation is over
    ///     if let Some(refused) = stopped.refused {
    ///         // The plugin refused `setActive(false)` but is `SetUp`: report it, and go on.
    ///         eprintln!("{refused}");
    ///     }
    ///     let mut set_up = stopped.plugin;
    ///     // Read the buses again, set up again for a new rate, and choose the active buses.
    ///     if let Err(error) = set_up.activate_default_buses() {
    ///         *slot = Slot::SetUp(set_up);
    ///         return Err(error);
    ///     }
    ///     match set_up.activate(BlockCapacity::default(), BlockCapacity::default()) {
    ///         Ok((plugin, processor)) => {
    ///             *slot = Slot::Active(plugin);
    ///             start_audio(processor);
    ///             Ok(())
    ///         }
    ///         Err(failed) => {
    ///             let (plugin, error) = failed.into_parts();
    ///             *slot = Slot::SetUp(plugin); // retry later, or drop it
    ///             Err(error)
    ///         }
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn needs_reactivation(&self) -> bool {
        self.restart.intersects(RestartFlags::REACTIVATE)
    }

    /// Returns `true` if nothing was asked for.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Notices, RestartFlags};
    ///
    /// assert!(Notices::default().is_empty());
    /// assert!(!Notices::default().needs_reactivation());
    /// // Changed values ask only for a re-read. A changed bus layout needs a restart.
    /// assert!(!RestartFlags::PARAM_VALUES_CHANGED.intersects(RestartFlags::REACTIVATE));
    /// assert!(RestartFlags::IO_CHANGED.intersects(RestartFlags::REACTIVATE));
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Notices::default()
    }
}

/// Returns the time in nanoseconds since the first call in this process, on a monotonic clock.
///
/// This is what a plugin's `getSystemTime` is answered. The clock is `web_time::Instant`, the one
/// the run loop uses.
///
/// # Examples
///
/// ```
/// use tutti_vst3::system_time;
///
/// let first = system_time();
/// assert!(system_time() >= first);
/// ```
#[must_use]
pub fn system_time() -> i64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let epoch = EPOCH.get_or_init(Instant::now);
    i64::try_from(epoch.elapsed().as_nanos()).unwrap_or(i64::MAX)
}

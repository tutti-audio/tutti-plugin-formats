use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr;

use bitflags::bitflags;
use clap_sys::ext::draft::triggers::{
    CLAP_EXT_TRIGGERS, CLAP_TRIGGER_CLEAR_ALL, CLAP_TRIGGER_CLEAR_AUTOMATIONS,
    CLAP_TRIGGER_IS_AUTOMATABLE_PER_CHANNEL, CLAP_TRIGGER_IS_AUTOMATABLE_PER_KEY,
    CLAP_TRIGGER_IS_AUTOMATABLE_PER_NOTE_ID, CLAP_TRIGGER_IS_AUTOMATABLE_PER_PORT,
    CLAP_TRIGGER_RESCAN_ALL, CLAP_TRIGGER_RESCAN_INFO, clap_plugin_triggers, clap_trigger_info,
};

use crate::error::{Error, ErrorKind};
use crate::events::{Cookie, DecodeError, NoteAddress, RawEvent};
use crate::ext::Indices;
use crate::ext::{View, field};
use crate::host_state::HostState;
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};

bitflags! {
    /// A trigger's flags (`clap_trigger_info_flags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct TriggerInfoFlags: u32 {
        /// The trigger takes automation per note id.
        const IS_AUTOMATABLE_PER_NOTE_ID = CLAP_TRIGGER_IS_AUTOMATABLE_PER_NOTE_ID;
        /// The trigger takes automation per key.
        const IS_AUTOMATABLE_PER_KEY = CLAP_TRIGGER_IS_AUTOMATABLE_PER_KEY;
        /// The trigger takes automation per channel.
        const IS_AUTOMATABLE_PER_CHANNEL = CLAP_TRIGGER_IS_AUTOMATABLE_PER_CHANNEL;
        /// The trigger takes automation per port.
        const IS_AUTOMATABLE_PER_PORT = CLAP_TRIGGER_IS_AUTOMATABLE_PER_PORT;
    }
}

bitflags! {
    /// What a plugin asks the host to rescan (`clap_host_triggers::rescan`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct TriggerRescan: u32 {
        /// A name or a module changed; the new info takes effect at once.
        const INFO = CLAP_TRIGGER_RESCAN_INFO;
        /// Everything the host knows about triggers is invalid, cookies included (the plugin is not
        /// active). The binding then passes the cookies it issued earlier as null.
        const ALL = CLAP_TRIGGER_RESCAN_ALL;
    }
}

bitflags! {
    /// What a plugin asks the host to clear for a trigger (`clap_host_triggers::clear`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct TriggerClear: u32 {
        /// Every possible reference to the trigger.
        const ALL = CLAP_TRIGGER_CLEAR_ALL;
        /// Every automation of the trigger.
        const AUTOMATIONS = CLAP_TRIGGER_CLEAR_AUTOMATIONS;
    }
}

/// One trigger (`clap_trigger_info`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TriggerInfo {
    /// The trigger's stable id.
    pub id: Id,
    /// The trigger's flags.
    pub flags: TriggerInfoFlags,
    /// The plugin's cookie for the trigger, valid for the trigger epoch it was issued in: it goes
    /// back to the plugin as null after a [`TriggerRescan::ALL`] and for any other plugin. It is
    /// not serialized and deserializes as `None`.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub cookie: Option<Cookie>,
    /// The displayable name.
    pub name: String,
    /// The module path, `/` separated.
    pub module: String,
}

/// A trigger event (`clap_event_trigger`), sent as
/// [`EventBody::Trigger`](crate::EventBody::Trigger) in a plugin's input events.
///
/// The cookie is the one [`TriggerInfo::cookie`] gave. One read from a plugin's output (see
/// [`TryFrom<&RawEvent>`]) has none: a plugin's own pointer is never exposed.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TriggerEvent {
    /// The trigger fired.
    pub trigger_id: Id,
    /// The trigger's cookie, if the host has one it got from this plugin.
    pub cookie: Option<Cookie>,
    /// The notes it applies to; the wildcards are global.
    pub address: NoteAddress,
}

impl TriggerEvent {
    /// The firing of the trigger `trigger_id`, global and with no cookie.
    ///
    /// # Examples
    ///
    /// See [`PluginTriggers`] for an example.
    #[must_use]
    pub const fn new(trigger_id: Id) -> Self {
        Self {
            trigger_id,
            cookie: None,
            address: NoteAddress {
                note_id: None,
                port_index: None,
                channel: None,
                key: None,
            },
        }
    }

    /// The event with the trigger's `cookie`, which a [`TriggerInfo`] gave, if it gave one.
    ///
    /// # Examples
    ///
    /// See [`PluginTriggers`] for an example.
    #[must_use]
    pub const fn with_cookie(mut self, cookie: Option<Cookie>) -> Self {
        self.cookie = cookie;
        self
    }

    /// The event for the notes `address` names.
    ///
    /// # Examples
    ///
    /// See [`PluginTriggers`] for an example.
    #[must_use]
    pub const fn with_address(mut self, address: NoteAddress) -> Self {
        self.address = address;
        self
    }
}

impl TryFrom<&RawEvent<'_>> for TriggerEvent {
    type Error = DecodeError;

    /// Reads a trigger event a plugin pushed, which arrives as a raw event of
    /// [`EVENT_SPACE_TRIGGERS`](crate::EVENT_SPACE_TRIGGERS); its `cookie` is `None`.
    fn try_from(raw: &RawEvent<'_>) -> Result<Self, DecodeError> {
        crate::codec::decode_trigger(raw)
    }
}

/// The one-shot actions a plugin offers, such as "Hit" or "Roll", for the app to fire and automate.
///
/// A *trigger* is like a button: it has no value, only the moment it is pressed. Ask for them with
/// [`Plugin::triggers`](crate::Plugin::triggers), which answers `None` when the plugin has none.
/// This is `clap_plugin_triggers`, a draft. Every call is `[main-thread]`, in an inactive or an
/// active plugin.
///
/// # Examples
///
/// Listing the triggers and building the event that fires one:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{NoteAddress, TriggerEvent};
///
/// let mut triggers = plugin.triggers().ok_or("no triggers")?;
/// let all = triggers.iter().collect::<Result<Vec<_>, _>>()?;
/// let names: Vec<&str> = all.iter().map(|trigger| trigger.name.as_str()).collect();
/// assert_eq!(names, ["Hit", "Roll"]);
///
/// let fire = TriggerEvent::new(all[0].id)
///     .with_cookie(all[0].cookie)
///     .with_address(NoteAddress::default()); // every note
/// assert_eq!(fire.trigger_id, all[0].id);
/// # Ok(())
/// # }
/// ```
///
/// An event that fires the first trigger:
///
/// ```no_run
/// use tutti_clap::{Event, EventBody};
/// use tutti_clap::TriggerEvent;
/// use tutti_clap::{Inactive, Plugin};
///
/// fn first_trigger_event(plugin: &mut Plugin<Inactive>) -> Option<Event<'static>> {
///     let mut triggers = plugin.triggers()?;
///     let info = triggers.iter().find_map(Result::ok)?;
///     let event = TriggerEvent::new(info.id).with_cookie(info.cookie);
///     Some(Event::from(event))
/// }
/// # let _ = first_trigger_event;
/// ```
///
/// # Using it
///
/// A parameter holds a value; a trigger has none, it is an instant: "fire the envelope", "reset the
/// sequence", "randomise". A plugin lists its triggers with an id, a name and a module path so a
/// host can offer them for automation and mapping.
///
/// 1. Offer the extension with [`HostExtensions::TRIGGERS`](crate::HostExtensions::TRIGGERS) in
///    [`Host::with_extensions`](crate::Host::with_extensions).
/// 2. Walk the triggers with [`iter`](Self::iter). A [`TriggerInfo`]'s flags say what an event can
///    address: a note id, a key, a channel, a port.
/// 3. To fire one, put a [`TriggerEvent`] ([`EventBody::Trigger`](crate::EventBody::Trigger)) in
///    the input events of the next `process` or flush, with the [`cookie`](TriggerInfo::cookie) the
///    info gave. The event lives in its own event space,
///    [`EVENT_SPACE_TRIGGERS`](crate::EVENT_SPACE_TRIGGERS).
///
/// # What the host must do
///
/// A plugin changes its list with `clap_host_triggers::rescan`, which arrives as
/// [`Notices::triggers`](crate::Notices::triggers) (the flags of every call, ORed). After one the
/// app walks the triggers again. [`TriggerRescan::INFO`](crate::TriggerRescan::INFO) means a name
/// or module changed and the new info is in force at once.
/// [`TriggerRescan::ALL`](crate::TriggerRescan::ALL) means everything known about triggers is
/// invalid, every cookie issued before included (the binding then sends such a cookie to the plugin
/// as null). A plugin removes what the app holds for a trigger with `clear`, which arrives as
/// [`HostEvent::TriggersClear`](crate::HostEvent::TriggersClear) with a
/// [`TriggerClear`]: the app removes every reference to the trigger ([`TriggerClear::ALL`]) or its
/// automation only ([`TriggerClear::AUTOMATIONS`]).
///
/// # Specification
///
/// `triggers.h` (draft, `clap.triggers/1`).
pub struct PluginTriggers<'a, C> {
    view: View<'a, clap_plugin_triggers>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginTriggers<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginTriggers")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginTriggers<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_TRIGGERS])?,
            host_state,
            _context: PhantomData,
        })
    }

    /// The plugin's triggers, in index order: the count is read now, and each item asks the plugin
    /// for one index. An index the plugin counted and then refuses, or answers with a value that
    /// breaks a rule (an invalid id, a name that is not UTF-8), is an [`ErrorKind::Malformed`]
    /// `Err`, as a refused entry of `fs::read_dir` is. A plugin with no `count` has no triggers.
    ///
    /// The cookie of each item is valid for the trigger epoch it was read in: a
    /// [`TriggerRescan::ALL`] ends it.
    pub fn iter(&mut self) -> Triggers<'_> {
        let end = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        });
        Triggers {
            plugin: self.view.plugin(),
            ext: self.view.ext(),
            host_state: self.host_state,
            indices: Indices::new(end, "read a trigger"),
            _borrow: PhantomData,
        }
    }
}

/// The triggers of a plugin: [`PluginTriggers::iter`].
pub struct Triggers<'a> {
    plugin: *const clap_sys::plugin::clap_plugin,
    ext: &'a clap_plugin_triggers,
    host_state: &'a HostState,
    indices: Indices,
    _borrow: PhantomData<&'a mut ()>,
}

impl fmt::Debug for Triggers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Triggers")
            .field("remaining", &self.indices.len())
            .finish_non_exhaustive()
    }
}

impl Iterator for Triggers<'_> {
    type Item = Result<TriggerInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = match self.indices.next()? {
            Ok(index) => index,
            Err(error) => return Some(Err(error)),
        };
        let refused = |kind, what| Error::new(kind, "read a trigger", what);
        let Some(get) = self.ext.get_info else {
            return Some(Err(refused(
                ErrorKind::Malformed,
                "the plugin has no get_info",
            )));
        };
        // Read before the plugin is called, as for parameters.
        let epoch = self.host_state.epochs.triggers.now();
        let mut raw = clap_trigger_info {
            id: 0,
            flags: 0,
            cookie: ptr::null_mut(),
            name: [0; 256],
            module: [0; 1024],
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_trigger_info`; the `&mut` borrow of
        // the plugin the iterator holds makes this the only call in progress.
        if !unsafe { get(self.plugin, index, &raw mut raw) } {
            return Some(Err(refused(
                ErrorKind::Malformed,
                "the plugin refused a trigger it counted",
            )));
        }
        let invalid = |what| Error::new(ErrorKind::Malformed, "read a trigger", what);
        let info = (|| {
            Some(TriggerInfo {
                id: Id::new(raw.id)?,
                flags: TriggerInfoFlags::from_bits_retain(raw.flags),
                cookie: (!raw.cookie.is_null())
                    .then(|| Cookie::issue_trigger(raw.cookie as usize, self.host_state.id, epoch)),
                name: field(&raw.name)?,
                module: field(&raw.module)?,
            })
        })();
        Some(info.ok_or_else(|| invalid("a trigger has an invalid id or a text that is not UTF-8")))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

impl ExactSizeIterator for Triggers<'_> {}
impl FusedIterator for Triggers<'_> {}

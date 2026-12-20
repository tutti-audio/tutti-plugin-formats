//! `triggers.h` (draft, `clap.triggers/1`): events a plugin exposes that fire something, such as an envelope.
//!
//! A parameter holds a value; a trigger has none, it is an instant: "fire the envelope", "reset the
//! sequence", "randomise". A plugin lists its triggers with an id, a name and a module path so a host can
//! offer them for automation and mapping, and the host fires one by sending a [`TriggerEvent`] in the
//! plugin's input events. This is a draft: it may change in any CLAP release.
//!
//! The trigger event lives in its own event space, [`space::TRIGGERS`](crate::events::space::TRIGGERS).
//!
//! # Using it
//!
//! 1. Offer the extension with [`HostExtensions::TRIGGERS`](crate::host::HostExtensions::TRIGGERS) in
//!    [`Host::offer`](crate::host::Host::offer).
//! 2. Take the view with [`Plugin::triggers`](crate::plugin::Plugin::triggers) on an inactive or an active
//!    plugin (`[main-thread]`; `None` when the plugin has no such extension).
//! 3. Walk the triggers with [`iter`](PluginTriggers::iter): each is a [`TriggerInfo`] with an id, flags
//!    that say what an event can address (a note id, a key, a channel, a port), a name and a module path.
//! 4. To fire one, put a [`TriggerEvent`] ([`EventBody::Trigger`](crate::events::EventBody::Trigger)) in the
//!    input events of the next `process` or flush, with the [`cookie`](TriggerInfo::cookie) the info gave.
//!
//! # The host's duty
//!
//! A plugin changes its list with `clap_host_triggers::rescan`, which arrives as
//! [`Notices::triggers`](crate::host::Notices::triggers) (the flags of every call, ORed). After one the app
//! walks the triggers again: [`TriggerRescan::INFO`] means a name or module changed and the new info is in
//! force at once; [`TriggerRescan::ALL`] means everything known about triggers is invalid, every cookie
//! issued before included (the binding then sends such a cookie to the plugin as null). A plugin removes
//! what the app holds for a trigger with `clear`, which arrives as
//! [`HostEvent::TriggersClear`](crate::host::HostEvent::TriggersClear) with a [`TriggerClear`]: the app
//! removes every reference to the trigger ([`TriggerClear::ALL`]) or its automation only
//! ([`TriggerClear::AUTOMATIONS`]).
//!
//! # Errors
//!
//! An item of [`iter`](PluginTriggers::iter) is [`ErrorKind::Malformed`] when the plugin refuses an index
//! it counted, has no `get_info`, or answers an invalid id or a text that is not UTF-8.
//!
//! # Examples
//!
//! List the triggers, then build the event that fires the first one on every note:
//!
//! ```no_run
//! use tutti_clap::events::{Event, EventBody};
//! use tutti_clap::ext::triggers::TriggerEvent;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! fn first_trigger_event(plugin: &mut Plugin<Inactive>) -> Option<Event<'static>> {
//!     let mut triggers = plugin.triggers()?;
//!     let info = triggers.iter().find_map(Result::ok)?;
//!     let event = TriggerEvent::new(info.id).with_cookie(info.cookie);
//!     Some(Event::new(EventBody::Trigger(event)))
//! }
//! # let _ = first_trigger_event;
//! ```

use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr;
use std::sync::atomic::Ordering;

use bitflags::bitflags;
use clap_sys::ext::draft::triggers::{
    CLAP_EXT_TRIGGERS, CLAP_TRIGGER_CLEAR_ALL, CLAP_TRIGGER_CLEAR_AUTOMATIONS,
    CLAP_TRIGGER_IS_AUTOMATABLE_PER_CHANNEL, CLAP_TRIGGER_IS_AUTOMATABLE_PER_KEY,
    CLAP_TRIGGER_IS_AUTOMATABLE_PER_NOTE_ID, CLAP_TRIGGER_IS_AUTOMATABLE_PER_PORT,
    CLAP_TRIGGER_RESCAN_ALL, CLAP_TRIGGER_RESCAN_INFO, clap_plugin_triggers, clap_trigger_info,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::events::{Cookie, DecodeError, NoteAddress, RawEvent};
use crate::ext::{View, field};
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;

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
    /// The plugin's cookie for the trigger, valid for the trigger epoch it was issued in: it goes back to
    /// the plugin as null after a [`TriggerRescan::ALL`] and for any other plugin. It is not serialized and
    /// deserializes as `None`.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub cookie: Option<Cookie>,
    /// The displayable name.
    pub name: String,
    /// The module path, `/` separated.
    pub module: String,
}

/// A trigger event (`clap_event_trigger`), sent as [`EventBody::Trigger`](crate::events::EventBody::Trigger)
/// in a plugin's input events.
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
    #[must_use]
    pub const fn with_cookie(mut self, cookie: Option<Cookie>) -> Self {
        self.cookie = cookie;
        self
    }

    /// The event for the notes `address` names.
    #[must_use]
    pub const fn with_address(mut self, address: NoteAddress) -> Self {
        self.address = address;
        self
    }
}

impl TryFrom<&RawEvent<'_>> for TriggerEvent {
    type Error = DecodeError;

    /// Reads a trigger event a plugin pushed, which arrives as a raw event of
    /// [`space::TRIGGERS`](crate::events::space::TRIGGERS); its `cookie` is `None`.
    fn try_from(raw: &RawEvent<'_>) -> Result<Self, DecodeError> {
        crate::codec::decode_trigger(raw)
    }
}

/// The plugin's triggers (`clap_plugin_triggers`); the module page has the how-to. Every call is
/// `[main-thread]`, in an inactive or an active plugin.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// fn names(plugin: &mut Plugin<Inactive>) -> Vec<String> {
///     let Some(mut triggers) = plugin.triggers() else { return Vec::new() };
///     triggers.iter().filter_map(Result::ok).map(|t| t.name).collect()
/// }
/// # let _ = names;
/// ```
pub struct PluginTriggers<'a, C> {
    view: View<'a, clap_plugin_triggers>,
    shared: &'a Shared,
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
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_TRIGGERS])?,
            shared,
            _context: PhantomData,
        })
    }

    /// The plugin's triggers, in index order: the count is read now, and each item asks the plugin for one
    /// index. An index the plugin counted and then refuses, or answers with a value that breaks a rule (an
    /// invalid id, a name that is not UTF-8), is an [`ErrorKind::Malformed`] `Err`, as a refused entry of
    /// `fs::read_dir` is. A plugin with no `count` has no triggers.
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
            shared: self.shared,
            next: 0,
            end,
            _borrow: PhantomData,
        }
    }
}

/// The triggers of a plugin: [`PluginTriggers::iter`].
pub struct Triggers<'a> {
    plugin: *const clap_sys::plugin::clap_plugin,
    ext: &'a clap_plugin_triggers,
    shared: &'a Shared,
    next: u32,
    end: u32,
    _borrow: PhantomData<&'a mut ()>,
}

impl fmt::Debug for Triggers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Triggers")
            .field("remaining", &(self.end - self.next))
            .finish_non_exhaustive()
    }
}

impl Iterator for Triggers<'_> {
    type Item = Result<TriggerInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let refused = |kind, reason| Error::new(Operation::TriggersInfo, kind, reason);
        let Some(get) = self.ext.get_info else {
            return Some(Err(refused(
                ErrorKind::Malformed,
                "the plugin has no get_info",
            )));
        };
        // Read before the plugin is called, as for parameters.
        let epoch = self.shared.trigger_epoch.load(Ordering::Acquire);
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
        let invalid = |reason| Error::new(Operation::TriggersInfo, ErrorKind::Malformed, reason);
        let info = (|| {
            Some(TriggerInfo {
                id: Id::new(raw.id)?,
                flags: TriggerInfoFlags::from_bits_retain(raw.flags),
                cookie: (!raw.cookie.is_null())
                    .then(|| Cookie::issue_trigger(raw.cookie as usize, self.shared.id, epoch)),
                name: field(&raw.name)?,
                module: field(&raw.module)?,
            })
        })();
        Some(info.ok_or_else(|| invalid("a trigger has an invalid id or a text that is not UTF-8")))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.end - self.next) as usize;
        (left, Some(left))
    }
}

impl ExactSizeIterator for Triggers<'_> {}
impl FusedIterator for Triggers<'_> {}

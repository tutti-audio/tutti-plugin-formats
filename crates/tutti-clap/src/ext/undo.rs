//! `undo.h` (draft, `clap.undo/4`): a plugin's undo history merged into the host's.
//!
//! A plugin that edits its own state (a sampler cutting a sample, a sequencer drawing a note) has changes
//! the user expects to undo with the host's undo command, in order with the host's own. This is a draft: it
//! may change in any CLAP release.
//!
//! Three extensions make it up:
//!
//! - `clap.undo/4`, the host's: the plugin reports each change and may ask for an undo or a redo. It
//!   reaches the app as [`UndoEvent`]s in [`HostEvent::Undo`](crate::host::HostEvent::Undo).
//! - `clap.undo_delta/4`, the plugin's, [`PluginUndoDelta`]: the plugin describes the deltas it gives and
//!   takes, and applies one when the host undoes or redoes.
//! - `clap.undo_context/4`, the plugin's, [`PluginUndoContext`]: the host tells the plugin whether an undo
//!   or a redo is possible and what it is called, so the plugin can show it. The plugin subscribes first.
//!
//! # The host's duty
//!
//! Offer `clap.undo/4` with [`HostExtensions::UNDO`](crate::host::HostExtensions::UNDO) in
//! [`Host::with_extensions`](crate::host::Host::with_extensions), then read [`HostEvent::Undo`](crate::host::HostEvent::Undo)
//! from [`Plugin::host_events`](crate::plugin::Plugin::host_events), in order, on the main thread:
//!
//! - [`BeginChange`](UndoEvent::BeginChange): a long change (a drag) starts. Until a
//!   [`ChangeMade`](UndoEvent::ChangeMade) or a [`CancelChange`](UndoEvent::CancelChange) the app does not
//!   undo or redo.
//! - [`ChangeMade`](UndoEvent::ChangeMade): record an undo step named for the user. The plugin state saved
//!   now includes the change. With no [`Delta`] the app takes a snapshot of the plugin's state (save it
//!   before and after); with one it keeps the bytes and the plugin's [`UndoDeltaProperties`] format.
//! - [`RequestUndo`](UndoEvent::RequestUndo) and [`RequestRedo`](UndoEvent::RequestRedo): do what the host's
//!   own undo and redo do. Undoing a step of a delta is [`PluginUndoDelta::undo`]; of a snapshot, a state
//!   load.
//! - [`WantsContextUpdates`](UndoEvent::WantsContextUpdates): the plugin subscribed or unsubscribed from the
//!   context. While it is subscribed the app calls [`PluginUndoContext`] as its undo history changes.
//!
//! The events share the bounded host-event queue
//! ([`Host::with_command_capacity`](crate::host::Host::with_command_capacity)), and a change's name and
//! delta together are bounded by
//! [`Host::with_max_message_bytes`](crate::host::Host::with_max_message_bytes): what either refuses is
//! counted in [`Counts::host_events_lost`](crate::plugin::Counts::host_events_lost).
//!
//! # Errors
//!
//! [`ErrorKind::Refused`] is the plugin declining a delta, or a context call before the plugin subscribed;
//! [`ErrorKind::Malformed`] is a plugin that lacks a function the extension promises;
//! [`ErrorKind::InvalidInput`] is a name with a NUL, and the plugin is not called.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::ext::undo::UndoEvent;
//! use tutti_clap::host::HostEvent;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! // Keep a stack of step names and tell a subscribed plugin what the next undo is.
//! fn track(plugin: &mut Plugin<Inactive>, steps: &mut Vec<String>) -> Result<(), tutti_clap::Error> {
//!     let mut changed = false;
//!     for event in plugin.host_events() {
//!         if let HostEvent::Undo(UndoEvent::ChangeMade { name, .. }) = event {
//!             steps.push(name);
//!             changed = true;
//!         }
//!     }
//!     if changed && let Some(mut context) = plugin.undo_context() {
//!         // Refused until the plugin sent `WantsContextUpdates(true)`.
//!         let _ = context.set_can_undo(true);
//!         let _ = context.set_undo_name(steps.last().map(String::as_str));
//!     }
//!     Ok(())
//! }
//! # let _ = track;
//! ```

use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::Ordering;

use clap_sys::ext::draft::undo::{
    CLAP_EXT_UNDO_CONTEXT, CLAP_EXT_UNDO_DELTA, clap_plugin_undo_context, clap_plugin_undo_delta,
    clap_undo_delta_properties,
};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;

/// A change's delta (`change_made`'s `delta` and `delta_can_undo`): the bytes the app keeps with the undo
/// step and gives back to [`PluginUndoDelta::undo`] or [`redo`](PluginUndoDelta::redo).
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Delta {
    /// The delta's bytes, in the format [`UndoDeltaProperties`] announces.
    pub bytes: Vec<u8>,
    /// Whether the delta can undo, not only redo.
    pub can_undo: bool,
}

/// What a plugin asked of the host's undo history, in order: [`HostEvent::Undo`] carries one. The module
/// page says what the app does for each.
///
/// [`HostEvent::Undo`]: crate::host::HostEvent::Undo
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UndoEvent {
    /// `begin_change`: a long-running change starts. Until `ChangeMade` or `CancelChange` the host cannot
    /// undo or redo.
    BeginChange,
    /// `cancel_change`: the long-running change ends with nothing to undo.
    CancelChange,
    /// `change_made`: an undoable change completed; the plugin state saved now includes it.
    ChangeMade {
        /// What the change is, shown to the user.
        name: String,
        /// The plugin's delta; `None` means the host snapshots the plugin's state.
        delta: Option<Delta>,
    },
    /// `request_undo`: perform the next undo step, as the host's own undo button does.
    RequestUndo,
    /// `request_redo`: perform the next redo step.
    RequestRedo,
    /// `set_wants_context_updates`: the plugin subscribed (`true`) or unsubscribed from the undo context.
    /// The binding's [`PluginUndoContext`] calls are refused until it subscribed.
    WantsContextUpdates(bool),
}

/// What the plugin said about its deltas (`clap_undo_delta_properties`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UndoDeltaProperties {
    /// The plugin gives deltas in `change_made`.
    pub has_delta: bool,
    /// The deltas can be stored on disk and used later while the plugin accepts the format version.
    pub are_deltas_persistent: bool,
    /// The delta format version; `None` when the deltas are not persistent.
    pub format_version: Option<Id>,
}

/// The plugin's undo deltas (`clap_plugin_undo_delta`); the module page has the how-to. Every call is
/// `[main-thread]`, in an inactive or an active plugin.
#[derive(Debug)]
pub struct PluginUndoDelta<'a, C> {
    view: View<'a, clap_plugin_undo_delta>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginUndoDelta<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_UNDO_DELTA])?,
            _context: PhantomData,
        })
    }

    /// What the plugin says about its deltas; all false and `None` when it has no
    /// `get_delta_properties`. The format version is `Some` only for persistent deltas, as the header
    /// requires an invalid id otherwise.
    #[must_use]
    pub fn delta_properties(&mut self) -> UndoDeltaProperties {
        let Some(get) = self.view.ext().get_delta_properties else {
            return UndoDeltaProperties::default();
        };
        let mut raw = clap_undo_delta_properties {
            has_delta: false,
            are_deltas_persistent: false,
            format_version: clap_sys::id::CLAP_INVALID_ID,
        };
        // SAFETY: the plugin's own function; `raw` is writable.
        unsafe { get(self.view.plugin(), &raw mut raw) };
        UndoDeltaProperties {
            has_delta: raw.has_delta,
            are_deltas_persistent: raw.are_deltas_persistent,
            // "If false, then format_version must be CLAP_INVALID_ID."
            format_version: raw
                .are_deltas_persistent
                .then(|| Id::new(raw.format_version))
                .flatten(),
        }
    }

    /// Whether the plugin can apply a delta of `format_version`: ask before using a delta stored by an
    /// earlier session.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the plugin has no `can_use_delta_format_version`.
    pub fn can_use_delta_format_version(&mut self, format_version: Id) -> Result<bool, Error> {
        let can = self
            .view
            .ext()
            .can_use_delta_format_version
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Malformed,
                    "ask whether an undo delta format is supported",
                    "the plugin has no can_use_delta_format_version",
                )
            })?;
        // SAFETY: the plugin's own function, on the main thread.
        Ok(unsafe { can(self.view.plugin(), format_version.get()) })
    }

    /// Undoes a change with its `delta`, the bytes of a [`Delta`] a [`UndoEvent::ChangeMade`] gave, in the
    /// `format_version` the plugin announced.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has no
    /// `undo`.
    pub fn undo(&mut self, format_version: Id, delta: &[u8]) -> Result<(), Error> {
        self.apply(self.view.ext().undo, format_version, delta)
    }

    /// Redoes a change with its `delta`; see [`undo`](Self::undo).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has no
    /// `redo`.
    pub fn redo(&mut self, format_version: Id, delta: &[u8]) -> Result<(), Error> {
        self.apply(self.view.ext().redo, format_version, delta)
    }

    fn apply(
        &self,
        call: Option<
            unsafe extern "C" fn(
                *const clap_sys::plugin::clap_plugin,
                u32,
                *const std::ffi::c_void,
                usize,
            ) -> bool,
        >,
        format_version: Id,
        delta: &[u8],
    ) -> Result<(), Error> {
        let refused = || {
            Error::new(
                ErrorKind::Refused,
                "apply an undo delta",
                "the plugin refused the delta",
            )
        };
        let call = call.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "apply an undo delta",
                "the plugin has no undo or redo",
            )
        })?;
        // SAFETY: the plugin's own function; `delta` is readable for its length.
        let done = unsafe {
            call(
                self.view.plugin(),
                format_version.get(),
                delta.as_ptr().cast(),
                delta.len(),
            )
        };
        if done { Ok(()) } else { Err(refused()) }
    }
}

/// The plugin's undo context (`clap_plugin_undo_context`); the module page has the how-to.
///
/// Every call is `[main-thread & plugin-subscribed-to-undo-context]`, in an inactive or an active plugin:
/// it is refused with
/// [`ErrorKind::Refused`] until the plugin subscribed with `set_wants_context_updates`
/// ([`UndoEvent::WantsContextUpdates`]), and after it unsubscribed.
pub struct PluginUndoContext<'a, C> {
    view: View<'a, clap_plugin_undo_context>,
    shared: &'a Shared,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginUndoContext<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginUndoContext")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginUndoContext<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_UNDO_CONTEXT])?,
            shared,
            _context: PhantomData,
        })
    }

    fn subscribed(&self) -> Result<(), Error> {
        if self.shared.undo_subscribed.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::Refused,
                "set the undo context",
                "the plugin did not subscribe to the undo context",
            ))
        }
    }

    /// Tells the plugin whether an undo is possible now.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`], without calling the plugin, while it is not subscribed;
    /// [`ErrorKind::Malformed`] when it has no `set_can_undo`.
    pub fn set_can_undo(&mut self, can_undo: bool) -> Result<(), Error> {
        self.subscribed()?;
        self.flag(self.view.ext().set_can_undo, can_undo)
    }

    /// Tells the plugin whether a redo is possible now.
    ///
    /// # Errors
    ///
    /// As [`set_can_undo`](Self::set_can_undo), for `set_can_redo`.
    pub fn set_can_redo(&mut self, can_redo: bool) -> Result<(), Error> {
        self.subscribed()?;
        self.flag(self.view.ext().set_can_redo, can_redo)
    }

    /// Tells the plugin the name of the next undo step; `None` is none.
    ///
    /// # Errors
    ///
    /// As [`set_can_undo`](Self::set_can_undo), for `set_undo_name`, and [`ErrorKind::InvalidInput`] for a
    /// name with a NUL.
    pub fn set_undo_name(&mut self, name: Option<&str>) -> Result<(), Error> {
        self.subscribed()?;
        self.name(self.view.ext().set_undo_name, name)
    }

    /// Tells the plugin the name of the next redo step; `None` is none.
    ///
    /// # Errors
    ///
    /// As [`set_undo_name`](Self::set_undo_name), for `set_redo_name`.
    pub fn set_redo_name(&mut self, name: Option<&str>) -> Result<(), Error> {
        self.subscribed()?;
        self.name(self.view.ext().set_redo_name, name)
    }

    fn flag(
        &self,
        call: Option<unsafe extern "C" fn(*const clap_sys::plugin::clap_plugin, bool)>,
        value: bool,
    ) -> Result<(), Error> {
        let call = call.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "set the undo context",
                "the plugin has no such call",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread.
        unsafe { call(self.view.plugin(), value) };
        Ok(())
    }

    fn name(
        &self,
        call: Option<
            unsafe extern "C" fn(*const clap_sys::plugin::clap_plugin, *const std::ffi::c_char),
        >,
        name: Option<&str>,
    ) -> Result<(), Error> {
        let call = call.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "set the undo context",
                "the plugin has no such call",
            )
        })?;
        let c_name = name.map(CString::new).transpose().map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "set the undo context",
                "the name holds a NUL",
                e,
            )
        })?;
        // SAFETY: the plugin's own function; the name is null or NUL-terminated.
        unsafe {
            call(
                self.view.plugin(),
                c_name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
            );
        }
        Ok(())
    }
}

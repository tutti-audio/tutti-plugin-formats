//! `undo.h` (draft, `clap.undo/4`): a plugin's undo history merged into the host's.
//!
//! The plugin side is two extensions: [`PluginUndoDelta`] (`clap.undo_delta/4`) and [`PluginUndoContext`]
//! (`clap.undo_context/4`). What the plugin asks of the host arrives as [`HostEvent::Undo`](crate::host::HostEvent::Undo).

use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::Ordering;

use clap_sys::ext::draft::undo::{
    CLAP_EXT_UNDO_CONTEXT, CLAP_EXT_UNDO_DELTA, clap_plugin_undo_context, clap_plugin_undo_delta,
    clap_undo_delta_properties,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;

/// A change's delta (`change_made`'s `delta` and `delta_can_undo`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Delta {
    /// The delta's bytes, in the format [`UndoDeltaProperties`] announces.
    pub bytes: Vec<u8>,
    /// Whether the delta can undo, not only redo.
    pub can_undo: bool,
}

/// What a plugin asked of the host's undo history, in order.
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

/// The plugin's undo deltas (`clap_plugin_undo_delta`). Every call is `[main-thread]`.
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
    /// `get_delta_properties`.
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

    /// Whether the plugin can apply a delta of `format_version`.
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
                    Operation::UndoDeltaFormat,
                    ErrorKind::Malformed,
                    "the plugin has no can_use_delta_format_version",
                )
            })?;
        // SAFETY: the plugin's own function, on the main thread.
        Ok(unsafe { can(self.view.plugin(), format_version.get()) })
    }

    /// Undoes with `delta`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin refuses; [`ErrorKind::Malformed`] when it has no `undo`.
    pub fn undo(&mut self, format_version: Id, delta: &[u8]) -> Result<(), Error> {
        self.apply(self.view.ext().undo, format_version, delta)
    }

    /// Redoes with `delta`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin refuses; [`ErrorKind::Malformed`] when it has no `redo`.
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
                Operation::UndoDelta,
                ErrorKind::Refused,
                "the plugin refused the delta",
            )
        };
        let call = call.ok_or_else(|| {
            Error::new(
                Operation::UndoDelta,
                ErrorKind::Malformed,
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

/// The plugin's undo context (`clap_plugin_undo_context`).
///
/// Every call is `[main-thread & plugin-subscribed-to-undo-context]`: it is refused with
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
                Operation::UndoContext,
                ErrorKind::Refused,
                "the plugin did not subscribe to the undo context",
            ))
        }
    }

    /// Whether an undo is possible now.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] while the plugin is not subscribed; [`ErrorKind::Malformed`] when it has no
    /// such call.
    pub fn set_can_undo(&mut self, can_undo: bool) -> Result<(), Error> {
        self.subscribed()?;
        self.flag(self.view.ext().set_can_undo, can_undo)
    }

    /// Whether a redo is possible now.
    ///
    /// # Errors
    ///
    /// As [`set_can_undo`](Self::set_can_undo).
    pub fn set_can_redo(&mut self, can_redo: bool) -> Result<(), Error> {
        self.subscribed()?;
        self.flag(self.view.ext().set_can_redo, can_redo)
    }

    /// The name of the next undo step; `None` is none.
    ///
    /// # Errors
    ///
    /// As [`set_can_undo`](Self::set_can_undo), and [`ErrorKind::InvalidInput`] for a name with a NUL.
    pub fn set_undo_name(&mut self, name: Option<&str>) -> Result<(), Error> {
        self.subscribed()?;
        self.name(self.view.ext().set_undo_name, name)
    }

    /// The name of the next redo step; `None` is none.
    ///
    /// # Errors
    ///
    /// As [`set_undo_name`](Self::set_undo_name).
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
                Operation::UndoContext,
                ErrorKind::Malformed,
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
                Operation::UndoContext,
                ErrorKind::Malformed,
                "the plugin has no such call",
            )
        })?;
        let c_name = name.map(CString::new).transpose().map_err(|e| {
            Error::with_source(
                Operation::UndoContext,
                ErrorKind::InvalidInput,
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

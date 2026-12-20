//! `ivstcomponent.h` and `ivsteditcontroller.h` (`setState`, `getState`, `setComponentState`): a plugin's
//! state, saved into any [`Write`] + [`Seek`] and loaded from any [`Read`].
//!
//! A VST 3 plugin has **two** state blobs: the component's (`IComponent::getState`/`setState`: what the audio
//! processor needs to come back) and the edit controller's own (`IEditController::getState`/`setState`: what
//! the editor needs, a window size for example). A third call, `IEditController::setComponentState`, tells
//! the controller what the component's state was, so its parameters follow. A host does what the SDK's
//! preset code does, and [`PluginState`] does it for the app:
//!
//! 1. [`save_component`](PluginState::save_component) and [`save_controller`](PluginState::save_controller)
//!    write the two blobs, each into a writer of the app's;
//! 2. [`load`](PluginState::load) reads the component's blob once, gives it to the component's `setState`,
//!    gives the same bytes to the controller's `setComponentState`, and gives the controller's own blob to the
//!    controller's `setState`. There is no public way to call `setComponentState` alone: calling it is part of
//!    loading a component's state, and a host that forgot it would show the old parameters.
//!
//! A single-component plugin (its controller is its component, [`Plugin::has_separate_controller`] is
//! `false`) has one object and one state: [`save_controller`](PluginState::save_controller) and a controller
//! blob given to [`load`](PluginState::load) are [`ErrorKind::InvalidInput`], and `load` calls `setState`
//! once, not `setComponentState` as well.
//!
//! # `kNotImplemented`
//!
//! A plugin built on the SDK's base classes answers `kNotImplemented` from a state call it does not use
//! (`vstcomponent.cpp`, `vsteditcontroller.cpp`), and the SDK's own preset code accepts it for all four calls.
//! So it is success with nothing stored: a save that gets it writes whatever the plugin wrote (nothing),
//! and a load whose blob is empty never calls the plugin for that part. `kResultFalse` and every other code is
//! [`ErrorKind::Refused`]. A component that stores nothing is not an error, and an empty blob is a legal state.
//!
//! # The stream
//!
//! The plugin writes and reads through an `IBStream` the binding backs with the caller's value, see
//! [`stream`](crate::stream). A [`StateContext`] makes the stream answer `IStreamAttributes`, so the plugin
//! can tell a project from a preset: the `_with` methods take one.
//!
//! The loaded blobs are read to the end of their readers, once, and replayed from memory, so a plugin may
//! seek in what it reads and the app's reader needs no `Seek`.
//!
//! After a load, take [`Plugin::take_notices`](crate::plugin::Plugin::take_notices): a plugin that changed
//! its parameters, latency or tail says so there (`restartComponent`).
//!
//! # Errors
//!
//! Every call fails with [`Operation::StateSave`] or [`Operation::StateLoad`]: [`ErrorKind::Io`] (with the
//! `io::Error` as its source) and [`ErrorKind::Panicked`] are the app's reader or writer, [`ErrorKind::Refused`]
//! is the plugin's answer, [`ErrorKind::Malformed`] the plugin misusing the stream (a negative count, a
//! null buffer, a call from inside the writer), and [`ErrorKind::InvalidInput`] the app's argument or the
//! plugin using the stream from another thread. The first failure of the stream is the cause, whatever the
//! plugin answered after it.
//!
//! A load that fails after the component took its blob leaves the plugin with the part that was loaded.
//!
//! # Examples
//!
//! Save both blobs of a plugin, then load them back:
//!
//! ```no_run
//! use std::io::Cursor;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn roundtrip(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
//!     let separate = plugin.has_separate_controller();
//!     let state = plugin.state();
//!     let mut component = Cursor::new(Vec::new());
//!     state.save_component(&mut component)?;
//!     let mut controller = Cursor::new(Vec::new());
//!     if separate {
//!         state.save_controller(&mut controller)?;
//!     }
//!     let (component, controller) = (component.into_inner(), controller.into_inner());
//!     state.load(
//!         &mut component.as_slice(),
//!         separate.then_some(&mut controller.as_slice() as &mut dyn std::io::Read),
//!     )
//! }
//! ```
//!
//! [`Plugin::has_separate_controller`]: crate::plugin::Plugin::has_separate_controller
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Io`]: crate::ErrorKind::Io
//! [`ErrorKind::Panicked`]: crate::ErrorKind::Panicked
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`Operation::StateSave`]: crate::Operation::StateSave
//! [`Operation::StateLoad`]: crate::Operation::StateLoad

use std::fmt;
use std::io::{Cursor, Read, Seek, Write};
use std::marker::PhantomData;
use std::sync::Arc;

use tutti_vst3_sys::Steinberg::IBStream;
use tutti_vst3_sys::Steinberg::Vst::{IComponentTrait, IEditControllerTrait};

use crate::error::{Error, ErrorKind, Operation};
use crate::plugin::{Main, Parts};
pub use crate::stream::{StateContext, StateType};
use crate::stream::{StreamHandle, WriteSeek, read_all};
use crate::tresult::ok_or_not_implemented;

/// A plugin's state: the component's blob and the controller's. The module docs are the guide.
///
/// # Examples
///
/// ```no_run
/// # use tutti_vst3::plugin::{Inactive, Plugin};
/// fn snapshot(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, tutti_vst3::Error> {
///     let mut bytes = std::io::Cursor::new(Vec::new());
///     plugin.state().save_component(&mut bytes)?;
///     Ok(bytes.into_inner())
/// }
/// # let _ = snapshot;
/// ```
pub struct PluginState<'a, C> {
    parts: Parts<'a>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginState<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginState").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
enum Blob {
    Component,
    Controller,
}

const SAVE_REASONS: (&str, &str, &str) = (
    "the writer failed while the plugin saved its state",
    "the writer panicked while the plugin saved its state",
    "the plugin refused to save its state",
);
const LOAD_REASONS: (&str, &str, &str) = (
    "the reader failed while the plugin loaded its state",
    "the reader panicked while the plugin loaded its state",
    "the plugin refused the state",
);

impl<'a, C: Main> PluginState<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Self {
        Self {
            parts,
            _context: PhantomData,
        }
    }

    /// Saves the component's state into `out` (`IComponent::getState`).
    ///
    /// # Errors
    ///
    /// See the [module docs](self#errors): [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `out`,
    /// [`ErrorKind::Refused`] when the plugin answers `kResultFalse` or any code but `kResultOk` and
    /// `kNotImplemented`.
    pub fn save_component(&self, out: &mut (impl Write + Seek)) -> Result<(), Error> {
        self.save(Blob::Component, None, out)
    }

    /// As [`save_component`](Self::save_component), with a [`StateContext`] the plugin can read from the
    /// stream.
    ///
    /// # Errors
    ///
    /// As [`save_component`](Self::save_component).
    pub fn save_component_with(
        &self,
        context: &StateContext,
        out: &mut (impl Write + Seek),
    ) -> Result<(), Error> {
        self.save(Blob::Component, Some(context), out)
    }

    /// Saves the edit controller's own state into `out` (`IEditController::getState`).
    ///
    /// # Errors
    ///
    /// As [`save_component`](Self::save_component), and [`ErrorKind::InvalidInput`] when the plugin has no
    /// separate controller ([`Plugin::has_separate_controller`](crate::plugin::Plugin::has_separate_controller)):
    /// a single-component plugin has one state, and the plugin is not called.
    pub fn save_controller(&self, out: &mut (impl Write + Seek)) -> Result<(), Error> {
        self.save(Blob::Controller, None, out)
    }

    /// As [`save_controller`](Self::save_controller), with a [`StateContext`].
    ///
    /// # Errors
    ///
    /// As [`save_controller`](Self::save_controller).
    pub fn save_controller_with(
        &self,
        context: &StateContext,
        out: &mut (impl Write + Seek),
    ) -> Result<(), Error> {
        self.save(Blob::Controller, Some(context), out)
    }

    fn save(
        &self,
        which: Blob,
        context: Option<&StateContext>,
        out: &mut dyn WriteSeek,
    ) -> Result<(), Error> {
        let op = Operation::StateSave;
        let controller = match which {
            Blob::Component => None,
            Blob::Controller => Some(self.separate_controller(op)?),
        };
        let stream = StreamHandle::writer(
            out,
            self.parts.main.thread(),
            Some(Arc::clone(self.parts.shared)),
            context,
        );
        let raw = stream.as_ptr();
        let answer = match controller {
            // SAFETY: `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, on
            // the main thread; `raw` is a live stream for the length of the call.
            None => unsafe { self.parts.component.getState(raw) },
            // SAFETY: `[UI-thread & Connected]`, as above.
            Some(controller) => unsafe { controller.getState(raw) },
        };
        // The first failure of the stream is the cause, whatever the plugin answered.
        stream.finish(op, true, SAVE_REASONS)?;
        ok_or_not_implemented(op, answer, SAVE_REASONS.2)
    }

    /// The controller, when it is an object of its own.
    fn separate_controller(
        &self,
        op: Operation,
    ) -> Result<&'a tutti_vst3_sys::ComPtr<tutti_vst3_sys::Steinberg::Vst::IEditController>, Error>
    {
        match self.parts.controller {
            Some(controller) if !self.parts.single => Ok(controller),
            _ => Err(Error::new(
                op,
                ErrorKind::InvalidInput,
                "the plugin has no separate controller: its one object has one state",
            )),
        }
    }

    /// Loads a state: `component` is the component's blob, read to its end and given to
    /// `IComponent::setState` and then, so the controller's parameters follow, to
    /// `IEditController::setComponentState`; `controller`, when given, is the controller's own blob, read to
    /// its end and given to `IEditController::setState`.
    ///
    /// An empty blob never calls the plugin for its part. Both readers are read before the plugin is called,
    /// so a failing reader leaves the plugin as it was. A single-component plugin takes the component's blob
    /// with `setState` only.
    ///
    /// # Errors
    ///
    /// See the [module docs](self#errors): [`ErrorKind::InvalidInput`] without calling the plugin when
    /// `controller` is given and the plugin has no separate controller; [`ErrorKind::Io`] or
    /// [`ErrorKind::Panicked`] for a reader; [`ErrorKind::Refused`] when the plugin answers `kResultFalse`
    /// or any code but `kResultOk` and `kNotImplemented`.
    pub fn load(
        &self,
        component: &mut dyn Read,
        controller: Option<&mut dyn Read>,
    ) -> Result<(), Error> {
        self.load_in(None, component, controller)
    }

    /// As [`load`](Self::load), with a [`StateContext`] the plugin can read from each stream.
    ///
    /// # Errors
    ///
    /// As [`load`](Self::load).
    pub fn load_with(
        &self,
        context: &StateContext,
        component: &mut dyn Read,
        controller: Option<&mut dyn Read>,
    ) -> Result<(), Error> {
        self.load_in(Some(context), component, controller)
    }

    fn load_in(
        &self,
        context: Option<&StateContext>,
        component: &mut dyn Read,
        controller: Option<&mut dyn Read>,
    ) -> Result<(), Error> {
        let op = Operation::StateLoad;
        let reasons = (LOAD_REASONS.0, LOAD_REASONS.1);
        let own_controller = match controller {
            Some(_) => Some(self.separate_controller(op)?),
            None => None,
        };
        let component_bytes = read_all(component, op, reasons)?;
        let controller_bytes = match controller {
            Some(reader) => read_all(reader, op, reasons)?,
            None => Vec::new(),
        };
        if !component_bytes.is_empty() {
            self.replay(&component_bytes, context, |raw| {
                // SAFETY: `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, on
                // the main thread; `raw` is a live stream for the length of the call.
                unsafe { self.parts.component.setState(raw) }
            })?;
            if let (Some(controller), false) = (self.parts.controller, self.parts.single) {
                self.replay(&component_bytes, context, |raw| {
                    // SAFETY: `[UI-thread & Connected]`, as above.
                    unsafe { controller.setComponentState(raw) }
                })?;
            }
        }
        if let (Some(controller), false) = (own_controller, controller_bytes.is_empty()) {
            self.replay(&controller_bytes, context, |raw| {
                // SAFETY: `[UI-thread & Connected]`, as above.
                unsafe { controller.setState(raw) }
            })?;
        }
        Ok(())
    }

    /// Gives `bytes` to one call of the plugin as a stream it reads.
    fn replay(
        &self,
        bytes: &[u8],
        context: Option<&StateContext>,
        call: impl FnOnce(*mut IBStream) -> tutti_vst3_sys::Steinberg::tresult,
    ) -> Result<(), Error> {
        let op = Operation::StateLoad;
        let mut cursor = Cursor::new(bytes);
        let stream = StreamHandle::reader(
            &mut cursor,
            self.parts.main.thread(),
            Some(Arc::clone(self.parts.shared)),
            context,
        );
        let answer = call(stream.as_ptr());
        stream.finish(op, true, LOAD_REASONS)?;
        ok_or_not_implemented(op, answer, LOAD_REASONS.2)
    }
}

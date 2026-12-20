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
//! blob given to [`load`](PluginState::load) are [`ErrorKind::InvalidInput`], and `load` calls
//! `IComponent::setState` once, not `setComponentState` as well. The SDK's `PresetFile::loadPreset` also calls
//! `setComponentState` on a single object passed as the controller (`vstpresetfile.cpp:142-150`), and a
//! single object has two distinct state methods (`IComponent::setState` and `IEditController::setState`, kept
//! apart in `vstsinglecomponenteffect.h:22-28,81-82`): the second blob of such a plugin is unreachable here.
//!
//! # `kNotImplemented`
//!
//! A plugin built on the SDK's base classes answers `kNotImplemented` from a state call it does not use
//! (`vstcomponent.cpp`, `vsteditcontroller.cpp`), and the SDK's own preset code accepts it for all four calls.
//! So it is success with nothing stored: a save that gets it writes whatever the plugin wrote (nothing),
//! and a load whose blob is empty never calls the plugin for that part. Every other answer but `kResultOk` is an
//! error whose kind follows the answer (see [Errors](#errors)). A component that stores nothing is not an
//! error, and an empty blob is a legal state.
//!
//! # The stream
//!
//! The plugin writes and reads through an `IBStream` the binding backs with the caller's value. Its positions
//! are the blob's own: a plugin that seeks to 0 to patch the header it wrote patches its blob, not the bytes
//! the caller's writer holds before it (a `Cursor` the app already wrote a container header to is safe), and
//! `tell` and `getStreamSize` count from where the blob starts. A save needs `Write + Seek` for that reason
//! (a `Vec<u8>` is not `Seek`: wrap it in a `Cursor`). A [`StateContext`] makes the stream answer
//! `IStreamAttributes`, so the plugin can tell a project from a preset:
//! [`in_context`](PluginState::in_context) gives a view that passes one. Every stream is lent to the plugin for
//! one call: when the call returns it is inert (it answers `kResultFalse` and never reaches the app's value),
//! and it is parked, never freed, while the module lives (see
//! [`Plugin::parked_objects`](crate::plugin::Plugin::parked_objects)).
//!
//! The loaded blobs are read to the end of their readers, once, and replayed from memory, so a plugin may
//! seek in what it reads and the app's reader needs no `Seek`. A reader holding more than one state is
//! consumed whole (hand it a `take(len)` of the blob), and a blob longer than [`MAX_BLOB_LEN`] is
//! [`ErrorKind::InvalidInput`]: the app's reader may be endless, memory is not.
//!
//! An empty component blob never calls the plugin (not even `setComponentState`), where the SDK's
//! `PresetFile::restoreComponentState` calls `setState` with an empty stream and skips only an empty
//! controller blob (`vstpresetfile.cpp:475`, `:526`): a load of nothing is a no-op here.
//!
//! After a load, take [`Plugin::take_notices`](crate::plugin::Plugin::take_notices): a plugin that changed
//! its parameters, latency or tail says so there (`restartComponent`).
//!
//! # Errors
//!
//! Every call fails with [`Operation::StateSave`] or [`Operation::StateLoad`]: [`ErrorKind::Io`] (with the
//! `io::Error` as its source) and [`ErrorKind::Panicked`] are the app's reader or writer, [`ErrorKind::Refused`]
//! is the plugin's answer `kResultFalse`, `kInvalidArgument` or `kInternalError` ([`ErrorKind::Unsupported`] for
//! `kNoInterface`, [`ErrorKind::WrongState`] for `kNotInitialized`, [`ErrorKind::OutOfMemory`] for
//! `kOutOfMemory`, [`ErrorKind::Malformed`] for a code no header defines; the `tresult` stays on the error),
//! [`ErrorKind::Malformed`] the plugin misusing the stream (a negative count, a
//! null buffer, a call from another thread, a read of a save stream, a write to a load stream), and
//! [`ErrorKind::InvalidInput`] the app's argument (a controller blob for a single-component plugin, a blob
//! over [`MAX_BLOB_LEN`]). A seek before the blob's start is not a failure: the plugin gets
//! `kInvalidArgument`. The first failure of the stream is the cause, whatever the
//! plugin answered after it.
//!
//! A load that fails after the component took its blob leaves the plugin with the part that was loaded. A load
//! whose reader fails, panics or is too long fails before the plugin is called, and leaves it as it was.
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
//!     let mut controller = controller.as_slice();
//!     state.load(
//!         &mut component.as_slice(),
//!         separate.then_some(&mut controller as &mut dyn std::io::Read),
//!     )
//! }
//! ```
//!
//! [`Plugin::has_separate_controller`]: crate::plugin::Plugin::has_separate_controller
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`ErrorKind::WrongState`]: crate::ErrorKind::WrongState
//! [`ErrorKind::OutOfMemory`]: crate::ErrorKind::OutOfMemory
//! [`ErrorKind::Io`]: crate::ErrorKind::Io
//! [`ErrorKind::Panicked`]: crate::ErrorKind::Panicked
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`Operation::StateSave`]: crate::Operation::StateSave
//! [`Operation::StateLoad`]: crate::Operation::StateLoad

use std::ffi::CString;
use std::fmt;
use std::io::{Cursor, Read, Seek, Write};
use std::marker::PhantomData;
use std::sync::Arc;

use tutti_vst3_sys::Steinberg::IBStream;
use tutti_vst3_sys::Steinberg::Vst::{IComponentTrait, IEditControllerTrait};

use crate::callbacks::Item;
use crate::error::{Error, ErrorKind, Operation};
use crate::plugin::{Main, Parts};
use crate::stream::{StreamHandle, WriteSeek, read_all};
use crate::tresult::ok_or_not_implemented;

/// What a state is for (`PresetAttributes::kStateType`, `vstpresetkeys.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum StateType {
    /// The state of a plugin in a project (`kProject`, "Project").
    Project,
    /// The state a plugin starts with (`kDefault`, "Default").
    Default,
    /// A preset of one track (`kTrackPreset`, "TrackPreset").
    TrackPreset,
}

impl StateType {
    fn key_text(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Default => "Default",
            Self::TrackPreset => "TrackPreset",
        }
    }
}

/// The context of a state a plugin saves or loads: it makes the stream answer `IStreamAttributes`.
///
/// The stream's attribute list holds `StateType` and, when given, `Name`, `FileName` and `FilePathString`
/// (`vstpresetkeys.h`); `getFileName` answers the file stem or `kResultFalse` when none was given. The SDK
/// gives the two file names different meanings, and so does the context: [`file_stem`](Self::file_stem) is
/// `IStreamAttributes::getFileName`, "filename (without file extension)" (`ivstattributes.h:139`), and
/// [`file_name`](Self::file_name) is the attribute `PresetAttributes::kFileName`, "filename of the preset
/// (including extension)" (`vstpresetkeys.h:43`). A plugin asks for the stream's attributes with
/// `queryInterface`; without a context the stream answers `kNoInterface`.
///
/// A string with a NUL cannot be one `TChar` string: it is cut at the NUL, as the plugin would read it;
/// `getFileName` holds 127 UTF-16 units at most.
///
/// Build one with [`new`](Self::new) and the `with_` methods; the fields are public to read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StateContext {
    /// What the state is for.
    pub kind: StateType,
    /// The preset's or project's name (`PresetAttributes::kName`).
    pub name: Option<String>,
    /// The file's name without its extension: what `IStreamAttributes::getFileName` answers.
    pub file_stem: Option<String>,
    /// The file's name with its extension: the attribute `PresetAttributes::kFileName`.
    pub file_name: Option<String>,
    /// The file's path (`PresetAttributes::kFilePathStringType`).
    pub file_path: Option<String>,
}

impl StateContext {
    /// A context of `kind` with no name and no file.
    #[must_use]
    pub fn new(kind: StateType) -> Self {
        Self {
            kind,
            name: None,
            file_stem: None,
            file_name: None,
            file_path: None,
        }
    }

    /// The context with the name `name`.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The context with the file name without its extension (`getFileName`), "lead" for `lead.vstpreset`.
    #[must_use]
    pub fn with_file_stem(mut self, file_stem: impl Into<String>) -> Self {
        self.file_stem = Some(file_stem.into());
        self
    }

    /// The context with the file name with its extension (`kFileName`), "lead.vstpreset".
    #[must_use]
    pub fn with_file_name(mut self, file_name: impl Into<String>) -> Self {
        self.file_name = Some(file_name.into());
        self
    }

    /// The context with the file path `file_path`.
    #[must_use]
    pub fn with_file_path(mut self, file_path: impl Into<String>) -> Self {
        self.file_path = Some(file_path.into());
        self
    }

    /// The attributes the stream's list holds.
    pub(crate) fn items(&self) -> Vec<(CString, Item)> {
        let text = |value: &str| Item::Text(value.encode_utf16().take_while(|&u| u != 0).collect());
        let mut items = vec![(c"StateType".to_owned(), text(self.kind.key_text()))];
        for (key, value) in [
            (c"Name", &self.name),
            (c"FileName", &self.file_name),
            (c"FilePathString", &self.file_path),
        ] {
            if let Some(value) = value {
                items.push((key.to_owned(), text(value)));
            }
        }
        items
    }
}

/// The most bytes [`PluginState::load`] reads of one blob: 256 MiB. A reader that holds more is
/// [`ErrorKind::InvalidInput`], so an endless reader cannot exhaust memory.
pub const MAX_BLOB_LEN: usize = 256 << 20;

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
    context: Option<StateContext>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginState<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginState")
            .field("plugin", &self.parts.shared.id)
            .field("context", &self.context)
            .finish_non_exhaustive()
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
const READ_REASONS: (&str, &str, &str) = (
    LOAD_REASONS.0,
    LOAD_REASONS.1,
    "a state blob is longer than MAX_BLOB_LEN",
);

impl<'a, C: Main> PluginState<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Self {
        Self {
            parts,
            context: None,
            _context: PhantomData,
        }
    }

    /// The same view with a [`StateContext`] the plugin can read from every stream it is given.
    #[must_use]
    pub fn in_context(&self, context: &StateContext) -> PluginState<'a, C> {
        PluginState {
            parts: self.parts,
            context: Some(context.clone()),
            _context: PhantomData,
        }
    }

    /// Saves the component's state into `out` (`IComponent::getState`), from where `out` stands: the plugin's
    /// positions are relative to it.
    ///
    /// # Errors
    ///
    /// With [`Operation::StateSave`]; see the [module docs](self#errors): [`ErrorKind::Io`] or
    /// [`ErrorKind::Panicked`] for `out`, [`ErrorKind::Malformed`] when the plugin misuses the stream,
    /// [`ErrorKind::Refused`] (or the kind the answer names) when the plugin answers anything but `kResultOk`
    /// and `kNotImplemented`.
    pub fn save_component(&self, out: &mut (impl Write + Seek)) -> Result<(), Error> {
        self.save(Blob::Component, out)
    }

    /// Saves the edit controller's own state into `out` (`IEditController::getState`).
    ///
    /// # Errors
    ///
    /// As [`save_component`](Self::save_component) (`getState` of the controller), and
    /// [`ErrorKind::InvalidInput`] when the plugin has no
    /// separate controller ([`Plugin::has_separate_controller`](crate::plugin::Plugin::has_separate_controller)):
    /// a single-component plugin has one state, and the plugin is not called.
    pub fn save_controller(&self, out: &mut (impl Write + Seek)) -> Result<(), Error> {
        self.save(Blob::Controller, out)
    }

    fn save(&self, which: Blob, out: &mut dyn WriteSeek) -> Result<(), Error> {
        let op = Operation::StateSave;
        let controller = match which {
            Blob::Component => None,
            Blob::Controller => Some(self.separate_controller(op)?),
        };
        let stream = StreamHandle::writer(
            out,
            self.parts.main.thread(),
            Some(Arc::clone(self.parts.shared)),
            self.context.as_ref(),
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
    /// An empty blob never calls the plugin for its part (an empty component blob skips `setComponentState`
    /// too). A blob longer than [`MAX_BLOB_LEN`] is [`ErrorKind::InvalidInput`]. Both readers are read before
    /// the plugin is called, so a failing reader leaves the plugin as it was. A single-component plugin takes
    /// the component's blob with `setState` only.
    ///
    /// # Errors
    ///
    /// With [`Operation::StateLoad`]; see the [module docs](self#errors): [`ErrorKind::InvalidInput`] without calling
    /// the plugin when `controller` is given and the plugin has no separate controller, or a blob is over
    /// [`MAX_BLOB_LEN`]; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for a reader (the plugin is not called);
    /// [`ErrorKind::Malformed`] when the plugin misuses the stream; [`ErrorKind::Refused`] (or the kind the
    /// answer names) when the plugin answers anything but `kResultOk` and `kNotImplemented`. The first call to
    /// fail ends the load: a component that refuses its blob is not followed by the controller.
    pub fn load(
        &self,
        component: &mut dyn Read,
        controller: Option<&mut dyn Read>,
    ) -> Result<(), Error> {
        let op = Operation::StateLoad;
        let context = self.context.as_ref();
        let own_controller = match controller {
            Some(_) => Some(self.separate_controller(op)?),
            None => None,
        };
        let component_bytes = read_all(component, MAX_BLOB_LEN, op, READ_REASONS)?;
        let controller_bytes = match controller {
            Some(reader) => read_all(reader, MAX_BLOB_LEN, op, READ_REASONS)?,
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

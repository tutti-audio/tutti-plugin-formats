use std::ffi::CString;
use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;
use std::sync::Arc;

use tutti_vst3_sys::Steinberg::IBStream;
use tutti_vst3_sys::Steinberg::Vst::{IComponentTrait, IEditControllerTrait};

use crate::callbacks::Item;
use crate::error::{Call, Error, ErrorKind};
use crate::id::ClassId;
use crate::plugin::{Main, Parts};
use crate::preset::PresetFile;
use crate::stream::{StreamHandle, read_all, write_all};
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

/// The most bytes of one blob: 256 MiB. It bounds what [`PluginState::load_component`] and
/// [`PluginState::load_controller`] read, what [`PresetFile::read`](crate::PresetFile::read) reads of one file,
/// what is read of one program's or unit's data, and what a plugin may write in one save. A reader that holds more is [`ErrorKind::InvalidInput`]; a plugin
/// that writes past it is [`ErrorKind::Malformed`].
pub const MAX_BLOB_LEN: usize = 256 << 20;

/// A plugin's state: the component's blob and the controller's. The module docs are the guide.
///
/// # Examples
///
/// ```no_run
/// # use tutti_vst3::{Inactive, Plugin};
/// fn snapshot(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, tutti_vst3::Error> {
///     let mut bytes = Vec::new();
///     plugin.state().save_component(&mut bytes)?;
///     Ok(bytes)
/// }
/// # let _ = snapshot;
/// ```
pub struct PluginState<'a, C> {
    parts: Parts<'a>,
    class: ClassId,
    context: Option<StateContext>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginState<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginState")
            .field("plugin", &self.parts.host_state.id)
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
const LOAD_REASONS: (&str, &str) = (
    "the reader failed while the plugin loaded its state",
    "the reader panicked while the plugin loaded its state",
);
const READ_REASONS: (&str, &str, &str) = (
    LOAD_REASONS.0,
    LOAD_REASONS.1,
    "a state blob is longer than MAX_BLOB_LEN",
);

impl<'a, C: Main> PluginState<'a, C> {
    pub(crate) fn new(parts: Parts<'a>, class: ClassId) -> Self {
        Self {
            parts,
            class,
            context: None,
            _context: PhantomData,
        }
    }

    /// The same view with a [`StateContext`] the plugin can read from every stream it is given.
    #[must_use]
    pub fn in_context(&self, context: &StateContext) -> PluginState<'a, C> {
        PluginState {
            parts: self.parts,
            class: self.class,
            context: Some(context.clone()),
            _context: PhantomData,
        }
    }

    /// Writes the component's state to `out` (`IComponent::getState`).
    ///
    /// The plugin writes into memory, where it may seek as it likes; `out` then gets the whole blob with
    /// [`write_all`](Write::write_all). When the plugin fails, `out` is not touched. It is not flushed.
    ///
    /// # Errors
    ///
    /// With "save the state"; see the [module docs](crate#errors): [`ErrorKind::Io`] or
    /// [`ErrorKind::Panicked`] for `out` (which may then hold part of the blob), [`ErrorKind::Malformed`] when
    /// the plugin misuses the stream or writes more than [`MAX_BLOB_LEN`] bytes, [`ErrorKind::Refused`] (or the
    /// kind the answer names) when the plugin answers anything but `kResultOk` and `kNotImplemented`.
    pub fn save_component(&self, mut out: impl Write) -> Result<(), Error> {
        self.save(Blob::Component, &mut out)
    }

    /// Writes the edit controller's own state to `out` (`IEditController::getState`). A single-component
    /// plugin has it too, beside its component's: the one object has both methods
    /// (`vstsinglecomponenteffect.h`).
    ///
    /// # Errors
    ///
    /// As [`save_component`](Self::save_component) (`getState` of the controller), and
    /// [`ErrorKind::InvalidInput`] when the plugin has no edit controller
    /// ([`Plugin::has_controller`](crate::Plugin::has_controller)).
    pub fn save_controller(&self, mut out: impl Write) -> Result<(), Error> {
        self.save(Blob::Controller, &mut out)
    }

    /// The plugin's state as a preset of its class: the component's blob and, when the plugin has an edit
    /// controller, the controller's ([`save_component`](Self::save_component),
    /// [`save_controller`](Self::save_controller)). It holds no program data and no meta info: the app fills those.
    ///
    /// # Errors
    ///
    /// Those of [`save_component`](Self::save_component) and [`save_controller`](Self::save_controller).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_vst3::{Inactive, Plugin};
    /// fn preset_file(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, tutti_vst3::Error> {
    ///     let mut file = Vec::new();
    ///     plugin.state().save_preset()?.write(&mut file)?;
    ///     Ok(file)
    /// }
    /// # let _ = preset_file;
    /// ```
    pub fn save_preset(&self) -> Result<PresetFile, Error> {
        let mut preset = PresetFile::new(self.class);
        let mut component = Vec::new();
        self.save_component(&mut component)?;
        preset.component = Some(component);
        if self.parts.controller.is_some() {
            let mut controller = Vec::new();
            self.save_controller(&mut controller)?;
            preset.controller = Some(controller);
        }
        Ok(preset)
    }

    /// Gives a preset's state to the plugin: [`load_component`](Self::load_component), then
    /// [`load_controller`](Self::load_controller) when the preset holds a controller blob and the plugin has an edit
    /// controller, as the SDK's `PresetFile::loadPreset` does. The preset's program data and meta info are left to
    /// the app.
    ///
    /// # Errors
    ///
    /// With "load the state": [`ErrorKind::InvalidInput`], with the plugin not called, for a preset of another
    /// class or one with no component state; otherwise those of [`load_component`](Self::load_component) and
    /// [`load_controller`](Self::load_controller).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_vst3::{Inactive, Plugin, PresetFile};
    /// fn restore(plugin: &mut Plugin<Inactive>, file: &[u8]) -> Result<(), tutti_vst3::Error> {
    ///     plugin.state().load_preset(&PresetFile::read(file)?)
    /// }
    /// # let _ = restore;
    /// ```
    pub fn load_preset(&self, preset: &PresetFile) -> Result<(), Error> {
        let refuse = |what| Error::new(Call::StateLoad, ErrorKind::InvalidInput, what);
        if preset.class_id != self.class {
            return Err(refuse("the preset is for another class"));
        }
        let component = preset
            .component
            .as_deref()
            .ok_or_else(|| refuse("the preset holds no component state"))?;
        self.load_component(component)?;
        match preset.controller.as_deref() {
            Some(controller) if self.parts.controller.is_some() => self.load_controller(controller),
            _ => Ok(()),
        }
    }

    fn save(&self, which: Blob, out: &mut dyn Write) -> Result<(), Error> {
        let op = Call::StateSave;
        let controller = match which {
            Blob::Component => None,
            Blob::Controller => Some(self.edit_controller(op)?),
        };
        let stream = StreamHandle::writer(
            self.parts.main.thread(),
            Some(Arc::clone(self.parts.host_state)),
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
        // A misused stream is the cause, whatever the plugin answered.
        let bytes = stream.finish(op)?;
        ok_or_not_implemented(op, answer, SAVE_REASONS.2)?;
        write_all(out, &bytes, op, SAVE_REASONS)
    }
    /// The edit controller, for a call that needs one.
    fn edit_controller(
        &self,
        op: Call,
    ) -> Result<&'a tutti_vst3_sys::ComPtr<tutti_vst3_sys::Steinberg::Vst::IEditController>, Error>
    {
        self.parts.controller.ok_or_else(|| {
            Error::new(
                op,
                ErrorKind::InvalidInput,
                "the plugin has no edit controller",
            )
        })
    }

    /// Reads the component's state from `reader`, to its end, and gives it to the plugin:
    /// `IComponent::setState` and then, so that the edit controller's parameters follow,
    /// `IEditController::setComponentState`, on a single-component plugin's one object too.
    ///
    /// Call this before [`load_controller`](Self::load_controller), as the SDK's `PresetFile::loadPreset` does:
    /// the controller is first told the component's state, then given its own, so that its own has the last
    /// word.
    ///
    /// The reader is read before the plugin is called, so a failing reader leaves the plugin as it was. An
    /// empty blob does not call the plugin.
    ///
    /// # Errors
    ///
    /// With "load the state"; see the [module docs](crate#errors): [`ErrorKind::InvalidInput`] for more than
    /// [`MAX_BLOB_LEN`] bytes; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `reader`;
    /// [`ErrorKind::Malformed`] when the plugin misuses the stream; [`ErrorKind::Refused`] (or the kind the
    /// answer names) when the plugin answers anything but `kResultOk` and `kNotImplemented`; the reason names
    /// the call. A component that refuses its state is not followed by `setComponentState`.
    pub fn load_component(&self, mut reader: impl Read) -> Result<(), Error> {
        self.load(Blob::Component, &mut reader)
    }

    /// Reads the edit controller's own state from `reader`, to its end, and gives it to
    /// `IEditController::setState`. Load the component's state first
    /// ([`load_component`](Self::load_component)).
    ///
    /// # Errors
    ///
    /// As [`load_component`](Self::load_component) (`setState` of the controller), and
    /// [`ErrorKind::InvalidInput`], with `reader` not read, when the plugin has no edit controller
    /// ([`Plugin::has_controller`](crate::Plugin::has_controller)).
    pub fn load_controller(&self, mut reader: impl Read) -> Result<(), Error> {
        self.load(Blob::Controller, &mut reader)
    }

    fn load(&self, which: Blob, reader: &mut dyn Read) -> Result<(), Error> {
        let op = Call::StateLoad;
        let controller = match which {
            Blob::Component => None,
            Blob::Controller => Some(self.edit_controller(op)?),
        };
        let bytes = read_all(reader, MAX_BLOB_LEN, op, READ_REASONS)?;
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(controller) = controller {
            let refused = "the controller refused its state (setState)";
            self.replay(bytes, refused, |raw| {
                // SAFETY: `[UI-thread & Connected]`, on the main thread; `raw` is a live stream for the
                // length of the call.
                unsafe { controller.setState(raw) }
            })?;
            return Ok(());
        }
        let refused = "the component refused its state (setState)";
        let bytes = self.replay(bytes, refused, |raw| {
            // SAFETY: `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, on
            // the main thread; `raw` is a live stream for the length of the call.
            unsafe { self.parts.component.setState(raw) }
        })?;
        if let Some(controller) = self.parts.controller {
            let refused = "the controller refused the component's state (setComponentState)";
            self.replay(bytes, refused, |raw| {
                // SAFETY: `[UI-thread & Connected]`, as above.
                unsafe { controller.setComponentState(raw) }
            })?;
        }
        Ok(())
    }

    /// Gives `bytes` to one call of the plugin as a stream it reads, and returns them; `refused` is the reason
    /// when it refuses them.
    fn replay(
        &self,
        bytes: Vec<u8>,
        refused: &'static str,
        call: impl FnOnce(*mut IBStream) -> tutti_vst3_sys::Steinberg::tresult,
    ) -> Result<Vec<u8>, Error> {
        let op = Call::StateLoad;
        let stream = StreamHandle::reader(
            bytes,
            self.parts.main.thread(),
            Some(Arc::clone(self.parts.host_state)),
            self.context.as_ref(),
        );
        self.parts.host_state.mark_used();
        let answer = call(stream.as_ptr());
        let bytes = stream.finish(op)?;
        ok_or_not_implemented(op, answer, refused)?;
        Ok(bytes)
    }
}

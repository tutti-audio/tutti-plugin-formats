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

/// Why a plugin's state is saved or loaded (`PresetAttributes::kStateType`, `vstpresetkeys.h`).
///
/// A plugin may save less in a preset than in a project. Say which with a [`StateContext`].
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

/// Where a state comes from or goes to, such as a project or a preset file.
///
/// Give one to [`PluginState::in_context`], and the plugin can tell the two apart. It can also show
/// the preset's name in its window.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{StateContext, StateType};
///
/// let context = StateContext::new(StateType::TrackPreset)
///     .with_name("Warm Lead")
///     .with_file_stem("warm-lead")
///     .with_file_name("warm-lead.vstpreset")
///     .with_file_path("/presets/warm-lead.vstpreset");
/// assert_eq!(context.file_stem.as_deref(), Some("warm-lead"));
/// ```
///
/// # What the plugin reads
///
/// A plugin asks the stream for `IStreamAttributes` with `queryInterface`. Without a context, the
/// stream answers `kNoInterface`.
///
/// The attribute list has `StateType` and, when given, `Name`, `FileName` and `FilePathString`
/// (`vstpresetkeys.h`). `getFileName` answers the file stem, or `kResultFalse` when none was given.
///
/// The SDK gives the two file names different meanings:
///
/// - [`file_stem`](Self::file_stem) is `IStreamAttributes::getFileName`, "filename (without file
///   extension)" (`ivstattributes.h:139`);
/// - [`file_name`](Self::file_name) is `PresetAttributes::kFileName`, "filename of the preset
///   (including extension)" (`vstpresetkeys.h:43`).
///
/// A string with a NUL cannot be one `TChar` string, so it is cut at the NUL, as the plugin would
/// read it. `getFileName` answers 127 UTF-16 units at most.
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
    /// Creates a context of `kind` with no name and no file.
    ///
    /// See [`StateContext`] for an example.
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

    /// Sets the name of the preset or project.
    ///
    /// See [`StateContext`] for an example.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the file name without its extension, "lead" for `lead.vstpreset`.
    ///
    /// See [`StateContext`] for an example.
    #[must_use]
    pub fn with_file_stem(mut self, file_stem: impl Into<String>) -> Self {
        self.file_stem = Some(file_stem.into());
        self
    }

    /// Sets the file name with its extension, "lead.vstpreset".
    ///
    /// See [`StateContext`] for an example.
    #[must_use]
    pub fn with_file_name(mut self, file_name: impl Into<String>) -> Self {
        self.file_name = Some(file_name.into());
        self
    }

    /// Sets the path of the file.
    ///
    /// See [`StateContext`] for an example.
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

/// The most bytes of one saved state: 256 MiB.
///
/// It bounds what is read by [`PluginState::load_component`], [`PluginState::load_controller`] and
/// [`PresetFile::read`](crate::PresetFile::read), what is read of one program's or unit's data, and
/// what a plugin may write in one save. A reader with more is [`ErrorKind::InvalidInput`], and a
/// plugin that writes past it is [`ErrorKind::Malformed`].
pub const MAX_BLOB_LEN: usize = 256 << 20;

/// A plugin's state: everything it needs to sound again as the user left it.
///
/// A host saves it in its project files and presets. Ask for it with
/// [`Plugin::state`](crate::Plugin::state).
///
/// The bytes are the plugin's own, and the app only keeps them. You can write them to any
/// [`Write`] and read them from any [`Read`].
///
/// # Examples
///
/// To keep a plugin's sound, use a preset, and give it back later:
///
/// ```
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_units::Normalized;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// let gain = ParamId::new(7);
/// let saved = plugin.state().save_preset()?;
/// assert_eq!(plugin.params().ok_or("no controller")?.value(gain)?.get(), 0.5);
///
/// plugin.params().ok_or("no controller")?.set_value(gain, Normalized::MIN)?;
///
/// // The preset brings the gain back.
/// plugin.state().load_preset(&saved)?;
/// assert_eq!(plugin.params().ok_or("no controller")?.value(gain)?.get(), 0.5);
/// # Ok(())
/// # }
/// ```
///
/// # The two halves
///
/// A VST 3 plugin has two states:
///
/// - the component's (the audio half): what it needs to sound the same;
/// - the edit controller's (the half behind the window): such as the window's size.
///
/// [`save_preset`](Self::save_preset) and [`load_preset`](Self::load_preset) handle both. To keep
/// them apart, save with [`save_component`](Self::save_component) and
/// [`save_controller`](Self::save_controller). Load the component's first, so that the controller
/// has the last word on its own settings.
///
/// A single-component plugin (one object for both halves) has both states too, since the SDK's
/// `SingleComponentEffect` renames the controller's calls (`vstsinglecomponenteffect.h`). A plugin
/// with no edit controller has the component's only.
///
/// A new plugin's controller is already told its component's state, by
/// [`Factory::create_plugin`](crate::Factory::create_plugin).
///
/// # How a load goes
///
/// [`load_component`](Self::load_component) reads the blob once, gives it to the component's
/// `setState` and gives the same bytes to the controller's `setComponentState`.
/// [`Factory::create_plugin`](crate::Factory::create_plugin) makes the same pair of calls with the
/// component's own state. A side that refuses there is no error.
///
/// The controller is told the component's state and then given its own, as in the SDK's
/// `PresetFile::loadPreset`. For a single-component plugin, the SDK's preset code makes the same
/// calls whenever there is an edit controller, without asking whether it is the component. So does
/// the binding, at creation too.
///
/// With no edit controller, [`save_controller`](Self::save_controller) and
/// [`load_controller`](Self::load_controller) are [`ErrorKind::InvalidInput`], and `load_component`
/// calls `setState` only.
///
/// An empty component blob never calls the plugin, not even `setComponentState`: a load of nothing
/// is a no-op here. The SDK's `PresetFile::restoreComponentState` calls `setState` with an empty
/// stream and skips only an empty controller blob (`vstpresetfile.cpp:475`, `:526`).
///
/// # After loading
///
/// Read [`Plugin::take_notices`](crate::Plugin::take_notices): a plugin that changed its
/// parameters, latency or tail says so there.
///
/// # How the bytes move
///
/// The plugin reads and writes a buffer in memory, never your reader or writer. A save writes the
/// finished blob to your writer with [`write_all`](std::io::Write::write_all), so no `Seek` is
/// needed.
///
/// A load reads your reader to its end before the plugin is called. A reader with more than one
/// state in it is consumed whole, so give it `take(len)` of the one blob.
///
/// A blob is at most [`MAX_BLOB_LEN`] bytes.
///
/// A plugin built on the SDK's base classes answers `kNotImplemented` for a state it does not use.
/// That is success with nothing stored, as in the SDK's own preset code. An empty blob is a legal
/// state, and loading one never calls the plugin.
///
/// # The stream
///
/// The plugin reads and writes through an `IBStream`, a heap COM object
/// ([`PinnedWrapper`](tutti_vst3_sys::PinnedWrapper)). The plugin gets a pointer for one call, and
/// no count frees it under the binding: a plugin that releases the stream once too often is
/// harmless.
///
/// When the call returns, the stream is inert, its buffer is taken back and every later call
/// answers `kResultFalse`. The small object is then parked, never freed: a plugin may call it from
/// any thread, or keep its pointer with or without a count
/// ([`Counts::parked_objects`](crate::Counts::parked_objects)).
///
/// When its count is at the host's own, the next stream of its kind takes it back. When the plugin
/// still has it, it is never used again. The module frees what is parked after its library is
/// unloaded, except what the plugin holds a count on then, which is never freed.
///
/// After the first misuse of a stream, every later call on it answers `kResultFalse`.
/// `setStreamSize` answers `kResultFalse` always.
///
/// ## Positions
///
/// Every position the plugin sees (`seek`, `tell`, `getStreamSize`) counts from the start of its
/// own blob. A plugin that seeks to 0 to patch the header it wrote cannot reach bytes your writer
/// already has.
///
/// The binding reads these calls as the SDK's `MemoryStream` does
/// (`public.sdk/source/common/memorystream.cpp`):
///
/// - a seek past the end is allowed (lines 134-158): a write then extends the stream, and a read
///   answers 0 bytes (lines 61-98);
/// - `tell` with a null pointer answers `kInvalidArgument` (lines 160-167);
/// - a null `result` of `seek` is allowed.
///
/// A seek to before the start is a case the SDK leaves undefined: its cursor goes negative and a
/// later read copies from before the buffer. Here it answers `kInvalidArgument` and leaves the
/// position, and the stream stays usable. An unknown seek mode answers `kInvalidArgument` too,
/// where the SDK ignores it.
///
/// # Errors
///
/// Every call fails with "save the state" or "load the state":
///
/// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`]: your reader or writer. The `io::Error` is the
///   source.
/// - [`ErrorKind::Refused`]: the plugin answered `kResultFalse`, `kInvalidArgument` or
///   `kInternalError`. Other answers are [`ErrorKind::Unsupported`] (`kNoInterface`),
///   [`ErrorKind::WrongState`] (`kNotInitialized`), [`ErrorKind::OutOfMemory`] or
///   [`ErrorKind::Malformed`], and the `tresult` stays on the error.
/// - [`ErrorKind::Malformed`]: the plugin misused the stream (a negative count, a null buffer, a
///   call from another thread, a read of a save stream, a write to a load stream, or a write past
///   [`MAX_BLOB_LEN`]). The first misuse is the cause, whatever the plugin answered after it.
/// - [`ErrorKind::InvalidInput`]: your argument (the controller's state of a plugin with no edit
///   controller, or a blob over [`MAX_BLOB_LEN`]).
///
/// A seek before the start of the blob is not a failure: the plugin gets `kInvalidArgument`.
///
/// A save whose writer fails or panics may leave part of the blob in it. A load that fails after
/// the component took its blob leaves the plugin with that part loaded. A load whose reader fails,
/// panics or is too long leaves the plugin as it was.
///
/// Every state of the plugin offers it.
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

    /// Returns the same view, with a [`StateContext`] the plugin can read while it saves or loads.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{StateContext, StateType};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let project = StateContext::new(StateType::Project).with_name("My Song");
    /// let mut bytes = Vec::new();
    /// plugin.state().in_context(&project).save_component(&mut bytes)?;
    /// assert!(!bytes.is_empty());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn in_context(&self, context: &StateContext) -> PluginState<'a, C> {
        PluginState {
            parts: self.parts,
            class: self.class,
            context: Some(context.clone()),
            _context: PhantomData,
        }
    }

    /// Writes the state of the audio half to `out` (`IComponent::getState`).
    ///
    /// `out` gets the whole blob at once, after the plugin is done, and is not flushed. When the
    /// plugin fails, `out` is not touched.
    ///
    /// # Errors
    ///
    /// With "save the state":
    ///
    /// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `out`, which may then have part of the
    ///   blob;
    /// - [`ErrorKind::Malformed`] when the plugin misuses the stream or writes more than
    ///   [`MAX_BLOB_LEN`] bytes;
    /// - [`ErrorKind::Refused`], or the kind the answer names, for any answer but `kResultOk` and
    ///   `kNotImplemented`.
    ///
    /// # Examples
    ///
    /// The test plugin's state is its gain, as a little-endian `f32`:
    ///
    /// ```
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut bytes = Vec::new(); // or a `std::fs::File`
    /// plugin.state().save_component(&mut bytes)?;
    /// assert_eq!(bytes, 1.0_f32.to_le_bytes());
    /// # Ok(())
    /// # }
    /// ```
    pub fn save_component(&self, mut out: impl Write) -> Result<(), Error> {
        self.save(Blob::Component, &mut out)
    }

    /// Writes the edit controller's own state to `out` (`IEditController::getState`).
    ///
    /// # Errors
    ///
    /// As [`save_component`](Self::save_component), and [`ErrorKind::InvalidInput`] when the plugin
    /// has no edit controller ([`Plugin::has_controller`](crate::Plugin::has_controller)).
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut bytes = Vec::new();
    /// plugin.state().save_controller(&mut bytes)?;
    ///
    /// // Later, after `load_component`:
    /// plugin.state().load_controller(bytes.as_slice())?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn save_controller(&self, mut out: impl Write) -> Result<(), Error> {
        self.save(Blob::Controller, &mut out)
    }

    /// Returns the plugin's state as a preset of its class.
    ///
    /// The preset has the component's state and, when the plugin has an edit controller, the
    /// controller's. It has no program data and no meta info: the app fills those.
    ///
    /// # Errors
    ///
    /// Those of [`save_component`](Self::save_component) and
    /// [`save_controller`](Self::save_controller).
    ///
    /// See [`PluginState`] for an example.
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

    /// Gives a preset's state to the plugin.
    ///
    /// It loads the component's state, then the controller's when the preset has one and the plugin
    /// has an edit controller, as the SDK's `PresetFile::loadPreset` does. The preset's program
    /// data and meta info are left to the app.
    ///
    /// # Errors
    ///
    /// With "load the state": [`ErrorKind::InvalidInput`], with the plugin not called, for a preset
    /// of another class or one with no component state. Otherwise those of
    /// [`load_component`](Self::load_component) and [`load_controller`](Self::load_controller).
    ///
    /// # Examples
    ///
    /// A preset of another plugin is refused:
    ///
    /// ```
    /// use tutti_vst3::{ClassId, ErrorKind, PresetFile};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let other: ClassId = "000102030405060708090A0B0C0D0E0F".parse()?;
    /// let mut preset = PresetFile::new(other);
    /// preset.component = Some(vec![0; 4]);
    ///
    /// let answer = plugin.state().load_preset(&preset);
    /// assert_eq!(answer.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok(())
    /// # }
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

    /// Gives the plugin the state of its audio half, read from `reader` to its end.
    ///
    /// It calls `IComponent::setState`, then `IEditController::setComponentState` with the same
    /// bytes, so that the parameters follow (on a single-component plugin's one object too). There
    /// is no way to call `setComponentState` alone, so a host cannot forget it.
    ///
    /// Load this before [`load_controller`](Self::load_controller), as the SDK's
    /// `PresetFile::loadPreset` does.
    ///
    /// The reader is read before the plugin is called, so a failing reader leaves the plugin as it
    /// was. An empty blob does not call the plugin.
    ///
    /// # Errors
    ///
    /// With "load the state":
    ///
    /// - [`ErrorKind::InvalidInput`] for more than [`MAX_BLOB_LEN`] bytes;
    /// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `reader`;
    /// - [`ErrorKind::Malformed`] when the plugin misuses the stream;
    /// - [`ErrorKind::Refused`], or the kind the answer names, for any answer but `kResultOk` and
    ///   `kNotImplemented`. The reason names the call. A component that refuses its state is not
    ///   followed by `setComponentState`.
    ///
    /// # Examples
    ///
    /// The knobs follow the state that is loaded:
    ///
    /// ```
    /// use tutti_vst3::tutti_param::ParamId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// // The test plugin's state is its gain: here 0.5x.
    /// plugin.state().load_component(&0.5_f32.to_le_bytes()[..])?;
    ///
    /// let params = plugin.params().ok_or("no controller")?;
    /// assert_eq!(params.value(ParamId::new(7))?.get(), 0.25);
    /// # Ok(())
    /// # }
    /// ```
    pub fn load_component(&self, mut reader: impl Read) -> Result<(), Error> {
        self.load(Blob::Component, &mut reader)
    }

    /// Gives the edit controller its own state, read from `reader` to its end
    /// (`IEditController::setState`).
    ///
    /// Load the component's state first ([`load_component`](Self::load_component)).
    ///
    /// # Errors
    ///
    /// As [`load_component`](Self::load_component), and [`ErrorKind::InvalidInput`], with `reader`
    /// not read, when the plugin has no edit controller
    /// ([`Plugin::has_controller`](crate::Plugin::has_controller)).
    ///
    /// See [`save_controller`](Self::save_controller) for an example.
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

    /// Gives `bytes` to one call of the plugin as a stream it reads, and returns them; `refused` is
    /// the reason when it refuses them.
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

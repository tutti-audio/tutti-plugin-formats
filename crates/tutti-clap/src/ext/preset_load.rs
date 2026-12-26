use std::ffi::{CStr, CString, c_char};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::ptr;

use clap_sys::ext::preset_load::{
    CLAP_EXT_PRESET_LOAD, CLAP_EXT_PRESET_LOAD_COMPAT, clap_plugin_preset_load,
};
use clap_sys::factory::preset_discovery::{
    CLAP_PRESET_DISCOVERY_LOCATION_FILE, CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Main, PluginPtr};

/// Where a preset is (`clap_preset_discovery_location_kind` and its location string), borrowed.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use tutti_clap::PresetLocation;
///
/// let file = PresetLocation::File(Path::new("/presets/pad.fxp"));
/// assert_ne!(file, PresetLocation::Plugin);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PresetLocation<'a> {
    /// A file or directory path, which works with the OS's file functions.
    File(&'a Path),
    /// A preset inside the plugin itself: the plugin knows where, and the location is null.
    Plugin,
}

/// A [`PresetLocation`] a plugin told the host, owned.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PresetLocationOwned {
    /// A file or directory path.
    File(PathBuf),
    /// A preset inside the plugin.
    Plugin,
}

/// The borrowed form, as [`PluginPresetLoad::from_location`] and
/// [`Provider::metadata`](crate::Provider::metadata) take it.
///
/// ```
/// use std::path::Path;
/// use tutti_clap::{PresetLocation, PresetLocationOwned};
///
/// let owned = PresetLocationOwned::File("/presets/pad.fxp".into());
/// assert_eq!(PresetLocation::from(&owned), PresetLocation::File(Path::new("/presets/pad.fxp")));
/// ```
impl<'a> From<&'a PresetLocationOwned> for PresetLocation<'a> {
    fn from(location: &'a PresetLocationOwned) -> Self {
        match location {
            PresetLocationOwned::File(path) => Self::File(path),
            PresetLocationOwned::Plugin => Self::Plugin,
        }
    }
}

impl PresetLocationOwned {
    /// The location a plugin passed to the host: `None` for a kind CLAP does not define, a file
    /// location that is null (or, off unix, not UTF-8), or a plugin location that is not null
    /// (preset-discovery.h: "the location must then be null").
    ///
    /// # Safety
    ///
    /// `location` is null or a NUL-terminated string.
    pub(crate) unsafe fn from_c(kind: u32, location: *const c_char) -> Option<Self> {
        match kind {
            CLAP_PRESET_DISCOVERY_LOCATION_FILE => {
                if location.is_null() {
                    return None;
                }
                // SAFETY: by the caller's contract, a non-null `location` is NUL-terminated.
                let bytes = unsafe { CStr::from_ptr(location) }.to_bytes();
                path_from_bytes(bytes).map(Self::File)
            }
            CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN => location.is_null().then_some(Self::Plugin),
            _ => None,
        }
    }
}

/// The path a C string holds: any bytes on unix, UTF-8 elsewhere (`None` when it is not).
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes).ok().map(PathBuf::from)
    }
}

/// A host callback's optional string: `None` for null or text that is not UTF-8, never repaired.
///
/// # Safety
///
/// `text` is null or a NUL-terminated string.
pub(crate) unsafe fn optional_c_text(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: by the caller's contract, `text` is NUL-terminated.
    unsafe { CStr::from_ptr(text) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

/// A path as a C string; `InvalidInput` of `call` when it holds a NUL (or, off unix, is not UTF-8).
pub(crate) fn path_to_c(call: &'static str, path: &Path) -> Result<CString, Error> {
    let invalid = |what| Error::new(ErrorKind::InvalidInput, call, what);
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = path
        .to_str()
        .ok_or_else(|| invalid("the path is not UTF-8"))?
        .as_bytes()
        .to_vec();
    CString::new(bytes).map_err(|_| invalid("the path holds a NUL"))
}

/// Switches a plugin to one of its presets, so that its sound and knobs change.
///
/// A *preset* is a saved sound the user picks by name, from a file or from inside the plugin. Ask
/// for this with [`Plugin::preset_load`](crate::Plugin::preset_load), which answers `None` when the
/// host cannot load this plugin's presets. To find what presets there are, see
/// [`PresetDiscoveryFactory`](crate::PresetDiscoveryFactory).
///
/// # Examples
///
/// Loading a preset the plugin keeps inside itself, by its load key:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::PresetLocation;
///
/// let presets = plugin.preset_load().ok_or("no preset loading")?;
/// presets.from_location(PresetLocation::Plugin, Some("pad/bright"))?;
/// # Ok(())
/// # }
/// ```
///
/// This is `clap_plugin_preset_load`. The same ABI answers to the stable id and to its `_COMPAT`
/// id.
///
/// Loading a preset file:
///
/// ```no_run
/// use std::path::Path;
/// use tutti_clap::PresetLocation;
/// use tutti_clap::{Inactive, Plugin};
///
/// fn load(plugin: &mut Plugin<Inactive>, path: &Path) -> Result<bool, tutti_clap::Error> {
///     let Some(presets) = plugin.preset_load() else { return Ok(false) };
///     presets.from_location(PresetLocation::File(path), None)?;
///     Ok(true)
/// }
/// ```
///
/// # Using it
///
/// Preset discovery lists presets with a location and, for a container file, a load key. The plugin
/// reads the preset in its own format, so the host needs no parser. The view exists on an
/// [`Inactive`](crate::Inactive) or an [`Active`](crate::Active) plugin and is `[main-thread]`.
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::PRESET_LOAD`](crate::HostExtensions::PRESET_LOAD) with
/// [`Host::with_extensions`](crate::Host::with_extensions) promises to read these from
/// [`Plugin::host_events`](crate::Plugin::host_events):
///
/// - [`HostEvent::PresetError`](crate::HostEvent::PresetError): the plugin could not load a preset,
///   with the OS error and a message when it gave them. The app reports it to the user;
///   `from_location` also returns [`ErrorKind::Refused`] for the same
///   failure.
/// - [`HostEvent::PresetLoaded`](crate::HostEvent::PresetLoaded): the plugin loaded a preset by
///   itself (the user picked one in its gui), so the app updates its own preset browser. Both
///   events carry a [`PresetLocationOwned`].
///
/// # Specification
///
/// `preset-load.h`.
#[derive(Debug)]
pub struct PluginPresetLoad<'a, C> {
    view: View<'a, clap_plugin_preset_load>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<'a, C: Main> PluginPresetLoad<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_PRESET_LOAD, CLAP_EXT_PRESET_LOAD_COMPAT])?,
            host_state,
            _context: PhantomData,
        })
    }

    /// Loads the preset at `location`, in the plugin's native format (`[main-thread]`).
    ///
    /// Preset discovery gives the location and the `load_key`. The key picks one preset out of a
    /// location that holds several (a container file), and is `None` otherwise.
    ///
    /// A plugin that fails calls the host's `on_error`. It arrives as
    /// [`HostEvent::PresetError`](crate::HostEvent::PresetError) when the host offered
    /// [`PRESET_LOAD`](crate::HostExtensions::PRESET_LOAD).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`], without calling the plugin, when the path or the key holds a
    ///   NUL (or the path is not UTF-8 off unix).
    /// - [`ErrorKind::Refused`] when the plugin returns false.
    /// - [`ErrorKind::Malformed`] when it has no `from_location`.
    ///
    /// # Examples
    ///
    /// See [`PluginPresetLoad`] for an example, and this one for a key that cannot be passed:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::{ErrorKind, PresetLocation};
    ///
    /// let presets = plugin.preset_load().ok_or("no preset loading")?;
    /// let refused = presets.from_location(PresetLocation::Plugin, Some("pad\0bright"));
    /// assert_eq!(refused.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_location(
        &self,
        location: PresetLocation<'_>,
        load_key: Option<&str>,
    ) -> Result<(), Error> {
        let (kind, path) = match location {
            PresetLocation::File(path) => (
                CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                Some(path_to_c("load a preset", path)?),
            ),
            PresetLocation::Plugin => (CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN, None),
        };
        let key = load_key
            .map(|k| {
                CString::new(k).map_err(|_| {
                    Error::new(
                        ErrorKind::InvalidInput,
                        "load a preset",
                        "the load key holds a NUL",
                    )
                })
            })
            .transpose()?;
        let Some(from_location) = self.view.ext().from_location else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "load a preset",
                "the plugin has no from_location",
            ));
        };
        self.host_state.mark_used();
        // SAFETY: the plugin's own function, on the main thread; the strings, when given, outlive the call.
        let loaded = unsafe {
            from_location(
                self.view.plugin(),
                kind,
                path.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
                key.as_ref().map_or(ptr::null(), |k| k.as_ptr()),
            )
        };
        if loaded {
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::Refused,
                "load a preset",
                "the plugin could not load the preset",
            ))
        }
    }
}

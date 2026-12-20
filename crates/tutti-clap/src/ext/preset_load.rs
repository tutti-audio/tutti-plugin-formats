//! `preset-load.h`: loading a preset the preset discovery found.
//!
//! The preset discovery factory ([`factory::preset_discovery`](crate::factory::preset_discovery)) lists
//! presets with a location and, for a container file, a load key. This extension is how the host tells a
//! plugin to load one of them: the plugin reads the preset in its own format, so the host needs no parser.
//!
//! # Using it
//!
//! 1. [`Plugin::preset_load`](crate::plugin::Plugin::preset_load) gives the view on an
//!    [`Inactive`](crate::plugin::Inactive) or an [`Active`](crate::plugin::Active) plugin
//!    (`[main-thread]`), `None` when the plugin cannot load presets. The stable id and its `_COMPAT` id answer
//!    to the same view.
//! 2. [`from_location`](PluginPresetLoad::from_location) with a [`PresetLocation`] (a file path, or
//!    [`Plugin`](PresetLocation::Plugin) for a preset the plugin holds itself) and the `load_key` that
//!    discovery gave for a container file.
//!
//! # What the host must do
//!
//! A host that offers [`HostExtensions::PRESET_LOAD`](crate::host::HostExtensions::PRESET_LOAD) with
//! [`Host::offer`](crate::host::Host::offer) promises to read these from
//! [`Plugin::next_host_event`](crate::plugin::Plugin::next_host_event):
//!
//! - [`HostEvent::PresetError`](crate::host::HostEvent::PresetError): the plugin could not load a preset,
//!   with the OS error and a message when it gave them. The app reports it to the user; `from_location`
//!   also returns [`ErrorKind::Refused`] for the same failure.
//! - [`HostEvent::PresetLoaded`](crate::host::HostEvent::PresetLoaded): the plugin loaded a preset by itself
//!   (the user picked one in its gui), so the app updates its own preset browser. Both events carry a
//!   [`PresetLocationOwned`].
//!
//! # Errors
//!
//! [`ErrorKind::InvalidInput`] is a NUL in the path or the key (or a path that is not UTF-8, off unix);
//! [`ErrorKind::Refused`] is the plugin returning false; [`ErrorKind::Malformed`] is a plugin with the
//! extension and no `from_location`.
//!
//! # Examples
//!
//! Load a preset file:
//!
//! ```no_run
//! use std::path::Path;
//! use tutti_clap::ext::preset_load::PresetLocation;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! fn load(plugin: &mut Plugin<Inactive>, path: &Path) -> Result<bool, tutti_clap::Error> {
//!     let Some(presets) = plugin.preset_load() else { return Ok(false) };
//!     presets.from_location(PresetLocation::File(path), None)?;
//!     Ok(true)
//! }
//! ```
//!
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed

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

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// Where a preset is (`clap_preset_discovery_location_kind` and its location string), borrowed.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use tutti_clap::ext::preset_load::PresetLocation;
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

impl PresetLocationOwned {
    /// The location a plugin passed to the host: `None` for a kind CLAP does not define, a file location
    /// that is null (or, off unix, not UTF-8), or a plugin location that is not null (preset-discovery.h: "the location
    /// must then be null").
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

fn invalid(reason: &'static str) -> Error {
    Error::new(
        Operation::PresetLoadFromLocation,
        ErrorKind::InvalidInput,
        reason,
    )
}

/// A path as a C string; `InvalidInput` of `operation` when it holds a NUL (or, off unix, is not UTF-8).
pub(crate) fn path_to_c(path: &Path, operation: Operation) -> Result<CString, Error> {
    let invalid = |reason| Error::new(operation, ErrorKind::InvalidInput, reason);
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

/// The plugin's preset-load hook (`clap_plugin_preset_load`): [`from_location`](Self::from_location),
/// `[main-thread]`.
///
/// The same ABI answers to the stable id and to its `_COMPAT` id.
#[derive(Debug)]
pub struct PluginPresetLoad<'a, C> {
    view: View<'a, clap_plugin_preset_load>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginPresetLoad<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_PRESET_LOAD, CLAP_EXT_PRESET_LOAD_COMPAT])?,
            _context: PhantomData,
        })
    }

    /// Loads a preset in the plugin's native format from `location` (`[main-thread]`): the preset discovery
    /// gives the location and the `load_key` (set when the location is a container file, else `None`).
    ///
    /// A plugin that fails calls the host's `on_error`, which arrives as
    /// [`HostEvent::PresetError`](crate::host::HostEvent::PresetError) when the host offered
    /// [`PRESET_LOAD`](crate::host::HostExtensions::PRESET_LOAD).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when the path or the key holds a NUL (or the
    /// path is not UTF-8 off unix); [`ErrorKind::Refused`] when the plugin returns false;
    /// [`ErrorKind::Malformed`] when it has no `from_location`.
    pub fn from_location(
        &self,
        location: PresetLocation<'_>,
        load_key: Option<&str>,
    ) -> Result<(), Error> {
        let (kind, path) = match location {
            PresetLocation::File(path) => (
                CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                Some(path_to_c(path, Operation::PresetLoadFromLocation)?),
            ),
            PresetLocation::Plugin => (CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN, None),
        };
        let key = load_key
            .map(|k| CString::new(k).map_err(|_| invalid("the load key holds a NUL")))
            .transpose()?;
        let Some(from_location) = self.view.ext().from_location else {
            return Err(Error::new(
                Operation::PresetLoadFromLocation,
                ErrorKind::Malformed,
                "the plugin has no from_location",
            ));
        };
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
                Operation::PresetLoadFromLocation,
                ErrorKind::Refused,
                "the plugin could not load the preset",
            ))
        }
    }
}

//! `clap_universal_plugin_id` (universal-plugin-id.h): a plugin's ABI and identifier.
//!
//! A [`UniversalPluginId`] names a plugin in any format: the ABI says which (`clap`, `vst3`, `vst2`, `au`) and
//! the id is that format's own. Preset discovery uses it for the plugins a preset works with
//! ([`add_plugin_id`](crate::factory::preset_discovery::MetadataReceiver::add_plugin_id)): a library may
//! describe a preset that loads in its VST3 build as well as in its CLAP build. The binding passes both
//! strings as the plugin wrote them and does not check the id against its ABI's format.
//!
//! # Examples
//!
//! ```
//! use tutti_clap::universal_plugin_id::UniversalPluginId;
//!
//! let id = UniversalPluginId { abi: "au".into(), id: "aumu:Demo:Acme".into() };
//! assert_eq!(id.abi, "au");
//! ```

#[cfg(feature = "unstable-drafts")]
use std::ffi::c_char;

#[cfg(feature = "unstable-drafts")]
use clap_sys::universal_plugin_id::clap_universal_plugin_id;

#[cfg(feature = "unstable-drafts")]
use crate::error::{Error, ErrorKind, Operation};

/// A plugin ABI and identifier pair, owned: a closed record, a pair is all the id is.
///
/// `abi` is lowercase (`"clap"`, `"vst3"`, `"vst2"`, `"au"`). `id` follows the ABI: a CLAP plugin id, an AU
/// `"type:subt:manu"`, a VST2 id as a signed 32-bit integer, a VST3 UID as a standard UUID. The binding
/// carries both as the plugin wrote them.
///
/// # Examples
///
/// ```
/// use tutti_clap::universal_plugin_id::UniversalPluginId;
///
/// let id = UniversalPluginId { abi: "clap".into(), id: "com.u-he.diva".into() };
/// assert_eq!(id.abi, "clap");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UniversalPluginId {
    /// The plugin ABI name.
    pub abi: String,
    /// The plugin identifier, formatted as the ABI says.
    pub id: String,
}

#[cfg(feature = "unstable-drafts")]
impl UniversalPluginId {
    /// Reads the id a plugin gave.
    ///
    /// # Safety
    ///
    /// `raw`'s strings are null or NUL-terminated and live for the call.
    pub(crate) unsafe fn read(
        operation: Operation,
        raw: &clap_universal_plugin_id,
    ) -> Result<Self, Error> {
        let text = |s: *const c_char| -> Result<String, Error> {
            if s.is_null() {
                return Err(Error::new(
                    operation,
                    ErrorKind::Malformed,
                    "a universal plugin id has no abi or id",
                ));
            }
            // SAFETY: by the caller's contract.
            unsafe { std::ffi::CStr::from_ptr(s) }
                .to_str()
                .map(str::to_owned)
                .map_err(|e| {
                    Error::with_source(
                        operation,
                        ErrorKind::Malformed,
                        "a universal plugin id is not UTF-8",
                        e,
                    )
                })
        };
        Ok(Self {
            abi: text(raw.abi)?,
            id: text(raw.id)?,
        })
    }
}

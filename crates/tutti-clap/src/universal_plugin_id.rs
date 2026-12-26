#[cfg(feature = "unstable-drafts")]
use std::ffi::c_char;

#[cfg(feature = "unstable-drafts")]
use clap_sys::universal_plugin_id::clap_universal_plugin_id;

#[cfg(feature = "unstable-drafts")]
use crate::error::{Error, ErrorKind};

/// A plugin's format and its id in that format, such as a CLAP plugin id.
///
/// The format is the *ABI* (the binary interface a plugin is built against). The pair is all the id
/// is, so the record is not `#[non_exhaustive]`.
///
/// `abi` is lowercase (`"clap"`, `"vst3"`, `"vst2"`, `"au"`). `id` follows the ABI: a CLAP plugin
/// id, an AU `"type:subt:manu"`, a VST2 id as a signed 32-bit integer, a VST3 UID as a standard
/// UUID. The binding carries both as the plugin wrote them.
///
/// # Examples
///
/// ```
/// use tutti_clap::UniversalPluginId;
///
/// let id = UniversalPluginId::new("clap", "com.u-he.diva");
/// assert_eq!(id.abi, "clap");
/// ```
///
/// Preset discovery uses it for the plugins a preset works with
/// ([`add_plugin_id`](crate::MetadataReceiver::add_plugin_id)): a library may describe a preset
/// that loads in its VST3 build as well as in its CLAP build. Both strings are passed on as the
/// plugin wrote them, and the id is not checked against its ABI's format.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UniversalPluginId {
    /// The plugin ABI name.
    pub abi: String,
    /// The plugin identifier, formatted as the ABI says.
    pub id: String,
}

impl UniversalPluginId {
    /// The id `id` of the ABI `abi`, both kept as given.
    ///
    /// ```
    /// use tutti_clap::UniversalPluginId;
    ///
    /// let id = UniversalPluginId::new("au", "aumu:Demo:Acme");
    /// assert_eq!((id.abi.as_str(), id.id.as_str()), ("au", "aumu:Demo:Acme"));
    /// ```
    #[must_use]
    pub fn new(abi: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            abi: abi.into(),
            id: id.into(),
        }
    }
}

#[cfg(feature = "unstable-drafts")]
impl UniversalPluginId {
    /// Reads the id a plugin gave.
    ///
    /// # Safety
    ///
    /// `raw`'s strings are null or NUL-terminated and live for the call.
    pub(crate) unsafe fn read(
        call: &'static str,
        raw: &clap_universal_plugin_id,
    ) -> Result<Self, Error> {
        let text = |s: *const c_char| -> Result<String, Error> {
            if s.is_null() {
                return Err(Error::new(
                    ErrorKind::Malformed,
                    call,
                    "a universal plugin id has no abi or id",
                ));
            }
            // SAFETY: by the caller's contract.
            unsafe { std::ffi::CStr::from_ptr(s) }
                .to_str()
                .map(str::to_owned)
                .map_err(|e| {
                    Error::with_source(
                        ErrorKind::Malformed,
                        call,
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

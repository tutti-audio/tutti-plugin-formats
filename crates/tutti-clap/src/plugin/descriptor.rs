//! A plugin's description, read out of its `clap_plugin_descriptor`.

use crate::error::{Error, ErrorKind};
use crate::version::Version;
use clap_sys::plugin::clap_plugin_descriptor;
use std::ffi::{CStr, c_char};
use std::fmt;

/// What a plugin says about itself: its id, name, maker and features.
///
/// This is CLAP's `clap_plugin_descriptor`, as an owned copy.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Descriptor {
    /// The CLAP version the plugin was built against.
    pub clap_version: Version,
    /// The plugin's unique id, a reverse domain name.
    pub id: String,
    /// The plugin's name.
    pub name: String,
    /// The vendor, if the plugin gives one.
    pub vendor: Option<String>,
    /// The plugin's web page.
    pub url: Option<String>,
    /// The manual's URL.
    pub manual_url: Option<String>,
    /// The support page's URL.
    pub support_url: Option<String>,
    /// The plugin's version text.
    pub version: Option<String>,
    /// A short description.
    pub description: Option<String>,
    /// The feature strings; the [`plugin_feature`](crate::plugin_feature) consts compare against
    /// them.
    pub features: Vec<String>,
}

impl Descriptor {
    /// Returns `true` if the plugin lists the feature `name`, compared exactly.
    ///
    /// A *feature* is a tag such as `instrument` or `reverb`;
    /// [`plugin_feature`](crate::plugin_feature) names CLAP's.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_clap::{Entry, plugin_feature};
    ///
    /// # fn demo() -> Result<(), Box<dyn std::error::Error>> {
    /// let entry = Entry::open("/usr/lib/clap/example.clap")?;
    /// let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// let effects = factory
    ///     .descriptors()
    ///     .filter_map(Result::ok)
    ///     .filter(|d| d.has_feature(plugin_feature::AUDIO_EFFECT));
    ///
    /// # let _ = effects;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }
}

impl fmt::Display for Descriptor {
    /// `name (id) version`, or `name (id)` when the plugin gave no version: what a host prints
    /// first.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.id)?;
        match &self.version {
            Some(version) => write!(f, " {version}"),
            None => Ok(()),
        }
    }
}

fn utf8_error(source: std::str::Utf8Error) -> Error {
    Error::with_source(
        ErrorKind::Malformed,
        "read a descriptor",
        "a descriptor string is not UTF-8",
        source,
    )
}

/// # Safety
///
/// `s` is null or a NUL-terminated string valid for the call.
unsafe fn optional(s: *const c_char) -> Result<Option<String>, Error> {
    if s.is_null() {
        return Ok(None);
    }
    // SAFETY: the caller's contract.
    let text = unsafe { CStr::from_ptr(s) };
    text.to_str()
        .map(|t| Some(t.to_owned()))
        .map_err(utf8_error)
}

/// # Safety
///
/// `d` is null or a descriptor whose strings are valid for the call.
pub(crate) unsafe fn read_descriptor(
    d: *const clap_plugin_descriptor,
) -> Result<Option<Descriptor>, Error> {
    // SAFETY: the caller's contract.
    let Some(d) = (unsafe { d.as_ref() }) else {
        return Ok(None);
    };
    let missing = || {
        Error::new(
            ErrorKind::Malformed,
            "read a descriptor",
            "a descriptor has no id or name",
        )
    };
    let version = Version::from_raw(d.clap_version);
    if !version.is_compatible() {
        return Err(Error::incompatible(
            "read a descriptor",
            "a descriptor's clap_version is not compatible",
            version,
        ));
    }
    // SAFETY: the caller's contract covers every string of the descriptor.
    unsafe {
        let mut features = Vec::new();
        if !d.features.is_null() {
            let mut at = d.features;
            while !(*at).is_null() {
                features.push(optional(*at)?.unwrap_or_default());
                at = at.add(1);
            }
        }
        // plugin.h calls `id` and `name` mandatory: a blank one is as good as none.
        let mandatory = |s| {
            optional(s)?
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(missing)
        };
        Ok(Some(Descriptor {
            clap_version: version,
            id: mandatory(d.id)?,
            name: mandatory(d.name)?,
            vendor: optional(d.vendor)?,
            url: optional(d.url)?,
            manual_url: optional(d.manual_url)?,
            support_url: optional(d.support_url)?,
            version: optional(d.version)?,
            description: optional(d.description)?,
            features,
        }))
    }
}

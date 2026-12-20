//! `IXmlRepresentationController` (`ivstrepresentation.h`): the plugin's description of how a remote (a hardware
//! controller, a rack's quick controls) should lay out its parameters.
//!
//! The description is XML of the "VST Remote" DTD: pages of cells, each cell of layers (a knob, a switch, a
//! display), each layer bound to a parameter id. The binding does not read it: [`PluginXmlRepresentation::write`]
//! gives the app the plugin's bytes, through a writer, for the remote to read.
//!
//! # Errors
//!
//! Calls fail with [`Operation::XmlRepresentation`]. See [`PluginXmlRepresentation::write`].
//!
//! # Examples
//!
//! The representation for a remote, in memory:
//!
//! ```no_run
//! use std::io::Cursor;
//! use tutti_vst3::ext::representation::RepresentationInfo;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn xml_for(plugin: &mut Plugin<Inactive>) -> Result<Option<Vec<u8>>, tutti_vst3::Error> {
//!     let Some(xml) = plugin.xml_representation() else { return Ok(None) };
//!     let mut out = Cursor::new(Vec::new());
//!     let info = RepresentationInfo::new("HardwareCompany").with_name("ProductRemote");
//!     Ok(xml.write(&info, &mut out)?.then(|| out.into_inner()))
//! }
//! # let _ = xml_for;
//! ```
//!
//! [`Operation::XmlRepresentation`]: crate::Operation::XmlRepresentation

use std::fmt;
use std::io::{Seek, Write};
use std::marker::PhantomData;

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IXmlRepresentationController, IXmlRepresentationControllerTrait, RepresentationInfo as Raw,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::io::{self, Reasons};
use crate::plugin::{Main, Parts};
use crate::tresult::{Reading, read, refusal};

/// The longest text of a [`RepresentationInfo`] field: `kNameSize` is 64, and the C string ends with a NUL.
pub const MAX_FIELD_LEN: usize = 63;

/// Which remote the app asks for a representation for (`RepresentationInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RepresentationInfo {
    /// The remote's vendor ("Yamaha").
    pub vendor: String,
    /// The remote's name ("O2").
    pub name: String,
    /// The remote's version ("1.0").
    pub version: String,
    /// The host the representation is for, if for one only ("Nuendo").
    pub host: String,
}

impl RepresentationInfo {
    /// A remote of `vendor`, with no name, version or host.
    #[must_use]
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            name: String::new(),
            version: String::new(),
            host: String::new(),
        }
    }

    /// The remote called `name`.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// The remote of the version `version`.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// The representation for the host `host`.
    #[must_use]
    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host = host.into();
        self
    }

    fn raw(&self) -> Result<Raw, Error> {
        let mut raw = Raw {
            vendor: [0; 64],
            name: [0; 64],
            version: [0; 64],
            host: [0; 64],
        };
        for (field, text) in [
            (&mut raw.vendor, &self.vendor),
            (&mut raw.name, &self.name),
            (&mut raw.version, &self.version),
            (&mut raw.host, &self.host),
        ] {
            if text.len() > MAX_FIELD_LEN || text.contains('\0') {
                return Err(Error::new(
                    Operation::XmlRepresentation,
                    ErrorKind::InvalidInput,
                    "a representation field holds a NUL or is longer than 63 bytes",
                ));
            }
            for (slot, byte) in field.iter_mut().zip(text.bytes()) {
                *slot = byte as _;
            }
        }
        Ok(raw)
    }
}

const REASONS: Reasons = (
    "the writer failed while the plugin wrote the representation",
    "the writer panicked while the plugin wrote the representation",
    "the plugin refused to write the representation",
);

/// The plugin's XML representation (`IXmlRepresentationController`): the view
/// [`Plugin::xml_representation`](crate::plugin::Plugin::xml_representation) gives.
///
/// The call is `[UI-thread & Initialized]`, and the view is `!Send`.
pub struct PluginXmlRepresentation<'a, C> {
    parts: Parts<'a>,
    controller: ComPtr<IXmlRepresentationController>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginXmlRepresentation<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginXmlRepresentation")
            .field("plugin", &self.parts.shared.id)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginXmlRepresentation<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?.cast::<IXmlRepresentationController>()?,
            parts,
            _context: PhantomData,
        })
    }

    /// Writes the plugin's representation for the remote `info` into `out` (`getXmlRepresentationStream`).
    /// `Ok(false)` when the plugin answers `kResultFalse`: it has none for this remote, and `out` is as the
    /// plugin left it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, for a field of `info` that has
    /// a NUL or is longer than [`MAX_FIELD_LEN`] bytes; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `out`;
    /// [`ErrorKind::Malformed`] when the plugin misuses the stream (or answers a `tresult` outside the set); for
    /// any other answer but `kResultOk` and `kResultFalse` the kind the plugin's `tresult` names
    /// ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`). Every error is
    /// [`Operation::XmlRepresentation`].
    pub fn write(
        &self,
        info: &RepresentationInfo,
        out: &mut (impl Write + Seek),
    ) -> Result<bool, Error> {
        let mut raw = info.raw()?;
        let controller = &self.controller;
        let answer = io::save_answer(
            &self.parts,
            Operation::XmlRepresentation,
            REASONS,
            out,
            |stream| {
                // SAFETY: `[UI-thread & Initialized]`, on the main thread; `raw` is the plugin's in-parameter
                // and `stream` is live for the length of the call.
                unsafe { controller.getXmlRepresentationStream(&mut raw, stream) }
            },
        )?;
        match read(answer) {
            Reading::Ok => Ok(true),
            Reading::False => Ok(false),
            _ => Err(refusal(Operation::XmlRepresentation, answer, REASONS.2)),
        }
    }
}

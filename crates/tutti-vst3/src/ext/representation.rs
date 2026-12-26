#[cfg(feature = "representation")]
mod pages;

use std::fmt;
use std::io::Write;
use std::marker::PhantomData;

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IXmlRepresentationController, IXmlRepresentationControllerTrait, RepresentationInfo as Raw,
};

use crate::error::{Call, Error, ErrorKind};
use crate::ext::io::{self, Reasons};
use crate::plugin::{Main, Parts};

#[cfg(feature = "representation")]
pub use pages::{
    LayerKind, Representation, RepresentationCell, RepresentationLayer, RepresentationPage,
};

/// The longest text of a [`RepresentationInfo`] field: 63 bytes.
///
/// `kNameSize` is 64, and the C string ends with a NUL.
pub const MAX_FIELD_LEN: usize = 63;

/// Which remote control the app wants a plugin's knob layout for (`RepresentationInfo`).
///
/// A remote here is a hardware surface or a row of on-screen knobs.
/// [`PluginXmlRepresentation::write`] takes one.
///
/// # Examples
///
/// ```
/// use tutti_vst3::RepresentationInfo;
///
/// let remote = RepresentationInfo::new("Acme")
///     .with_name("Desk 8")
///     .with_version("1.0")
///     .with_host("my host");
/// assert_eq!(remote.vendor, "Acme");
/// ```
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
    /// Creates a remote of `vendor`, with no name, version or host.
    ///
    /// See [`RepresentationInfo`] for an example.
    #[must_use]
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            name: String::new(),
            version: String::new(),
            host: String::new(),
        }
    }

    /// Creates a remote of any vendor with `cells` places a page, "Generic 8 Cells" for 8
    /// (`GENERIC_N_CELLS`).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::RepresentationInfo;
    ///
    /// assert_eq!(RepresentationInfo::generic(8).name, "Generic 8 Cells");
    /// ```
    #[must_use]
    pub fn generic(cells: usize) -> Self {
        Self::new("").with_name(format!("Generic {cells} Cells"))
    }

    /// Creates the description of a host's eight quick controls, "Quick Controls 8 Cells"
    /// (`QUICK_CONTROL_8_CELLS`).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::RepresentationInfo;
    ///
    /// assert_eq!(RepresentationInfo::quick_controls().name, "Quick Controls 8 Cells");
    /// ```
    #[must_use]
    pub fn quick_controls() -> Self {
        Self::new("").with_name("Quick Controls 8 Cells")
    }

    /// Sets the remote's name.
    ///
    /// See [`RepresentationInfo`] for an example.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Sets the remote's version.
    ///
    /// See [`RepresentationInfo`] for an example.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// Asks for the layout for the host `host` only.
    ///
    /// See [`RepresentationInfo`] for an example.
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
                    Call::XmlRepresentation,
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

/// A plugin's own idea of which knobs go where on a hardware remote control.
///
/// The plugin lists its most important settings, page by page, so that a user can reach them on a
/// surface with a few knobs. Ask with
/// [`Plugin::xml_representation`](crate::Plugin::xml_representation), which returns `None` for a
/// plugin with no such layout.
///
/// # Examples
///
/// ```
/// use tutti_vst3::RepresentationInfo;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::XML);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let layouts = plugin.xml_representation().ok_or("no layouts")?;
/// let mut xml = Vec::new(); // or a file
/// layouts.write(&RepresentationInfo::generic(8), &mut xml)?;
/// assert!(String::from_utf8(xml)?.contains("Main Page"));
/// # Ok(())
/// # }
/// ```
///
/// With the `representation` feature, the view also reads the XML into a `Representation`.
///
/// # The layout
///
/// It is XML of the "VST Remote" DTD: pages of cells, each cell of layers (a knob, a switch, a
/// display), each layer bound to a parameter id. [`write`](Self::write) gives you the plugin's
/// bytes, for the remote to read.
///
/// A plugin answers for the remotes it knows. For a remote of no vendor, ask with
/// [`RepresentationInfo::generic`] or [`RepresentationInfo::quick_controls`].
///
/// # Specification
///
/// `IXmlRepresentationController` (`ivstrepresentation.h`). The call is
/// `[UI-thread & Initialized]`, and the view is `!Send`. Every state of the plugin offers it.
pub struct PluginXmlRepresentation<'a, C> {
    parts: Parts<'a>,
    controller: ComPtr<IXmlRepresentationController>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginXmlRepresentation<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginXmlRepresentation")
            .field("plugin", &self.parts.host_state.id)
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

    /// Writes the layout for the remote `info` into `out` (`getXmlRepresentationStream`).
    ///
    /// `out` is written once, after the plugin has accepted: on any error from the plugin it is not
    /// touched.
    ///
    /// # Errors
    ///
    /// "get the XML representation":
    ///
    /// - [`ErrorKind::InvalidInput`], without calling the plugin: a field of `info` has a NUL or is
    ///   longer than [`MAX_FIELD_LEN`] bytes.
    /// - [`ErrorKind::Refused`]: the plugin has none for this remote (`kResultFalse`), or answered
    ///   `kInvalidArgument` or `kInternalError`. Another answer is the kind its `tresult` names.
    /// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`]: `out`.
    /// - [`ErrorKind::Malformed`]: the plugin misuses the stream, writes more than
    ///   [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN) bytes, or answers a `tresult` outside the set.
    ///
    /// See [`PluginXmlRepresentation`] for an example.
    pub fn write(&self, info: &RepresentationInfo, mut out: impl Write) -> Result<(), Error> {
        let mut raw = info.raw()?;
        let controller = &self.controller;
        io::save(
            &self.parts,
            Call::XmlRepresentation,
            REASONS,
            &mut out,
            |stream| {
                // SAFETY: `[UI-thread & Initialized]`, on the main thread; `raw` is the plugin's in-parameter
                // and `stream` is live for the length of the call.
                unsafe { controller.getXmlRepresentationStream(&mut raw, stream) }
            },
        )
    }
}

use std::marker::PhantomData;

use clap_sys::ext::ambisonic::{
    CLAP_AMBISONIC_NORMALIZATION_MAXN, CLAP_AMBISONIC_NORMALIZATION_N2D,
    CLAP_AMBISONIC_NORMALIZATION_N3D, CLAP_AMBISONIC_NORMALIZATION_SN2D,
    CLAP_AMBISONIC_NORMALIZATION_SN3D, CLAP_AMBISONIC_ORDERING_ACN, CLAP_AMBISONIC_ORDERING_FUMA,
    CLAP_EXT_AMBISONIC, CLAP_EXT_AMBISONIC_COMPAT, clap_ambisonic_config, clap_plugin_ambisonic,
};
use tutti_buffers::{AmbisonicFormat, AmbisonicOrder};

use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::View;
use crate::ext::audio_ports::Direction;
use crate::plugin::{Main, PluginPtr};

/// The order in which an ambisonic port's channels are stored (`clap_ambisonic_ordering`).
///
/// # Examples
///
/// ```
/// use tutti_clap::AmbisonicOrdering;
///
/// assert_eq!(u32::from(AmbisonicOrdering::Acn), 1);
/// assert_eq!(AmbisonicOrdering::try_from(0), Ok(AmbisonicOrdering::FuMa));
/// assert_eq!(AmbisonicOrdering::try_from(7).map_err(|e| e.value()), Err(7));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AmbisonicOrdering {
    /// Furse-Malham ordering.
    FuMa,
    /// Ambisonic Channel Number ordering.
    Acn,
}

/// How an ambisonic port's channels are scaled (`clap_ambisonic_normalization`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AmbisonicNormalization {
    /// Each channel's peak value is one.
    MaxN,
    /// Schmidt semi-normalised.
    Sn3d,
    /// Fully normalised.
    N3d,
    /// Schmidt semi-normalised over the horizontal plane.
    Sn2d,
    /// Fully normalised over the horizontal plane.
    N2d,
}

impl From<AmbisonicOrdering> for u32 {
    fn from(ordering: AmbisonicOrdering) -> u32 {
        match ordering {
            AmbisonicOrdering::FuMa => CLAP_AMBISONIC_ORDERING_FUMA,
            AmbisonicOrdering::Acn => CLAP_AMBISONIC_ORDERING_ACN,
        }
    }
}

impl TryFrom<u32> for AmbisonicOrdering {
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_AMBISONIC_ORDERING_FUMA => Ok(Self::FuMa),
            CLAP_AMBISONIC_ORDERING_ACN => Ok(Self::Acn),
            other => Err(UnknownValue::new("ambisonic ordering", other)),
        }
    }
}

impl From<AmbisonicNormalization> for u32 {
    fn from(normalization: AmbisonicNormalization) -> u32 {
        match normalization {
            AmbisonicNormalization::MaxN => CLAP_AMBISONIC_NORMALIZATION_MAXN,
            AmbisonicNormalization::Sn3d => CLAP_AMBISONIC_NORMALIZATION_SN3D,
            AmbisonicNormalization::N3d => CLAP_AMBISONIC_NORMALIZATION_N3D,
            AmbisonicNormalization::Sn2d => CLAP_AMBISONIC_NORMALIZATION_SN2D,
            AmbisonicNormalization::N2d => CLAP_AMBISONIC_NORMALIZATION_N2D,
        }
    }
}

impl TryFrom<u32> for AmbisonicNormalization {
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_AMBISONIC_NORMALIZATION_MAXN => Ok(Self::MaxN),
            CLAP_AMBISONIC_NORMALIZATION_SN3D => Ok(Self::Sn3d),
            CLAP_AMBISONIC_NORMALIZATION_N3D => Ok(Self::N3d),
            CLAP_AMBISONIC_NORMALIZATION_SN2D => Ok(Self::Sn2d),
            CLAP_AMBISONIC_NORMALIZATION_N2D => Ok(Self::N2d),
            other => Err(UnknownValue::new("ambisonic normalization", other)),
        }
    }
}

/// An ambisonic port's format (`clap_ambisonic_config`): its channel ordering and scaling. The
/// order is the port's channel count, `(order + 1)²`.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AmbisonicOrder;
/// use tutti_clap::{AmbisonicConfig, AmbisonicNormalization, AmbisonicOrdering};
///
/// let ambix = AmbisonicConfig::new(AmbisonicOrdering::Acn, AmbisonicNormalization::Sn3d);
/// assert!(ambix.format(AmbisonicOrder::new(5).unwrap()).is_some());
///
/// let fuma = AmbisonicConfig::new(AmbisonicOrdering::FuMa, AmbisonicNormalization::Sn3d);
/// assert!(fuma.format(AmbisonicOrder::new(5).unwrap()).is_none(), "FuMa stops at third order");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AmbisonicConfig {
    /// The channel ordering.
    pub ordering: AmbisonicOrdering,
    /// The scaling.
    pub normalization: AmbisonicNormalization,
}

impl AmbisonicConfig {
    /// The format with `ordering` and `normalization`.
    ///
    /// # Examples
    ///
    /// See [`AmbisonicConfig`] for an example.
    #[must_use]
    pub const fn new(ordering: AmbisonicOrdering, normalization: AmbisonicNormalization) -> Self {
        Self {
            ordering,
            normalization,
        }
    }
}

impl AmbisonicConfig {
    /// The [`AmbisonicFormat`] of this configuration at `order`; `None` for a FuMa ordering above
    /// third order, where Furse-Malham is not defined.
    ///
    /// # Examples
    ///
    /// See [`AmbisonicConfig`] for an example.
    #[must_use]
    pub fn format(self, order: AmbisonicOrder) -> Option<AmbisonicFormat> {
        use tutti_buffers::{AmbisonicNormalization as N, AmbisonicOrdering as O};
        let ordering = match self.ordering {
            AmbisonicOrdering::FuMa => O::FuMa,
            AmbisonicOrdering::Acn => O::Acn,
        };
        let normalization = match self.normalization {
            AmbisonicNormalization::MaxN => N::MaxN,
            AmbisonicNormalization::Sn3d => N::Sn3d,
            AmbisonicNormalization::N3d => N::N3d,
            AmbisonicNormalization::Sn2d => N::Sn2d,
            AmbisonicNormalization::N2d => N::N2d,
        };
        AmbisonicFormat::new(order, ordering, normalization)
    }

    pub(crate) fn to_c(self) -> clap_ambisonic_config {
        clap_ambisonic_config {
            ordering: self.ordering.into(),
            normalization: self.normalization.into(),
        }
    }

    pub(crate) fn from_c(raw: &clap_ambisonic_config) -> Option<Self> {
        Some(Self {
            ordering: AmbisonicOrdering::try_from(raw.ordering).ok()?,
            normalization: AmbisonicNormalization::try_from(raw.normalization).ok()?,
        })
    }
}

/// The configuration that says a format's ordering and scaling, or the format back when CLAP has
/// none for it (Furse-Malham scaling).
impl TryFrom<AmbisonicFormat> for AmbisonicConfig {
    type Error = AmbisonicFormat;

    fn try_from(format: AmbisonicFormat) -> Result<Self, AmbisonicFormat> {
        use tutti_buffers::{AmbisonicNormalization as N, AmbisonicOrdering as O};
        let ordering = match format.ordering() {
            O::FuMa => AmbisonicOrdering::FuMa,
            O::Acn => AmbisonicOrdering::Acn,
        };
        let normalization = match format.normalization() {
            N::MaxN => AmbisonicNormalization::MaxN,
            N::Sn3d => AmbisonicNormalization::Sn3d,
            N::N3d => AmbisonicNormalization::N3d,
            N::Sn2d => AmbisonicNormalization::Sn2d,
            N::N2d => AmbisonicNormalization::N2d,
            N::FuMa => return Err(format),
        };
        Ok(Self::new(ordering, normalization))
    }
}

/// How a plugin's ambisonic ports order and scale their channels, so that audio is decoded right.
///
/// *Ambisonics* stores a sound field rather than speaker feeds, and two conventions for the
/// channels do not mix. Ask for this with [`Plugin::ambisonic`](crate::Plugin::ambisonic), which
/// answers `None` when the plugin has no ambisonic ports. This is `clap_plugin_ambisonic`; the same
/// ABI answers to the stable id and to its `_COMPAT` id. Both methods are `[main-thread]` and exist
/// for an inactive and an active plugin.
///
/// # Examples
///
/// Checking for the common AmbiX convention and reading a port's format:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{AmbisonicConfig, AmbisonicNormalization, AmbisonicOrdering, Direction};
///
/// let ambisonic = plugin.ambisonic().ok_or("not ambisonic")?;
/// let ambix = AmbisonicConfig::new(AmbisonicOrdering::Acn, AmbisonicNormalization::Sn3d);
/// assert!(ambisonic.is_config_supported(&ambix)?);
/// assert_eq!(ambisonic.config(Direction::Output, 0), Some(ambix));
/// # Ok(())
/// # }
/// ```
///
/// A port of type [`PortType::Ambisonic`](crate::PortType::Ambisonic) has `(order + 1)²` channels,
/// and this says how they are arranged: an [`AmbisonicOrdering`] (FuMa or ACN) and an
/// [`AmbisonicNormalization`] (MaxN, SN3D, N3D, SN2D, N2D). The order is not in an
/// [`AmbisonicConfig`]. It follows from the port's channel count, and [`AmbisonicConfig::format`]
/// joins the two into a [`tutti_buffers::AmbisonicFormat`].
///
/// The format of one port, once the order is known:
///
/// ```no_run
/// use tutti_buffers::{AmbisonicFormat, AmbisonicOrder};
/// use tutti_clap::Direction;
/// use tutti_clap::{Inactive, Plugin};
///
/// /// The format of the first input port, whose order the caller worked out from its channel count.
/// fn input_format(plugin: &mut Plugin<Inactive>, order: AmbisonicOrder) -> Option<AmbisonicFormat> {
///     plugin.ambisonic()?.config(Direction::Input, 0)?.format(order)
/// }
/// # let _ = input_format;
/// ```
///
/// # Using it
///
/// 1. [`Plugin::audio_ports`](crate::Plugin::audio_ports) finds the ambisonic ports and their
///    channel counts.
/// 2. [`config`](Self::config) reads the format of one port, and
///    [`is_config_supported`](Self::is_config_supported) asks whether the plugin takes a format.
/// 3. To make a port take a format, send an [`AmbisonicConfig`] in a
///    [`PortDetails::Ambisonic`](crate::PortDetails::Ambisonic) through
///    [`Plugin::configurable_audio_ports`](crate::Plugin::configurable_audio_ports).
///
/// # What the host must do
///
/// A plugin tells the host its format changed with `clap_host_ambisonic::changed`, while it is
/// deactivated. The app offers it with [`Host::with_extensions`](crate::Host::with_extensions) and
/// [`HostExtensions::AMBISONIC`](crate::HostExtensions::AMBISONIC). The duty is to read the formats
/// again when [`Notices::changed`](crate::Notices::changed) holds
/// [`Changed::AMBISONIC`](crate::Changed::AMBISONIC).
///
/// # Specification
///
/// `ambisonic.h`.
#[derive(Debug)]
pub struct PluginAmbisonic<'a, C> {
    view: View<'a, clap_plugin_ambisonic>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginAmbisonic<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_AMBISONIC, CLAP_EXT_AMBISONIC_COMPAT])?,
            _context: PhantomData,
        })
    }

    /// Whether the plugin supports `config` (`[main-thread]`); it says nothing of the order, which
    /// is the port's channel count.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the plugin has no `is_config_supported`.
    ///
    /// # Examples
    ///
    /// See [`PluginAmbisonic`] for an example.
    pub fn is_config_supported(&self, config: &AmbisonicConfig) -> Result<bool, Error> {
        let supported = self.view.ext().is_config_supported.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "ask whether an ambisonic config is supported",
                "the plugin has no is_config_supported",
            )
        })?;
        let raw = config.to_c();
        // SAFETY: the plugin's own function; `raw` is a valid `clap_ambisonic_config` for the call.
        Ok(unsafe { supported(self.view.plugin(), &raw const raw) })
    }

    /// The format of a port (`[main-thread]`); `None` when the plugin has none for it, or its
    /// answer holds an ordering or normalization CLAP does not define.
    ///
    /// # Examples
    ///
    /// See [`PluginAmbisonic`] for an example.
    #[must_use]
    pub fn config(&self, direction: Direction, port_index: u32) -> Option<AmbisonicConfig> {
        let get = self.view.ext().get_config?;
        let mut raw = clap_ambisonic_config {
            ordering: 0,
            normalization: 0,
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_ambisonic_config`.
        let found = unsafe {
            get(
                self.view.plugin(),
                direction.is_input(),
                port_index,
                &raw mut raw,
            )
        };
        found.then(|| AmbisonicConfig::from_c(&raw)).flatten()
    }
}

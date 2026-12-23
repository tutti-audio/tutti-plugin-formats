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

/// An ambisonic port's format (`clap_ambisonic_config`): its channel ordering and scaling. The order is the
/// port's channel count, `(order + 1)²`.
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
    #[must_use]
    pub const fn new(ordering: AmbisonicOrdering, normalization: AmbisonicNormalization) -> Self {
        Self {
            ordering,
            normalization,
        }
    }
}

impl AmbisonicConfig {
    /// The [`AmbisonicFormat`] of this configuration at `order`; `None` for a FuMa ordering above third
    /// order, where Furse-Malham is not defined.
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

/// The configuration that says a format's ordering and scaling, or the format back when CLAP has none for it
/// (Furse-Malham scaling).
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

/// The ambisonic format of a plugin's ports (`clap_plugin_ambisonic`).
///
/// Taken with [`Plugin::ambisonic`](crate::Plugin::ambisonic). Both methods are `[main-thread]` and
/// exist for an inactive and an active plugin. See the module. The same ABI answers to the stable id and to its `_COMPAT` id.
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

    /// Whether the plugin supports `config` (`[main-thread]`); it says nothing of the order, which is the
    /// port's channel count.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the plugin has no `is_config_supported`.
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

    /// The format of a port (`[main-thread]`); `None` when the plugin has none for it, or its answer holds
    /// an ordering or normalization CLAP does not define.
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

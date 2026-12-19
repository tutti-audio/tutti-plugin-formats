//! `mini-curve-display.h` (draft, `clap.mini-curve-display/3`): a small curve the host draws for a plugin,
//! such as an equalizer's response in a mixer strip.

use std::marker::PhantomData;

use bitflags::bitflags;
use clap_sys::ext::draft::mini_curve_display::{
    CLAP_EXT_MINI_CURVE_DISPLAY, CLAP_MINI_CURVE_DISPLAY_AXIS_NAME_CHANGED,
    CLAP_MINI_CURVE_DISPLAY_CURVE_CHANGED, CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_REDUCTION,
    CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_RESPONSE,
    CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_PHASE_RESPONSE,
    CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TIME_SERIES,
    CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TRANSFER_CURVE,
    CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_UNSPECIFIED, clap_mini_curve_display_curve_data,
    clap_plugin_mini_curve_display,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// What a curve shows (`clap_mini_curve_display_curve_kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CurveKind {
    /// A kind none of the others fits.
    Unspecified,
    /// The total gain response: y in dB, x in Hz (logarithmic).
    GainResponse,
    /// The total phase response: y in radians, x in Hz (logarithmic).
    PhaseResponse,
    /// A transfer curve: x and y in dB.
    TransferCurve,
    /// Gain reduction over time: x the window in seconds from 0, y the level in dB.
    GainReduction,
    /// A generic time series: x the window in seconds from 0, y up to the plugin.
    TimeSeries,
}

impl From<CurveKind> for u32 {
    fn from(kind: CurveKind) -> u32 {
        (match kind {
            CurveKind::Unspecified => CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_UNSPECIFIED,
            CurveKind::GainResponse => CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_RESPONSE,
            CurveKind::PhaseResponse => CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_PHASE_RESPONSE,
            CurveKind::TransferCurve => CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TRANSFER_CURVE,
            CurveKind::GainReduction => CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_REDUCTION,
            CurveKind::TimeSeries => CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TIME_SERIES,
        }) as u32
    }
}

impl TryFrom<u32> for CurveKind {
    type Error = u32;

    fn try_from(raw: u32) -> Result<Self, u32> {
        match i32::try_from(raw) {
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_UNSPECIFIED) => Ok(Self::Unspecified),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_RESPONSE) => Ok(Self::GainResponse),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_PHASE_RESPONSE) => Ok(Self::PhaseResponse),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TRANSFER_CURVE) => Ok(Self::TransferCurve),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_REDUCTION) => Ok(Self::GainReduction),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TIME_SERIES) => Ok(Self::TimeSeries),
            _ => Err(raw),
        }
    }
}

bitflags! {
    /// What a plugin says changed about its curve (`clap_mini_curve_display_change_flags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    pub struct MiniCurveChanged: u32 {
        /// The curve's content changed (only while observed and static).
        const CURVE = CLAP_MINI_CURVE_DISPLAY_CURVE_CHANGED;
        /// The axis names changed (only while observed).
        const AXIS_NAME = CLAP_MINI_CURVE_DISPLAY_AXIS_NAME_CHANGED;
    }
}

/// The ranges of a curve's axes (`clap_mini_curve_display_curve_hints`), which the host gives the plugin with
/// [`Plugin::set_curve_hints`](crate::plugin::Plugin::set_curve_hints): every value is finite and each
/// minimum is at most its maximum.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveHints {
    /// The least x.
    pub x_min: f64,
    /// The greatest x.
    pub x_max: f64,
    /// The least y.
    pub y_min: f64,
    /// The greatest y.
    pub y_max: f64,
}

/// One curve to render: the points are `u16`s the plugin fills (0 and `u16::MAX` are not painted; 1 is the
/// bottom and `u16::MAX - 1` the top). `kind` is the plugin's answer.
#[derive(Debug)]
pub struct CurveData<'c> {
    /// What the curve shows; the plugin sets it in [`render`](PluginMiniCurveDisplay::render).
    pub kind: CurveKind,
    /// The points, leftmost first; the host's pre-allocated buffer.
    pub values: &'c mut [u16],
}

/// The plugin's mini curve (`clap_plugin_mini_curve_display`). Every call is `[main-thread]`.
#[derive(Debug)]
pub struct PluginMiniCurveDisplay<'a, C> {
    view: View<'a, clap_plugin_mini_curve_display>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginMiniCurveDisplay<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_MINI_CURVE_DISPLAY])?,
            _context: PhantomData,
        })
    }

    /// How many curves the plugin wants painted; 0 without `get_curve_count`.
    #[must_use]
    pub fn curve_count(&mut self) -> u32 {
        self.view.ext().get_curve_count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        })
    }

    /// Renders the curves into `out`, first curve first (`render`): the host paints each over the one
    /// before. Returns how many curves were rendered, at most `out.len()`.
    ///
    /// A curve whose kind the plugin sets to a value CLAP does not define ends the count before it.
    pub fn render(&mut self, out: &mut [CurveData<'_>]) -> u32 {
        let Some(render) = self.view.ext().render else {
            return 0;
        };
        let Ok(size) = u32::try_from(out.len()) else {
            return 0;
        };
        let mut raw: Vec<clap_mini_curve_display_curve_data> = out
            .iter_mut()
            .map(|curve| clap_mini_curve_display_curve_data {
                curve_kind: u32::from(curve.kind) as i32,
                values: curve.values.as_mut_ptr(),
                // A slice longer than `u32::MAX` points is cut to what CLAP counts.
                values_count: u32::try_from(curve.values.len()).unwrap_or(u32::MAX),
            })
            .collect();
        // SAFETY: the plugin's own function; `raw` holds `size` entries whose buffers are the exclusive
        // borrows of `out` for the call.
        let rendered = unsafe { render(self.view.plugin(), raw.as_mut_ptr(), size) }.min(size);
        let mut count = 0;
        for (curve, c) in out.iter_mut().zip(&raw).take(rendered as usize) {
            let Ok(kind) = CurveKind::try_from(c.curve_kind as u32) else {
                break;
            };
            curve.kind = kind;
            count += 1;
        }
        count
    }

    /// Tells the plugin whether the curve is observed (`set_observed`). While it is not, `render` is not to
    /// be called; becoming observed invalidates the curve and its axis names.
    pub fn set_observed(&mut self, observed: bool) {
        if let Some(set) = self.view.ext().set_observed {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { set(self.view.plugin(), observed) };
        }
    }

    /// The names of curve `curve_index`'s axes (`get_axis_name`), written into `x` and `y`, which are the one
    /// `name_capacity` of the call and so must have the same length. The names borrow the buffers.
    ///
    /// `Ok(None)` when the plugin answers false (a capacity too small, or no names), or a name is not UTF-8.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when the buffers differ in length or are
    /// empty or longer than `u32::MAX`.
    pub fn axis_name<'o>(
        &mut self,
        curve_index: u32,
        x: &'o mut [u8],
        y: &'o mut [u8],
    ) -> Result<Option<(&'o str, &'o str)>, Error> {
        let invalid = |reason| {
            Error::new(
                Operation::MiniCurveDisplayAxisName,
                ErrorKind::InvalidInput,
                reason,
            )
        };
        if x.len() != y.len() || x.is_empty() {
            return Err(invalid(
                "the two name buffers must have one non-zero capacity",
            ));
        }
        let capacity =
            u32::try_from(x.len()).map_err(|_| invalid("the name buffers are too long"))?;
        let Some(get) = self.view.ext().get_axis_name else {
            return Ok(None);
        };
        x[0] = 0;
        y[0] = 0;
        // SAFETY: the plugin's own function; both buffers are writable for `capacity` bytes.
        let done = unsafe {
            get(
                self.view.plugin(),
                curve_index,
                x.as_mut_ptr().cast(),
                y.as_mut_ptr().cast(),
                capacity,
            )
        };
        if !done {
            return Ok(None);
        }
        let read = |buffer: &'o [u8]| {
            let end = buffer.iter().position(|&b| b == 0)?;
            std::str::from_utf8(&buffer[..end]).ok()
        };
        let (x, y): (&'o [u8], &'o [u8]) = (x, y);
        Ok(read(x).zip(read(y)))
    }
}

pub(crate) fn hints_valid(h: &CurveHints) -> bool {
    [h.x_min, h.x_max, h.y_min, h.y_max]
        .iter()
        .all(|v| v.is_finite())
        && h.x_min <= h.x_max
        && h.y_min <= h.y_max
}

use std::fmt;
use std::iter::FusedIterator;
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

use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::Indices;
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// What a curve shows (`clap_mini_curve_display_curve_kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match i32::try_from(raw) {
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_UNSPECIFIED) => Ok(Self::Unspecified),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_RESPONSE) => Ok(Self::GainResponse),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_PHASE_RESPONSE) => Ok(Self::PhaseResponse),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TRANSFER_CURVE) => Ok(Self::TransferCurve),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_GAIN_REDUCTION) => Ok(Self::GainReduction),
            Ok(CLAP_MINI_CURVE_DISPLAY_CURVE_KIND_TIME_SERIES) => Ok(Self::TimeSeries),
            _ => Err(UnknownValue::new("curve kind", raw)),
        }
    }
}

bitflags! {
    /// What a plugin says changed about its curve (`clap_mini_curve_display_change_flags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct MiniCurveChanged: u32 {
        /// The curve's content changed (only while observed and static).
        const CURVE = CLAP_MINI_CURVE_DISPLAY_CURVE_CHANGED;
        /// The axis names changed (only while observed).
        const AXIS_NAME = CLAP_MINI_CURVE_DISPLAY_AXIS_NAME_CHANGED;
    }
}

/// The ranges of a curve's axes (`clap_mini_curve_display_curve_hints`), which the host gives the
/// plugin with [`Plugin::set_curve_hints`](crate::Plugin::set_curve_hints) for one [`CurveKind`].
/// The header's rules hold when the hints are given, not when the value is built: every value is
/// finite, each minimum is at most its maximum, the x range of a
/// [`GainResponse`](CurveKind::GainResponse) or [`PhaseResponse`](CurveKind::PhaseResponse) curve
/// (in Hz) starts above 0, and the x range of a [`GainReduction`](CurveKind::GainReduction) or
/// [`TimeSeries`](CurveKind::TimeSeries) curve (in seconds) starts at 0 and lasts more than 0.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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

impl CurveHints {
    /// The ranges `x_min..=x_max` and `y_min..=y_max`. Nothing is checked here:
    /// [`set_curve_hints`](crate::Plugin::set_curve_hints) refuses, with
    /// [`ErrorKind::InvalidInput`], a range that breaks the rules above.
    ///
    /// # Examples
    ///
    /// See [`Plugin::set_curve_hints`](crate::Plugin::set_curve_hints), which takes them:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_clap_test_plugin::library_path();
    /// # // The test plugin offers its draft extensions only when told to.
    /// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
    /// # let test = unsafe { libloading::Library::new(&path) }?;
    /// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
    /// # offer(0x7FFF);
    /// # let entry = Entry::open(&path)?;
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::{CurveHints, CurveKind, ErrorKind};
    ///
    /// let gain = CurveHints::new(20.0, 20_000.0, -24.0, 24.0); // Hz across, dB up
    /// plugin.set_curve_hints(CurveKind::GainResponse, Some(gain))?;
    ///
    /// let backwards = CurveHints::new(20_000.0, 20.0, -24.0, 24.0);
    /// let refused = plugin.set_curve_hints(CurveKind::GainResponse, Some(backwards));
    /// assert_eq!(refused.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn new(x_min: f64, x_max: f64, y_min: f64, y_max: f64) -> Self {
        Self {
            x_min,
            x_max,
            y_min,
            y_max,
        }
    }
}

/// One curve to render: the points are `u16`s the plugin fills (0 and `u16::MAX` are not painted; 1
/// is the bottom and `u16::MAX - 1` the top). `kind` is the plugin's answer.
#[derive(Debug)]
#[non_exhaustive]
pub struct CurveData<'c> {
    /// What the curve shows; the plugin sets it in [`render`](PluginMiniCurveDisplay::render).
    pub kind: CurveKind,
    /// The points, leftmost first; the host's pre-allocated buffer.
    pub values: &'c mut [u16],
}

impl<'c> CurveData<'c> {
    /// A curve of `kind` whose points the plugin fills into `values`.
    ///
    /// # Examples
    ///
    /// See [`PluginMiniCurveDisplay`] for an example.
    #[must_use]
    pub fn new(kind: CurveKind, values: &'c mut [u16]) -> Self {
        Self { kind, values }
    }
}

/// A small graph of what a plugin does, such as its EQ curve, to draw on the mixer without opening
/// it.
///
/// The plugin computes the points and the app paints them. Ask for this with
/// [`Plugin::mini_curve_display`](crate::Plugin::mini_curve_display), which answers `None` when the
/// plugin draws no curve. This is `clap_plugin_mini_curve_display`, a draft. Every call is
/// `[main-thread]`, in an inactive or an active plugin.
///
/// # Examples
///
/// Rendering the curves a plugin has:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{CurveData, CurveKind};
///
/// let mut curve = plugin.mini_curve_display().ok_or("no curve")?;
/// curve.set_observed(true); // the app is showing it
/// let (mut first, mut second) = ([0u16; 64], [0u16; 64]);
/// let mut out = [
///     CurveData::new(CurveKind::Unspecified, &mut first),
///     CurveData::new(CurveKind::Unspecified, &mut second),
/// ];
/// assert_eq!(curve.render(&mut out)?, 2);
/// assert_eq!(out[0].kind, CurveKind::GainResponse);
/// assert_eq!(out[1].values[0], 101);
/// # Ok(())
/// # }
/// ```
///
/// Painting a gain response:
///
/// ```no_run
/// use tutti_clap::{CurveData, CurveHints, CurveKind};
/// use tutti_clap::{Inactive, Plugin};
///
/// // Paint a gain response of 128 points over 20 Hz to 20 kHz and -24 to +24 dB.
/// fn paint(plugin: &mut Plugin<Inactive>) -> Result<Vec<Vec<u16>>, tutti_clap::Error> {
///     let hints = CurveHints::new(20.0, 20_000.0, -24.0, 24.0);
///     plugin.set_curve_hints(CurveKind::GainResponse, Some(hints))?;
///     let Some(mut curve) = plugin.mini_curve_display() else { return Ok(Vec::new()) };
///     curve.set_observed(true);
///     let count = curve.axis_names().len();
///     let mut buffers = vec![vec![0u16; 128]; count];
///     let mut data: Vec<CurveData<'_>> = buffers
///         .iter_mut()
///         .map(|values| CurveData::new(CurveKind::Unspecified, values))
///         .collect();
///     let rendered = curve.render(&mut data)?;
///     drop(data);
///     buffers.truncate(rendered as usize);
///     Ok(buffers)
/// }
/// # let _ = paint;
/// ```
///
/// # Using it
///
/// A curve is a row of `u16` points the plugin fills into a buffer the host owns. A plugin may give
/// several curves (a filter's gain and phase response), each with a [`CurveKind`] that says what
/// its axes mean.
///
/// 1. Offer the extension with
///    [`HostExtensions::MINI_CURVE_DISPLAY`](crate::HostExtensions::MINI_CURVE_DISPLAY) in
///    [`Host::with_extensions`](crate::Host::with_extensions).
/// 2. Tell the plugin the ranges of the axes with
///    [`Plugin::set_curve_hints`](crate::Plugin::set_curve_hints), one [`CurveKind`] at a time (the
///    plugin reads them with the host's `get_hints`).
/// 3. Call [`set_observed(true)`](Self::set_observed) while a mixer strip shows the curve, and
///    `false` when it stops: becoming observed invalidates the curve and its axis names.
/// 4. Read the axis names with [`axis_names`](Self::axis_names), whose length is the number of
///    curves the plugin wants painted, then call [`render`](Self::render) with one [`CurveData`]
///    per curve, each over a buffer of the width the strip paints.
///
/// # What the host must do
///
/// A plugin says its curve changed with `clap_host_mini_curve_display::changed`, which arrives as
/// [`Notices::mini_curve`](crate::Notices::mini_curve), the flags of every call ORed
/// ([`MiniCurveChanged`]). After one the app renders again (and reads the
/// axis names again after [`MiniCurveChanged::AXIS_NAME`](crate::MiniCurveChanged::AXIS_NAME)). A
/// plugin may declare its curve dynamic (it changes without telling, as a gain-reduction trace
/// does) with `set_dynamic`, which arrives as
/// [`Notices::mini_curve_dynamic`](crate::Notices::mini_curve_dynamic): the app then redraws on its
/// own clock instead of waiting for `changed`.
pub struct PluginMiniCurveDisplay<'a, C> {
    view: View<'a, clap_plugin_mini_curve_display>,
    /// What the app last said with [`set_observed`](Self::set_observed), kept by the plugin.
    observed: &'a mut bool,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginMiniCurveDisplay<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginMiniCurveDisplay")
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginMiniCurveDisplay<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, observed: &'a mut bool) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_MINI_CURVE_DISPLAY])?,
            observed,
            _context: PhantomData,
        })
    }

    /// How many curves the plugin wants painted; 0 without `get_curve_count`.
    /// [`axis_names`](Self::axis_names) reports it as its length.
    #[must_use]
    fn curve_count(&mut self) -> u32 {
        self.view.ext().get_curve_count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        })
    }

    /// Renders the curves into `out`, first curve first (`render`): the host paints each over the
    /// one before. Returns how many curves were rendered, at most `out.len()`; each of those has
    /// its [`kind`](CurveData::kind) set by the plugin and its points filled in.
    ///
    /// A curve whose kind the plugin sets to a value CLAP does not define ends the count before it.
    /// The count is 0, with the plugin not called, when `out` is longer than `u32::MAX` or the
    /// plugin has no `render`; a buffer longer than `u32::MAX` points is cut to what CLAP counts.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, while the curve is not observed
    /// ([`set_observed`](Self::set_observed)): mini-curve-display.h says `render` can't be called
    /// then.
    ///
    /// # Examples
    ///
    /// A curve nobody is shown is not rendered:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_clap_test_plugin::library_path();
    /// # // The test plugin offers its draft extensions only when told to.
    /// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
    /// # let test = unsafe { libloading::Library::new(&path) }?;
    /// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
    /// # offer(0x7FFF);
    /// # let entry = Entry::open(&path)?;
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::ErrorKind;
    ///
    /// let mut curve = plugin.mini_curve_display().ok_or("no curve")?;
    /// let hidden = curve.render(&mut []);
    /// assert_eq!(hidden.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok(())
    /// # }
    /// ```
    pub fn render(&mut self, out: &mut [CurveData<'_>]) -> Result<u32, Error> {
        if !*self.observed {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "render the mini curve",
                "the curve is not observed",
            ));
        }
        let Some(render) = self.view.ext().render else {
            return Ok(0);
        };
        let Ok(size) = u32::try_from(out.len()) else {
            return Ok(0);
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
        Ok(count)
    }

    /// Tells the plugin whether the curve is observed (`set_observed`). While it is not, `render`
    /// is not to be called ([`render`](Self::render) refuses); becoming observed invalidates the
    /// curve and its axis names. Does nothing to the plugin when it has no `set_observed`, but the
    /// binding's own record of the state changes either way.
    ///
    /// # Examples
    ///
    /// See [`PluginMiniCurveDisplay`] for an example.
    pub fn set_observed(&mut self, observed: bool) {
        *self.observed = observed;
        if let Some(set) = self.view.ext().set_observed {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { set(self.view.plugin(), observed) };
        }
    }

    /// The names of the axes of each curve, curve 0 first (`get_axis_name`): the count is read now,
    /// and each item asks the plugin for one curve with the binding's own buffers, grown once for a
    /// longer name.
    ///
    /// An item is an `Err` when the plugin answers false for a curve it counted
    /// ([`ErrorKind::Refused`]), a name is not UTF-8 or the plugin has no `get_axis_name`
    /// ([`ErrorKind::Malformed`]). The iterator's length is the number of curves the plugin wants
    /// painted: 0 when it has no `get_curve_count`.
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants
    /// every readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the
    /// first with `?`.
    pub fn axis_names(&mut self) -> AxisNames<'_> {
        let end = self.curve_count();
        AxisNames {
            plugin: self.view.plugin(),
            get: self.view.ext().get_axis_name,
            indices: Indices::new(end, "read an axis name"),
            _borrow: PhantomData,
        }
    }
}

/// The axis names of one curve.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AxisName {
    /// The x axis.
    pub x: String,
    /// The y axis.
    pub y: String,
}

type GetAxisName = Option<
    unsafe extern "C" fn(
        *const clap_sys::plugin::clap_plugin,
        u32,
        *mut std::ffi::c_char,
        *mut std::ffi::c_char,
        u32,
    ) -> bool,
>;

/// The axis names of a plugin's curves: [`PluginMiniCurveDisplay::axis_names`].
pub struct AxisNames<'a> {
    plugin: *const clap_sys::plugin::clap_plugin,
    get: GetAxisName,
    indices: Indices,
    _borrow: PhantomData<&'a mut ()>,
}

impl fmt::Debug for AxisNames<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AxisNames")
            .field("remaining", &self.indices.len())
            .finish_non_exhaustive()
    }
}

impl AxisNames<'_> {
    fn read(&self, index: u32) -> Result<AxisName, Error> {
        let refused = |kind, what| Error::new(kind, "read an axis name", what);
        let get = self
            .get
            .ok_or_else(|| refused(ErrorKind::Malformed, "the plugin has no get_axis_name"))?;
        // The name capacity is one number for both buffers: a first try, then a larger one.
        for capacity in [crate::string_sizes::CLAP_NAME_SIZE, 4096] {
            let mut x = vec![0u8; capacity];
            let mut y = vec![0u8; capacity];
            // SAFETY: the plugin's own function, on the main thread; both buffers are writable for
            // `capacity` bytes.
            let done = unsafe {
                get(
                    self.plugin,
                    index,
                    x.as_mut_ptr().cast(),
                    y.as_mut_ptr().cast(),
                    capacity as u32,
                )
            };
            if !done {
                continue;
            }
            let text = |buffer: &[u8]| {
                let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
                String::from_utf8(buffer[..end].to_vec()).map_err(|e| {
                    Error::with_source(
                        ErrorKind::Malformed,
                        "read an axis name",
                        "an axis name is not UTF-8",
                        e,
                    )
                })
            };
            return Ok(AxisName {
                x: text(&x)?,
                y: text(&y)?,
            });
        }
        Err(refused(
            ErrorKind::Refused,
            "the plugin has no names for this curve",
        ))
    }
}

impl Iterator for AxisNames<'_> {
    type Item = Result<AxisName, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = match self.indices.next()? {
            Ok(index) => index,
            Err(error) => return Some(Err(error)),
        };
        Some(self.read(index))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

impl ExactSizeIterator for AxisNames<'_> {}

impl FusedIterator for AxisNames<'_> {}

/// The rules of mini-curve-display.h for the hints of a curve of `kind`: every value finite, each
/// minimum at most its maximum, a response curve's x (in Hz, logarithmic) above 0, and a time axis
/// starting at 0 ("x_min is always 0") and lasting more than 0.
pub(crate) fn hints_valid(kind: CurveKind, h: &CurveHints) -> bool {
    let x_ok = match kind {
        CurveKind::GainResponse | CurveKind::PhaseResponse => h.x_min > 0.0,
        CurveKind::GainReduction | CurveKind::TimeSeries => h.x_min == 0.0 && h.x_max > 0.0,
        _ => true,
    };
    [h.x_min, h.x_max, h.y_min, h.y_max]
        .iter()
        .all(|v| v.is_finite())
        && h.x_min <= h.x_max
        && h.y_min <= h.y_max
        && x_ok
}

//! `ivsteditcontroller.h`: the edit controller's parameters, and what the host does to them.
//!
//! A VST 3 plugin publishes its parameters through its edit controller as a list of [`ParameterInfo`]
//! records addressed by a stable [`ParamId`]. A value is **normalized**
//! ([`Normalized`], `0..=1`) on the wire and *plain* in the plugin's own unit (decibels,
//! hertz): the controller converts between them ([`plain`](PluginParams::plain),
//! [`normalized`](PluginParams::normalized)) and to and from the text it shows
//! ([`value_to_text`](PluginParams::value_to_text), [`text_to_value`](PluginParams::text_to_value)).
//!
//! # Using it
//!
//! 1. [`Plugin::params`](crate::plugin::Plugin::params) gives the view, `None` when the plugin has no edit
//!    controller. It exists in every state a plugin has after creation ([`Inactive`](crate::plugin::Inactive),
//!    [`SetUp`](crate::plugin::SetUp) and [`Active`](crate::plugin::Active)).
//! 2. [`iter`](PluginParams::iter) lists the parameters in the controller's order; a parameter that breaks a
//!    rule is an `Err` item and the walk goes on. [`info`](PluginParams::info) looks one up by its id.
//! 3. [`value`](PluginParams::value) reads the controller's current value and
//!    [`set_value`](PluginParams::set_value) writes one. An app that follows the plugin's own edits reads them
//!    with [`Plugin::edits`](crate::plugin::Plugin::edits).
//!
//! # What the host must do
//!
//! The plugin tells the host what its editor does through the component handler, which the binding
//! implements: a gesture is `beginEdit`, any number of `performEdit` and `endEdit`. The binding records
//! them (see the [`host`](crate::host) module): read [`Plugin::next_host_event`] first, for
//! [`HostEvent::BeginEdit`](crate::host::HostEvent::BeginEdit) and
//! [`HostEvent::EndEdit`](crate::host::HostEvent::EndEdit), then [`Plugin::edits`] for the latest value of
//! each parameter edited. `setParamNormalized` is "never passed back to the host" by the controller
//! (`ivsteditcontroller.h`): a `performEdit` that arrives while the app's own
//! [`set_value`](PluginParams::set_value) is running is dropped and counted in
//! [`Plugin::edits_lost`](crate::plugin::Plugin::edits_lost), not recorded as an edit.
//!
//! When the *host* edits a parameter that is not automatable, not read-only and not hidden, it brackets the
//! sequence of `set_value` with [`begin_edit`](PluginParams::begin_edit) and
//! [`end_edit`](PluginParams::end_edit) (`IEditControllerHostEditing`).
//!
//! # Values from the plugin
//!
//! A value the plugin hands out is checked and never clamped: a normalized value outside `0..=1` or NaN, a
//! plain value that is not finite, a text that is not text (an unpaired surrogate), a parameter that breaks a
//! rule of the header, is [`ErrorKind::Malformed`]: the plugin broke the spec, and the error says so rather
//! than hide it. A value the app passes is checked first: an id VST 3 reserves for the host (above
//! `0x7FFFFFFF`) or a text with a NUL is [`ErrorKind::InvalidInput`] and the plugin is not called.
//!
//! # Errors
//!
//! Every call fails with one of [`Operation::ParamsInfo`], [`Operation::ParamsValue`],
//! [`Operation::ParamsSetValue`], [`Operation::ParamsValueToText`], [`Operation::ParamsTextToValue`],
//! [`Operation::ParamsConvert`] or [`Operation::ParamsEdit`]. [`ErrorKind::InvalidInput`] is the app's
//! argument, [`ErrorKind::Malformed`] the plugin breaking a rule. Where a call lists [`ErrorKind::Refused`]
//! for "an answer but `kResultOk`", the kind follows the answer (the `tresult` stays on the error):
//! `Refused` for `kResultFalse`, `kInvalidArgument` and `kInternalError`, [`ErrorKind::Unsupported`] for
//! `kNoInterface` and `kNotImplemented`, [`ErrorKind::WrongState`] for `kNotInitialized`,
//! [`ErrorKind::OutOfMemory`] for `kOutOfMemory`, and `Malformed` for a code no header defines.
//!
//! # Examples
//!
//! List the parameters with their values and their texts:
//!
//! ```no_run
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn describe(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_vst3::Error> {
//!     let Some(params) = plugin.params() else { return Ok(Vec::new()) };
//!     let mut lines = Vec::new();
//!     for info in params.iter() {
//!         let info = info?;
//!         let value = params.value(info.id)?;
//!         let text = params.value_to_text(info.id, value)?.unwrap_or_default();
//!         lines.push(format!("{}: {text} {}", info.title, info.units));
//!     }
//!     Ok(lines)
//! }
//! # let _ = describe;
//! ```
//!
//! A walk goes on past a parameter that breaks a rule: the bad one is an `Err` item, and `len()` stays the
//! count. A host that wants every readable parameter skips the errors and may report them:
//!
//! ```no_run
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn readable(plugin: &mut Plugin<Inactive>) -> Vec<String> {
//!     let Some(params) = plugin.params() else { return Vec::new() };
//!     let mut titles = Vec::new();
//!     for item in params.iter() {
//!         match item {
//!             Ok(info) => titles.push(info.title),
//!             Err(error) => eprintln!("a parameter is skipped: {error}"),
//!         }
//!     }
//!     titles
//! }
//! # let _ = readable;
//! ```
//!
//! Set a value and read it back:
//!
//! ```no_run
//! use tutti_units::{Normalized, ParamId};
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn half(plugin: &mut Plugin<Inactive>, id: ParamId) -> Result<Normalized, tutti_vst3::Error> {
//!     let mut params = plugin.params().expect("the plugin has an edit controller");
//!     params.set_value(id, Normalized::new(0.5).unwrap())?;
//!     params.value(id)
//! }
//! # let _ = half;
//! ```
//!
//! [`Plugin::next_host_event`]: crate::plugin::Plugin::next_host_event
//! [`Plugin::edits`]: crate::plugin::Plugin::edits
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`ErrorKind::WrongState`]: crate::ErrorKind::WrongState
//! [`ErrorKind::OutOfMemory`]: crate::ErrorKind::OutOfMemory
//! [`Operation::ParamsInfo`]: crate::Operation::ParamsInfo
//! [`Operation::ParamsValue`]: crate::Operation::ParamsValue
//! [`Operation::ParamsSetValue`]: crate::Operation::ParamsSetValue
//! [`Operation::ParamsValueToText`]: crate::Operation::ParamsValueToText
//! [`Operation::ParamsTextToValue`]: crate::Operation::ParamsTextToValue
//! [`Operation::ParamsConvert`]: crate::Operation::ParamsConvert
//! [`Operation::ParamsEdit`]: crate::Operation::ParamsEdit

use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use bitflags::bitflags;
use tutti_units::{Normalized, ParamId};
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IEditController, IEditController2, IEditController2Trait, IEditControllerHostEditing,
    IEditControllerHostEditingTrait, IEditControllerTrait, ParameterInfo as RawInfo, String128,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::id::{MAX_PARAM_ID, UnitId, param_id};
use crate::plugin::{MAX_PARAMS, Main, Parts};
use crate::text;
use crate::tresult::{Reading, only_ok, read, refusal};

bitflags! {
    /// A parameter's flags (`ParameterInfo::ParameterFlags`). Bits the header leaves undefined are kept.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ParameterFlags: u32 {
        /// The host can automate the parameter (`kCanAutomate`).
        const CAN_AUTOMATE = 1;
        /// The parameter cannot be changed from outside the plugin (`kIsReadOnly`).
        const IS_READ_ONLY = 1 << 1;
        /// A value out of the limits wraps around (`kIsWrapAround`).
        const IS_WRAP_AROUND = 1 << 2;
        /// The parameter is shown as a list (`kIsList`).
        const IS_LIST = 1 << 3;
        /// The parameter is not shown and cannot be changed from outside (`kIsHidden`, 3.7.0).
        const IS_HIDDEN = 1 << 4;
        /// The parameter is a program change, its unit says which list (`kIsProgramChange`).
        const IS_PROGRAM_CHANGE = 1 << 15;
        /// The plugin's bypass: stepped, one per plugin (`kIsBypass`).
        const IS_BYPASS = 1 << 16;
    }
}

/// How a knob responds to the mouse (`IEditController2::KnobModes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KnobMode {
    /// Circular, absolute (`kCircularMode`).
    Circular,
    /// Circular, relative (`kRelativCircularMode`).
    RelativeCircular,
    /// Linear (`kLinearMode`).
    Linear,
}

impl KnobMode {
    fn raw(self) -> i32 {
        match self {
            Self::Circular => 0,
            Self::RelativeCircular => 1,
            Self::Linear => 2,
        }
    }
}

/// One parameter a controller describes (`ParameterInfo`).
///
/// The binding checks what the SDK's validator (`testsuite/general/scanparameters.cpp`) rejects and a host
/// needs to read the record: the id is one a plugin may use (lines 126-132) and no other parameter has it
/// (134-142), the texts are text, the step count is not negative (146-152), the default is a normalized value
/// or `-1` (194-201), the title is not empty (170-175: "has no title"), and the unit id is not below `-1`
/// (205-210).
/// The rest of what the header says (a read-only parameter is not automatable, a program change names a unit
/// with a list) is passed as the plugin declared it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParameterInfo {
    /// The parameter's stable id.
    pub id: ParamId,
    /// The parameter's title ("Volume").
    pub title: String,
    /// The short title ("Vol").
    pub short_title: String,
    /// The unit of the plain value ("dB").
    pub units: String,
    /// The number of steps: `0` continuous, `1` a toggle, otherwise the number of values minus one.
    pub step_count: u32,
    /// The default, normalized; `None` when the plugin answers `-1`, which the SDK's validator accepts as "no
    /// default" (`scanparameters.cpp:194-195`).
    pub default: Option<Normalized>,
    /// The unit the parameter belongs to: `None` when the plugin gave `-1` (`kNoParentUnitId`, "no unit").
    pub unit: Option<UnitId>,
    /// The parameter's flags.
    pub flags: ParameterFlags,
}

impl ParameterInfo {
    /// A continuous parameter `id` called `title`, starting at `default`, in the root unit with no flags,
    /// short title or units.
    #[must_use]
    pub fn new(id: ParamId, title: impl Into<String>, default: Normalized) -> Self {
        Self {
            id,
            title: title.into(),
            short_title: String::new(),
            units: String::new(),
            step_count: 0,
            default: Some(default),
            unit: Some(UnitId::ROOT),
            flags: ParameterFlags::empty(),
        }
    }

    /// The parameter with the short title `short_title`.
    #[must_use]
    pub fn with_short_title(mut self, short_title: impl Into<String>) -> Self {
        self.short_title = short_title.into();
        self
    }

    /// The parameter with no default (the plugin's `-1`).
    #[must_use]
    pub fn without_default(mut self) -> Self {
        self.default = None;
        self
    }

    /// The parameter with the unit text `units`.
    #[must_use]
    pub fn with_units(mut self, units: impl Into<String>) -> Self {
        self.units = units.into();
        self
    }

    /// The parameter with `step_count` steps.
    #[must_use]
    pub fn with_step_count(mut self, step_count: u32) -> Self {
        self.step_count = step_count;
        self
    }

    /// The parameter in `unit`.
    #[must_use]
    pub fn with_unit(mut self, unit: Option<UnitId>) -> Self {
        self.unit = unit;
        self
    }

    /// The parameter with `flags`.
    #[must_use]
    pub fn with_flags(mut self, flags: ParameterFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// The edit controller's parameters (`IEditController`, `IEditController2`, `IEditControllerHostEditing`): the
/// view [`Plugin::params`](crate::plugin::Plugin::params) gives. The module docs are the guide.
///
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`.
///
/// # Examples
///
/// ```no_run
/// # use tutti_vst3::plugin::{Inactive, Plugin};
/// fn titles(plugin: &mut Plugin<Inactive>) -> Vec<String> {
///     let Some(params) = plugin.params() else { return Vec::new() };
///     params.iter().filter_map(Result::ok).map(|p| p.title).collect()
/// }
/// # let _ = titles;
/// ```
pub struct PluginParams<'a, C> {
    parts: Parts<'a>,
    controller: &'a ComPtr<IEditController>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginParams<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginParams").finish_non_exhaustive()
    }
}

/// The parameters of a [`PluginParams`] view: see [`PluginParams::iter`].
pub struct ParameterInfos<'v, 'a, C> {
    view: &'v PluginParams<'a, C>,
    next: usize,
    len: usize,
    /// The count was wrong: the one `Err` item the walk yields before it ends.
    bad_count: Option<&'static str>,
    /// The ids already listed, to refuse a second parameter with one.
    seen: Vec<u32>,
}

impl<C> Clone for ParameterInfos<'_, '_, C> {
    fn clone(&self) -> Self {
        Self {
            view: self.view,
            next: self.next,
            len: self.len,
            bad_count: self.bad_count,
            seen: self.seen.clone(),
        }
    }
}

impl<C> fmt::Debug for ParameterInfos<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParameterInfos")
            .field("next", &self.next)
            .field("len", &self.len)
            .finish()
    }
}

impl<C: Main> Iterator for ParameterInfos<'_, '_, C> {
    type Item = Result<ParameterInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(reason) = self.bad_count.take() {
            self.len = self.next;
            return Some(Err(Error::malformed(Operation::ParamsInfo, reason)));
        }
        if self.next >= self.len {
            return None;
        }
        let index = self.next;
        self.next += 1;
        Some(self.view.read(index).and_then(|raw| {
            if self.seen.contains(&raw.id) {
                return Err(Error::malformed(
                    Operation::ParamsInfo,
                    "two parameters have the same id (scanparameters.cpp:134-142)",
                ));
            }
            self.seen.push(raw.id);
            decode(raw)
        }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.len - self.next + usize::from(self.bad_count.is_some());
        (left, Some(left))
    }
}

impl<C: Main> ExactSizeIterator for ParameterInfos<'_, '_, C> {}
impl<C: Main> FusedIterator for ParameterInfos<'_, '_, C> {}

/// The text of a `String128` field, or the parameter's malformation.
fn field(units: &[u16], reason: &'static str) -> Result<String, Error> {
    text::utf16(units).ok_or_else(|| Error::malformed(Operation::ParamsInfo, reason))
}

/// A raw record, checked.
fn decode(raw: RawInfo) -> Result<ParameterInfo, Error> {
    let malformed = |reason| Error::malformed(Operation::ParamsInfo, reason);
    let id = param_id(raw.id)
        .ok_or_else(|| malformed("a parameter's id is above 0x7FFFFFFF, which VST 3 reserves"))?;
    let step_count = u32::try_from(raw.stepCount)
        .map_err(|_| malformed("a parameter has a negative step count"))?;
    let default = if raw.defaultNormalizedValue == -1.0 {
        None
    } else {
        Some(
            Normalized::new(raw.defaultNormalizedValue)
                .ok_or_else(|| malformed("a parameter's default is not a normalized value"))?,
        )
    };
    if raw.unitId < -1 {
        return Err(malformed("a parameter's unit id is below -1"));
    }
    let title = field(&raw.title, "a parameter's title is not text")?;
    if title.is_empty() {
        return Err(malformed("a parameter has no title"));
    }
    Ok(ParameterInfo {
        id,
        title,
        short_title: field(&raw.shortTitle, "a parameter's short title is not text")?,
        units: field(&raw.units, "a parameter's units are not text")?,
        step_count,
        default,
        unit: UnitId::new(raw.unitId),
        flags: ParameterFlags::from_bits_retain(raw.flags as u32),
    })
}

impl<'a, C: Main> PluginParams<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?,
            parts,
            _context: PhantomData,
        })
    }

    /// The reserved ids and the other inputs the plugin is not asked about.
    fn id(&self, operation: Operation, id: ParamId) -> Result<u32, Error> {
        if id.get() > MAX_PARAM_ID {
            return Err(Error::new(
                operation,
                ErrorKind::InvalidInput,
                "the parameter id is above 0x7FFFFFFF, which VST 3 reserves for the host",
            ));
        }
        Ok(id.get())
    }

    /// `getParameterCount`, checked wherever it is read: the controller may answer another count than it did
    /// at creation, and a hostile one anything.
    fn count(&self) -> Result<usize, &'static str> {
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let count = unsafe { self.controller.getParameterCount() };
        match usize::try_from(count) {
            Ok(count) if count <= MAX_PARAMS => Ok(count),
            Ok(_) => Err("the controller counted more parameters than a host lists"),
            Err(_) => Err("the controller counted a negative number of parameters"),
        }
    }

    fn checked_count(&self) -> Result<usize, Error> {
        self.count()
            .map_err(|reason| Error::malformed(Operation::ParamsInfo, reason))
    }

    /// The raw record at `index`, as the plugin wrote it.
    fn read(&self, index: usize) -> Result<RawInfo, Error> {
        let index = i32::try_from(index).map_err(|_| {
            Error::new(
                Operation::ParamsInfo,
                ErrorKind::InvalidInput,
                "the parameter index does not fit an int32",
            )
        })?;
        // SAFETY: an all-zero `ParameterInfo` is valid plain data.
        let mut raw: RawInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe { self.controller.getParameterInfo(index, &mut raw) };
        if read(r) != Reading::Ok {
            return Err(Error::malformed(
                Operation::ParamsInfo,
                "the controller has no parameter for an index below its count",
            )
            .with_tresult(r));
        }
        Ok(raw)
    }

    /// The parameters, in the controller's order, as owned copies.
    ///
    /// The iterator knows its length (`getParameterCount`, read once), is fused and clones. A parameter that
    /// breaks a rule is an `Err` item and the walk goes on to the next index; a count that is negative or above
    /// 1,048,576 (2^20) is one `Err` item and the end of the walk.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error ([`Operation::ParamsInfo`]) when the controller does not
    /// describe an index below its count, the id is above `0x7FFFFFFF` or an earlier parameter's, a text is
    /// not text, the step count is negative, the default is neither a normalized value nor `-1`, or the unit
    /// id is below `-1`.
    #[must_use]
    pub fn iter(&self) -> ParameterInfos<'_, 'a, C> {
        let (len, bad_count) = match self.count() {
            Ok(len) => (len, None),
            Err(reason) => (0, Some(reason)),
        };
        ParameterInfos {
            view: self,
            next: 0,
            len,
            bad_count,
            seen: Vec::new(),
        }
    }

    /// The parameter `id`, found by a scan of the controller's list (the identity of a parameter is its id,
    /// not its index); `None` when the controller has none. The first record with `id` is the answer, and is
    /// checked as [`iter`](Self::iter) checks it; every other record is skipped unchecked (an index the controller
    /// does not describe, or a malformed record of another parameter).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an id VST 3 reserves ([`Operation::ParamsInfo`]);
    /// [`ErrorKind::Malformed`] when the count is negative or above 1,048,576 (2^20), or the record with `id` breaks
    /// a rule of [`iter`](Self::iter).
    pub fn info(&self, id: ParamId) -> Result<Option<ParameterInfo>, Error> {
        let wanted = self.id(Operation::ParamsInfo, id)?;
        for index in 0..self.checked_count()? {
            if let Ok(raw) = self.read(index)
                && raw.id == wanted
            {
                return decode(raw).map(Some);
            }
        }
        Ok(None)
    }

    /// The parameter's current normalized value (`getParamNormalized`).
    ///
    /// The header gives no answer for an id the controller does not have (the SDK's answers `0`): use
    /// [`info`](Self::info) to know the id exists.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an id VST 3 reserves; [`ErrorKind::Malformed`] when the plugin's value
    /// is outside `0..=1` or NaN.
    pub fn value(&self, id: ParamId) -> Result<Normalized, Error> {
        let id = self.id(Operation::ParamsValue, id)?;
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let value = unsafe { self.controller.getParamNormalized(id) };
        Normalized::new(value).ok_or_else(|| {
            Error::malformed(
                Operation::ParamsValue,
                "the controller's value is outside 0..=1 or not a number",
            )
        })
    }

    /// Sets the parameter's normalized value (`setParamNormalized`).
    ///
    /// The controller must not echo the change to the host through the component handler: a `performEdit` of
    /// this parameter that arrives during this call is dropped and counted in
    /// [`edits_lost`](crate::plugin::Plugin::edits_lost). A `performEdit` of another parameter (one the
    /// controller moved as a consequence) is the plugin's own edit and is recorded. The host brackets the
    /// values of a parameter that is not automatable with [`begin_edit`](Self::begin_edit) and
    /// [`end_edit`](Self::end_edit).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an id VST 3 reserves; [`ErrorKind::Refused`] when the controller does
    /// not answer `kResultOk` (an id it does not have is `kInvalidArgument`), the kind following the answer as
    /// the [module docs](self#errors) say. Every error is [`Operation::ParamsSetValue`].
    pub fn set_value(&mut self, id: ParamId, value: Normalized) -> Result<(), Error> {
        let op = Operation::ParamsSetValue;
        let id = self.id(op, id)?;
        // A `performEdit` during the call is the controller echoing it. A cell that cannot be reached
        // (a role held on this thread) leaves the flag as it was.
        let was = self
            .parts
            .edits
            .with(self.parts.shared, |s| s.setting.replace(Some(id)));
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { self.controller.setParamNormalized(id, value.get()) };
        if let Some(was) = was {
            let _ = self
                .parts
                .edits
                .with(self.parts.shared, |s| s.setting.set(was));
        }
        only_ok(op, r, "the controller refused the value")
    }

    /// `value` as the text the controller shows for the parameter (`getParamStringByValue`); `None` when it
    /// answers `kResultFalse` or `kNotImplemented` (no text).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an id VST 3 reserves; [`ErrorKind::Refused`] for any other answer but
    /// `kResultOk`; [`ErrorKind::Malformed`] for text that is not text.
    pub fn value_to_text(&self, id: ParamId, value: Normalized) -> Result<Option<String>, Error> {
        let op = Operation::ParamsValueToText;
        let id = self.id(op, id)?;
        let mut units: String128 = [0; 128];
        // SAFETY: `[UI-thread & Connected]`; `units` is the plugin's out-parameter.
        let r = unsafe {
            self.controller
                .getParamStringByValue(id, value.get(), &mut units)
        };
        match read(r) {
            Reading::Ok => {}
            Reading::False | Reading::NotImplemented => return Ok(None),
            _ => return Err(refusal(op, r, "the controller refused to show the value")),
        }
        text::utf16(&units)
            .map(Some)
            .ok_or_else(|| Error::malformed(op, "the controller's text is not text"))
    }

    /// The normalized value `text` stands for (`getParamValueByString`); `None` when the controller answers
    /// `kResultFalse` or `kNotImplemented` (it cannot read the text).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, for an id VST 3 reserves or a text with a NUL;
    /// `Ok(None)`, without calling it, for a text of more than 127 UTF-16 units (the size of a `String128`,
    /// which a controller may copy it into: no parameter's text is longer, so the controller could not read it
    /// anyway); [`ErrorKind::Refused`] for any other answer but `kResultOk`; [`ErrorKind::Malformed`] when the value
    /// is outside `0..=1` or NaN.
    pub fn text_to_value(&self, id: ParamId, text: &str) -> Result<Option<Normalized>, Error> {
        let op = Operation::ParamsTextToValue;
        let id = self.id(op, id)?;
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if units.contains(&0) {
            return Err(Error::new(
                op,
                ErrorKind::InvalidInput,
                "the text holds a NUL",
            ));
        }
        if units.len() > 127 {
            return Ok(None);
        }
        units.push(0);
        let mut value = 0.0;
        // SAFETY: `[UI-thread & Connected]`; `units` is a NUL-terminated `TChar` string and `value` is the
        // plugin's out-parameter.
        let r = unsafe {
            self.controller
                .getParamValueByString(id, units.as_mut_ptr(), &mut value)
        };
        match read(r) {
            Reading::Ok => {}
            Reading::False | Reading::NotImplemented => return Ok(None),
            _ => return Err(refusal(op, r, "the controller refused to read the text")),
        }
        Normalized::new(value).map(Some).ok_or_else(|| {
            Error::malformed(
                op,
                "the controller's value is outside 0..=1 or not a number",
            )
        })
    }

    /// The plain value (the plugin's own unit) of a normalized one (`normalizedParamToPlain`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an id VST 3 reserves; [`ErrorKind::Malformed`] when the answer is not
    /// finite.
    pub fn plain(&self, id: ParamId, value: Normalized) -> Result<f64, Error> {
        let op = Operation::ParamsConvert;
        let id = self.id(op, id)?;
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let plain = unsafe { self.controller.normalizedParamToPlain(id, value.get()) };
        if plain.is_finite() {
            Ok(plain)
        } else {
            Err(Error::malformed(
                op,
                "the controller's plain value is not finite",
            ))
        }
    }

    /// The normalized value of a plain one (`plainParamToNormalized`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an id VST 3 reserves or a `plain` that is not finite;
    /// [`ErrorKind::Malformed`] when the answer is outside `0..=1` or NaN.
    pub fn normalized(&self, id: ParamId, plain: f64) -> Result<Normalized, Error> {
        let op = Operation::ParamsConvert;
        let id = self.id(op, id)?;
        if !plain.is_finite() {
            return Err(Error::new(
                op,
                ErrorKind::InvalidInput,
                "the plain value is not finite",
            ));
        }
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let value = unsafe { self.controller.plainParamToNormalized(id, plain) };
        Normalized::new(value).ok_or_else(|| {
            Error::malformed(
                op,
                "the controller's normalized value is outside 0..=1 or not a number",
            )
        })
    }

    fn controller2(&self) -> Option<ComPtr<IEditController2>> {
        self.controller.cast::<IEditController2>()
    }

    /// Tells the controller how knobs respond (`IEditController2::setKnobMode`); `false` when the plugin does
    /// not support it (it has no `IEditController2`, or answers anything but `kResultOk`).
    pub fn set_knob_mode(&mut self, mode: KnobMode) -> bool {
        let Some(c) = self.controller2() else {
            return false;
        };
        // SAFETY: `[UI-thread]`, on the main thread.
        read(unsafe { c.setKnobMode(mode.raw()) }) == Reading::Ok
    }

    /// Whether the plugin has a help page (`openHelp(onlyCheck = true)`).
    #[must_use]
    pub fn can_open_help(&self) -> bool {
        self.help_call(true)
    }

    /// Opens the plugin's help page (`openHelp(false)`); `false` when it has none.
    pub fn open_help(&mut self) -> bool {
        self.help_call(false)
    }

    fn help_call(&self, only_check: bool) -> bool {
        let Some(c) = self.controller2() else {
            return false;
        };
        // SAFETY: `[UI-thread]`, on the main thread.
        read(unsafe { c.openHelp(u8::from(only_check)) }) == Reading::Ok
    }

    /// Whether the plugin has an about box (`openAboutBox(onlyCheck = true)`).
    #[must_use]
    pub fn can_open_about(&self) -> bool {
        self.about_call(true)
    }

    /// Opens the plugin's about box (`openAboutBox(false)`); `false` when it has none.
    pub fn open_about(&mut self) -> bool {
        self.about_call(false)
    }

    fn about_call(&self, only_check: bool) -> bool {
        let Some(c) = self.controller2() else {
            return false;
        };
        // SAFETY: `[UI-thread]`, on the main thread.
        read(unsafe { c.openAboutBox(u8::from(only_check)) }) == Reading::Ok
    }

    /// The parameter `id` as the host edits it from outside: not automatable, not read-only, not hidden.
    /// `ending` skips the flag check: an edit the plugin let begin is ended even if its flags changed since.
    fn host_edit_target(&self, id: ParamId, ending: bool) -> Result<u32, Error> {
        let op = Operation::ParamsEdit;
        let raw = self.id(op, id)?;
        if ending {
            return Ok(raw);
        }
        let Some(info) = self.info(id)? else {
            return Err(Error::new(
                op,
                ErrorKind::NotFound,
                "the controller has no such parameter",
            ));
        };
        if info.flags.intersects(
            ParameterFlags::CAN_AUTOMATE | ParameterFlags::IS_READ_ONLY | ParameterFlags::IS_HIDDEN,
        ) {
            return Err(Error::new(
                op,
                ErrorKind::InvalidInput,
                "the host brackets only the edits of a parameter that is not automatable, read-only or hidden",
            ));
        }
        Ok(raw)
    }

    fn host_editing(&self) -> Result<ComPtr<IEditControllerHostEditing>, Error> {
        self.controller
            .cast::<IEditControllerHostEditing>()
            .ok_or_else(|| {
                Error::new(
                    Operation::ParamsEdit,
                    ErrorKind::Unsupported,
                    "the controller has no IEditControllerHostEditing",
                )
            })
    }

    /// Starts an edit of the parameter by the host (`beginEditFromHost`): call it before a sequence of
    /// [`set_value`](Self::set_value) and [`end_edit`](Self::end_edit) after it. The header's rule holds: only
    /// for a parameter that is not automatable, not read-only and not hidden.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for an id the controller does not have; [`ErrorKind::InvalidInput`] for an id
    /// VST 3 reserves or a parameter the host does not bracket (the plugin is not called);
    /// [`ErrorKind::Malformed`] when the scan for the id meets a bad count or record (as [`info`](Self::info));
    /// [`ErrorKind::Unsupported`] when the controller has no `IEditControllerHostEditing`;
    /// [`ErrorKind::Refused`] when it does not answer `kResultOk`.
    pub fn begin_edit(&mut self, id: ParamId) -> Result<(), Error> {
        let target = self.host_edit_target(id, false)?;
        let editing = self.host_editing()?;
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { editing.beginEditFromHost(target) };
        only_ok(
            Operation::ParamsEdit,
            r,
            "the controller refused to begin the edit",
        )
    }

    /// Ends an edit of the parameter by the host (`endEditFromHost`). It does not check the parameter's flags
    /// again: an edit that began is ended, even if the plugin changed the parameter's flags in between.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an id VST 3 reserves; [`ErrorKind::Unsupported`] when the controller has
    /// no `IEditControllerHostEditing`; [`ErrorKind::Refused`] when it does not answer `kResultOk`.
    pub fn end_edit(&mut self, id: ParamId) -> Result<(), Error> {
        let target = self.host_edit_target(id, true)?;
        let editing = self.host_editing()?;
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { editing.endEditFromHost(target) };
        only_ok(
            Operation::ParamsEdit,
            r,
            "the controller refused to end the edit",
        )
    }
}

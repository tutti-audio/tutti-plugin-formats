use std::fmt;
use std::marker::PhantomData;
use std::ops::RangeInclusive;

use bitflags::bitflags;
use tutti_param::ParamId;
use tutti_units::Normalized;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IEditController, IEditController2, IEditController2Trait, IEditControllerHostEditing,
    IEditControllerHostEditingTrait, IEditControllerTrait, ParameterInfo as RawInfo, String128,
};

use crate::error::{Call, Error, ErrorKind};
use crate::ext::walk::{Reader, Source, walk_type};
use crate::id::{MAX_PARAM_ID, UnitId, param_id};
use crate::plugin::{MAX_PARAMS, Main, Parts};
use crate::text;
use crate::tresult::{Reading, only_ok, read, refusal};

bitflags! {
    /// What the user and the app may do with a parameter (`ParameterInfo::ParameterFlags`).
    ///
    /// Bits the header leaves undefined are kept.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ParamFlags;
    ///
    /// let bypass = ParamFlags::CAN_AUTOMATE | ParamFlags::IS_BYPASS;
    /// assert!(bypass.contains(ParamFlags::CAN_AUTOMATE));
    /// assert!(!bypass.contains(ParamFlags::IS_READ_ONLY));
    /// ```
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ParamFlags: u32 {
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

/// How a knob of the plugin's window follows the mouse (`IEditController2::KnobModes`).
///
/// Tell the plugin with [`PluginParams::set_knob_mode`].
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

/// The description of one parameter of a plugin (`ParameterInfo`).
///
/// A parameter is one setting of the sound, such as a knob or a switch. [`PluginParams`] lists
/// them.
///
/// The `id` names the parameter in every call. The value itself is not here: ask
/// [`PluginParams::value`].
///
/// # Examples
///
/// A switch is a parameter with one step:
///
/// ```
/// use tutti_vst3::ParamInfo;
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_units::Normalized;
///
/// let bypass = ParamInfo::new(ParamId::new(1), "Bypass", Normalized::MIN).with_step_count(1);
/// assert_eq!(bypass.to_string(), "Bypass (id 1)");
/// assert_eq!(bypass.step(Normalized::MAX), 1);
/// ```
///
/// # What is checked
///
/// The binding refuses a record that the SDK's validator
/// (`testsuite/general/scanparameters.cpp`) rejects and a host needs to read:
///
/// - an id a plugin may not use (lines 126-132), or one another parameter has (134-142);
/// - a text that is not text;
/// - a negative step count (146-152);
/// - a default that is neither a normalized value nor `-1` (194-201);
/// - an empty title (170-175: "has no title");
/// - a unit id below `-1` (205-210).
///
/// The rest of what the header says is passed on as the plugin declared it. For example, a
/// read-only parameter is not automatable, and a program change names a unit with a list.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParamInfo {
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
    /// The default, normalized; `None` when the plugin answers `-1`, which the SDK's validator
    /// accepts as "no default" (`scanparameters.cpp:194-195`).
    pub default: Option<Normalized>,
    /// The unit the parameter belongs to: `None` when the plugin gave `-1` (`kNoParentUnitId`, "no
    /// unit").
    pub unit: Option<UnitId>,
    /// The parameter's flags.
    pub flags: ParamFlags,
}

impl fmt::Display for ParamInfo {
    /// `title (id 7)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (id {})", self.title, self.id.get())
    }
}

impl ParamInfo {
    /// Creates a continuous parameter `id` called `title`, starting at `default`.
    ///
    /// It is in the root unit, with no flags, short title or units.
    ///
    /// See [`ParamInfo`] for an example.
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
            flags: ParamFlags::empty(),
        }
    }

    /// Sets the short title, for a narrow strip of a mixer ("Vol").
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ParamInfo;
    /// use tutti_vst3::tutti_param::ParamId;
    /// use tutti_vst3::tutti_units::Normalized;
    /// use tutti_vst3::{ParamFlags, UnitId};
    ///
    /// // A list of three filter types, "Off" (the plugin names no default) in unit 1.
    /// let filter = ParamInfo::new(ParamId::new(4), "Filter Type", Normalized::MIN)
    ///     .with_short_title("Filter")
    ///     .with_units("")
    ///     .with_step_count(2)
    ///     .with_unit(UnitId::new(1).unwrap())
    ///     .with_flags(ParamFlags::IS_LIST)
    ///     .without_default();
    /// assert_eq!(filter.short_title, "Filter");
    /// assert_eq!(filter.default, None);
    /// assert_eq!(filter.step(filter.step_value(2)), 2);
    /// ```
    #[must_use]
    pub fn with_short_title(mut self, short_title: impl Into<String>) -> Self {
        self.short_title = short_title.into();
        self
    }

    /// Removes the default, as for a plugin that answers `-1`.
    ///
    /// See [`with_short_title`](Self::with_short_title) for an example.
    #[must_use]
    pub fn without_default(mut self) -> Self {
        self.default = None;
        self
    }

    /// Sets the unit of the plain value, such as "dB".
    ///
    /// See [`with_short_title`](Self::with_short_title) for an example.
    #[must_use]
    pub fn with_units(mut self, units: impl Into<String>) -> Self {
        self.units = units.into();
        self
    }

    /// Sets the number of steps: 0 is continuous, 1 is a switch.
    ///
    /// See [`with_short_title`](Self::with_short_title) for an example.
    #[must_use]
    pub fn with_step_count(mut self, step_count: u32) -> Self {
        self.step_count = step_count;
        self
    }

    /// Returns the step that `value` is on, from `0` to [`step_count`](Self::step_count)
    /// (`FromNormalized`, `futils.h`).
    ///
    /// For a program change parameter ([`IS_PROGRAM_CHANGE`](ParamFlags::IS_PROGRAM_CHANGE)) this
    /// is the index of the program in the list of the parameter's unit. A continuous parameter has
    /// one step, `0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ParamInfo;
    /// use tutti_vst3::tutti_param::ParamId;
    /// use tutti_vst3::tutti_units::Normalized;
    ///
    /// // Four programs: three steps from the first to the last.
    /// let programs = ParamInfo::new(ParamId::new(1), "Program", Normalized::MIN).with_step_count(3);
    /// let third = programs.step_value(2);
    /// assert_eq!(programs.step(third), 2);
    /// assert_eq!(programs.step(Normalized::MAX), 3);
    /// ```
    #[must_use]
    pub fn step(&self, value: Normalized) -> u32 {
        // `as` rounds down and saturates; the product is not negative.
        let step = (value.get() * (f64::from(self.step_count) + 1.0)) as u32;
        step.min(self.step_count)
    }

    /// Returns the value of the step `step`, the reverse of [`step`](Self::step) (`ToNormalized`,
    /// `futils.h`).
    ///
    /// A step past [`step_count`](Self::step_count) is the last one.
    ///
    /// See [`step`](Self::step) for an example.
    #[must_use]
    pub fn step_value(&self, step: u32) -> Normalized {
        if self.step_count == 0 {
            return Normalized::MIN;
        }
        Normalized::clamped(f64::from(step) / f64::from(self.step_count))
    }

    /// Puts the parameter in the unit `unit`, a part of the plugin.
    ///
    /// See [`with_short_title`](Self::with_short_title) for an example.
    #[must_use]
    pub fn with_unit(mut self, unit: UnitId) -> Self {
        self.unit = Some(unit);
        self
    }

    /// Sets the parameter's flags.
    ///
    /// See [`with_short_title`](Self::with_short_title) for an example.
    #[must_use]
    pub fn with_flags(mut self, flags: ParamFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// The knobs, sliders and switches of a plugin.
///
/// These are its *parameters*: the settings a user turns, and that a host can record and play back.
/// Ask for them with [`Plugin::params`](crate::Plugin::params), which returns `None` for a plugin
/// with no edit controller (the half of a VST 3 plugin that knows its settings).
///
/// # Examples
///
/// Each parameter has an id, a title and a value. Change one, and read it as the plugin shows it:
///
/// ```
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_units::Normalized;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let mut params = plugin.params().ok_or("no edit controller")?;
/// let first = params.iter().next().ok_or("no parameter")??;
/// assert_eq!((first.title.as_str(), first.id), ("Gain", ParamId::new(7)));
///
/// // Values are normalized, from 0 to 1. This gain runs from 0x to 2x.
/// params.set_value(first.id, Normalized::new(0.25).ok_or("value")?)?;
/// assert_eq!(params.to_plain(first.id, params.value(first.id)?)?, 0.5);
/// assert_eq!(params.value_to_text(first.id, params.value(first.id)?)?, "0.50");
/// # Ok(())
/// # }
/// ```
///
/// A parameter that breaks a rule is an `Err` item, and the walk goes on to the next one. Skip it,
/// or report it:
///
/// ```no_run
/// use tutti_vst3::{Inactive, Plugin};
///
/// fn titles(plugin: &mut Plugin<Inactive>) -> Vec<String> {
///     let Some(params) = plugin.params() else { return Vec::new() };
///     let mut titles = Vec::new();
///     for item in params.iter() {
///         match item {
///             Ok(info) => titles.push(info.title),
///             Err(error) => eprintln!("a parameter is skipped: {error}"),
///         }
///     }
///     titles
/// }
/// ```
///
/// # Values
///
/// A value is *normalized* on the way in and out: a number from 0 to 1
/// ([`Normalized`]). The *plain* value is in the plugin's own unit, such
/// as decibels or hertz. The controller converts between the two, and to and from text.
///
/// A value the plugin hands out is checked and never clamped. One outside its range, or a text that
/// is not text, is [`ErrorKind::Malformed`]. An argument of yours that is out of range is
/// [`ErrorKind::InvalidInput`], and the plugin is not called.
///
/// # Following the plugin's window
///
/// The user can also turn a knob in the plugin's own window. Read what they did with
/// [`Plugin::host_events`](crate::Plugin::host_events) (where a gesture begins and ends), then
/// [`Plugin::take_edits`](crate::Plugin::take_edits) (the latest value of each parameter).
///
/// The plugin tells the host what the user does in its window as gestures: `beginEdit`, any number
/// of `performEdit`, and `endEdit`. They reach the component handler of your [`Host`](crate::Host),
/// and the binding records them. Read [`HostEvent::BeginEdit`](crate::HostEvent::BeginEdit) and
/// [`HostEvent::EndEdit`](crate::HostEvent::EndEdit) first, then the values.
///
/// The other way round, `setParamNormalized` is "never passed back to the host" by the controller
/// (`ivsteditcontroller.h`). So a `performEdit` that arrives while your own
/// [`set_value`](Self::set_value) is running is dropped, and counted.
///
/// When the host edits a parameter that is not automatable, not read-only and not hidden, it puts
/// [`begin_edit`](Self::begin_edit) before its values and [`end_edit`](Self::end_edit) after them.
///
/// # Errors
///
/// Where a method says [`ErrorKind::Refused`] for any answer but `kResultOk`, the kind follows the
/// answer, and the `tresult` stays on the error:
///
/// - `kResultFalse`, `kInvalidArgument` and `kInternalError` are [`ErrorKind::Refused`];
/// - `kNoInterface` and `kNotImplemented` are [`ErrorKind::Unsupported`];
/// - `kNotInitialized` is [`ErrorKind::WrongState`];
/// - `kOutOfMemory` is [`ErrorKind::OutOfMemory`];
/// - a code no header defines is [`ErrorKind::Malformed`].
///
/// A failed call says one of "read a parameter", "read a parameter's value", "set a parameter's
/// value", "show a parameter's value as text", "read a parameter's value from text", "convert a
/// parameter's value" or "edit a parameter from the host".
///
/// # Specification
///
/// `IEditController`, `IEditController2` and `IEditControllerHostEditing` (`ivsteditcontroller.h`).
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`. Every state of the plugin
/// offers it.
pub struct PluginParams<'a, C> {
    parts: Parts<'a>,
    controller: &'a ComPtr<IEditController>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginParams<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginParams")
            .field("plugin", &self.parts.host_state.id)
            .finish_non_exhaustive()
    }
}

walk_type! {
    /// The parameters of a [`PluginParams`] view: see [`PluginParams::iter`].
    ParamInfos over PluginParams with Vec<u32> => ParamInfo
}

impl<'v, 'a, C: Main> IntoIterator for &'v PluginParams<'a, C> {
    type Item = Result<ParamInfo, Error>;
    type IntoIter = ParamInfos<'v, 'a, C>;

    fn into_iter(self) -> ParamInfos<'v, 'a, C> {
        self.iter()
    }
}

/// The ids already listed, to refuse a second parameter with one.
impl<C: Main> Source for Reader<'_, PluginParams<'_, C>, Vec<u32>> {
    type Item = ParamInfo;

    fn read(&mut self, index: usize) -> Result<ParamInfo, Error> {
        let raw = self.view.read(index)?;
        if self.state.contains(&raw.id) {
            return Err(Error::malformed(
                Call::ParamsInfo,
                "two parameters have the same id (scanparameters.cpp:134-142)",
            ));
        }
        self.state.push(raw.id);
        decode(raw)
    }
}

/// The text of a `String128` field, or the parameter's malformation.
fn field(units: &[u16], reason: &'static str) -> Result<String, Error> {
    text::utf16(units).ok_or_else(|| Error::malformed(Call::ParamsInfo, reason))
}

/// A raw record, checked.
fn decode(raw: RawInfo) -> Result<ParamInfo, Error> {
    let malformed = |reason| Error::malformed(Call::ParamsInfo, reason);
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
    Ok(ParamInfo {
        id,
        title,
        short_title: field(&raw.shortTitle, "a parameter's short title is not text")?,
        units: field(&raw.units, "a parameter's units are not text")?,
        step_count,
        default,
        unit: UnitId::new(raw.unitId),
        flags: ParamFlags::from_bits_retain(raw.flags as u32),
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
    fn id(operation: Call, id: ParamId) -> Result<u32, Error> {
        if id.get() > MAX_PARAM_ID {
            return Err(Error::new(
                operation,
                ErrorKind::InvalidInput,
                "the parameter id is above 0x7FFFFFFF, which VST 3 reserves for the host",
            ));
        }
        Ok(id.get())
    }

    /// `getParameterCount`, checked wherever it is read: the controller may answer another count
    /// than it did at creation, and a hostile one anything.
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
            .map_err(|reason| Error::malformed(Call::ParamsInfo, reason))
    }

    /// The raw record at `index`, as the plugin wrote it.
    fn read(&self, index: usize) -> Result<RawInfo, Error> {
        let index = i32::try_from(index).map_err(|_| {
            Error::new(
                Call::ParamsInfo,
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
                Call::ParamsInfo,
                "the controller has no parameter for an index below its count",
            )
            .with_tresult(r));
        }
        Ok(raw)
    }

    /// Returns an iterator over the parameters, in the plugin's order.
    ///
    /// The count (`getParameterCount`) is read once. The iterator knows its length, is fused and
    /// clones, and each item is an owned copy. A parameter that breaks a rule is an `Err` item and
    /// the walk goes on. A count that is negative or above 1,048,576 (2^20) is one `Err` item and
    /// the end of the walk.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error ("read a parameter") when:
    ///
    /// - the controller does not describe an index below its count;
    /// - the id is above `0x7FFFFFFF`, or an earlier parameter has it;
    /// - a text is not text;
    /// - the step count is negative;
    /// - the default is neither a normalized value nor `-1`;
    /// - the unit id is below `-1`.
    ///
    /// See [`PluginParams`] for an example.
    #[must_use]
    pub fn iter(&self) -> ParamInfos<'_, 'a, C> {
        ParamInfos::new(Call::ParamsInfo, self.count(), self, Vec::new())
    }

    /// Returns the description of the parameter `id`.
    ///
    /// It scans the controller's list, since a parameter is known by its id and not by its place.
    /// The first record with `id` is checked as [`iter`](Self::iter) checks it. The others are
    /// skipped unchecked.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`]: the controller has no parameter with `id`.
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id` ("read a parameter").
    /// - [`ErrorKind::Malformed`]: the count is negative or above 1,048,576 (2^20), or the record
    ///   with `id` breaks a rule of [`iter`](Self::iter).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ErrorKind;
    /// use tutti_vst3::tutti_param::ParamId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let params = plugin.params().ok_or("no edit controller")?;
    /// assert_eq!(params.info(ParamId::new(7))?.title, "Gain");
    ///
    /// let missing = params.info(ParamId::new(1000)).unwrap_err();
    /// assert_eq!(missing.kind(), ErrorKind::NotFound);
    /// # Ok(())
    /// # }
    /// ```
    pub fn info(&self, id: ParamId) -> Result<ParamInfo, Error> {
        let wanted = Self::id(Call::ParamsInfo, id)?;
        for index in 0..self.checked_count()? {
            if let Ok(raw) = self.read(index)
                && raw.id == wanted
            {
                return decode(raw);
            }
        }
        Err(Error::new(
            Call::ParamsInfo,
            ErrorKind::NotFound,
            "the controller has no parameter with this id",
        ))
    }

    /// Returns the parameter's current value, from 0 to 1 (`getParamNormalized`).
    ///
    /// The header gives no answer for an id the controller does not have (the SDK's answers `0`).
    /// Use [`info`](Self::info) to know that the id exists.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id`.
    /// - [`ErrorKind::Malformed`]: the answer is outside `0..=1` or NaN. Nothing is clamped. The
    ///   [source](std::error::Error::source) is the [`OutOfRange`](tutti_units::OutOfRange) with
    ///   the number.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::tutti_param::ParamId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let params = plugin.params().ok_or("no edit controller")?;
    /// let gain = ParamId::new(7);
    /// assert_eq!(params.value(gain)?.get(), 0.5);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// An app that would take the nearest value in range from a plugin that answers one past it:
    ///
    /// ```no_run
    /// use std::error::Error as _;
    ///
    /// use tutti_param::ParamId;
    /// use tutti_units::{Normalized, OutOfRange};
    /// use tutti_vst3::{Inactive, Plugin};
    ///
    /// fn nearest(plugin: &mut Plugin<Inactive>, id: ParamId) -> Result<Normalized, tutti_vst3::Error> {
    ///     let params = plugin.params().expect("the plugin has an edit controller");
    ///     params.value(id).or_else(|error| {
    ///         let refused = error.source().and_then(|e| e.downcast_ref::<OutOfRange<Normalized>>());
    ///         refused.map(|e| Normalized::clamped(e.0)).ok_or(error)
    ///     })
    /// }
    /// ```
    pub fn value(&self, id: ParamId) -> Result<Normalized, Error> {
        let op = Call::ParamsValue;
        let id = Self::id(op, id)?;
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let value = unsafe { self.controller.getParamNormalized(id) };
        Normalized::try_from(value).map_err(|refused| {
            Error::with_source(
                op,
                ErrorKind::Malformed,
                "the parameter's value is outside 0..=1 or not a number",
                refused,
            )
        })
    }

    /// Sets the parameter's value, from 0 to 1 (`setParamNormalized`).
    ///
    /// This moves the knob in the plugin's window. To change the sound of a running plugin, also
    /// send the change with the next block of audio ([`ParamQueue`](crate::ParamQueue)).
    ///
    /// For a parameter that is not automatable, call [`begin_edit`](Self::begin_edit) before a run
    /// of values and [`end_edit`](Self::end_edit) after it.
    ///
    /// # The plugin's echo
    ///
    /// The controller must not report the change back to the host. A `performEdit` of this
    /// parameter during the call is therefore dropped, and counted in
    /// [`Counts::edits_lost`](crate::Counts::edits_lost). A `performEdit` of another parameter,
    /// which the controller moved as a result, is recorded as an edit.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id`.
    /// - [`ErrorKind::Refused`]: the controller did not answer `kResultOk` (an id it does not have
    ///   is `kInvalidArgument`). The kind follows the answer, as the [crate docs](crate#errors)
    ///   say.
    ///
    /// Every error is "set a parameter's value".
    ///
    /// See [`PluginParams`] for an example.
    pub fn set_value(&mut self, id: ParamId, value: Normalized) -> Result<(), Error> {
        let op = Call::ParamsSetValue;
        let id = Self::id(op, id)?;
        // A `performEdit` during the call is the controller echoing it. A cell that cannot be reached
        // (a role held on this thread) leaves the flag as it was.
        let was = self
            .parts
            .edits
            .with(self.parts.host_state, |s| s.setting.replace(Some(id)));
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { self.controller.setParamNormalized(id, value.get()) };
        if let Some(was) = was {
            let _ = self
                .parts
                .edits
                .with(self.parts.host_state, |s| s.setting.set(was));
        }
        only_ok(op, r, "the controller refused the value")
    }

    /// Returns `value` as the text the plugin shows for the parameter (`getParamStringByValue`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id`.
    /// - [`ErrorKind::Refused`]: any answer but `kResultOk` (`kResultFalse`: the controller has no
    ///   text for the value).
    /// - [`ErrorKind::Malformed`]: the text is not text.
    ///
    /// See [`PluginParams`] for an example.
    pub fn value_to_text(&self, id: ParamId, value: Normalized) -> Result<String, Error> {
        let op = Call::ParamsValueToText;
        let id = Self::id(op, id)?;
        let mut units: String128 = [0; 128];
        // SAFETY: `[UI-thread & Connected]`; `units` is the plugin's out-parameter.
        let r = unsafe {
            self.controller
                .getParamStringByValue(id, value.get(), &mut units)
        };
        match read(r) {
            Reading::Ok => {}
            _ => return Err(refusal(op, r, "the controller refused to show the value")),
        }
        text::utf16(&units).ok_or_else(|| Error::malformed(op, "the controller's text is not text"))
    }

    /// Returns the value that `text` stands for, as the plugin reads it (`getParamValueByString`).
    ///
    /// Use it for a number the user types into a box.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`], without calling the plugin: VST 3 reserves `id`, or `text`
    ///   has a NUL.
    /// - [`ErrorKind::Refused`], without calling the plugin: `text` is more than 127 UTF-16 units.
    ///   That is the size of a `String128`, which a controller may copy it into, and no parameter's
    ///   text is longer.
    /// - [`ErrorKind::Refused`]: any answer but `kResultOk` (`kResultFalse`: the controller cannot
    ///   read the text).
    /// - [`ErrorKind::Malformed`]: the value is outside `0..=1` or NaN.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ErrorKind;
    /// use tutti_vst3::tutti_param::ParamId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let params = plugin.params().ok_or("no edit controller")?;
    /// let gain = ParamId::new(7);
    /// // "0.50" times is a quarter of the way from 0x to 2x.
    /// assert_eq!(params.text_to_value(gain, "0.50")?.get(), 0.25);
    /// assert_eq!(params.text_to_value(gain, "loud").unwrap_err().kind(), ErrorKind::Refused);
    /// # Ok(())
    /// # }
    /// ```
    pub fn text_to_value(&self, id: ParamId, text: &str) -> Result<Normalized, Error> {
        let op = Call::ParamsTextToValue;
        let id = Self::id(op, id)?;
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if units.contains(&0) {
            return Err(Error::new(
                op,
                ErrorKind::InvalidInput,
                "the text holds a NUL",
            ));
        }
        if units.len() > 127 {
            return Err(Error::new(
                op,
                ErrorKind::Refused,
                "the text is longer than a String128 holds, so the controller cannot read it",
            ));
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
            _ => return Err(refusal(op, r, "the controller refused to read the text")),
        }
        Normalized::new(value).ok_or_else(|| {
            Error::malformed(
                op,
                "the controller's value is outside 0..=1 or not a number",
            )
        })
    }

    /// Returns the plain value, in the plugin's own unit, of a value from 0 to 1
    /// (`normalizedParamToPlain`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id`.
    /// - [`ErrorKind::Malformed`]: the answer is not finite.
    ///
    /// See [`PluginParams`] for an example.
    pub fn to_plain(&self, id: ParamId, value: Normalized) -> Result<f64, Error> {
        let op = Call::ParamsConvert;
        let id = Self::id(op, id)?;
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

    /// Returns the lowest and highest plain value of the parameter.
    ///
    /// These are the plugin's conversions of 0 and 1 ([`to_plain`](Self::to_plain)), the lesser
    /// first. A parameter whose plain value falls as its value rises has its ends in order too, so
    /// the range does not tell you the direction.
    ///
    /// # Errors
    ///
    /// As [`to_plain`](Self::to_plain): [`ErrorKind::InvalidInput`] for an id VST 3 reserves, and
    /// [`ErrorKind::Malformed`] when an end is not finite.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::tutti_param::ParamId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let params = plugin.params().ok_or("no edit controller")?;
    /// assert_eq!(params.plain_range(ParamId::new(7))?, 0.0..=2.0);
    /// // And back: 1x is half way.
    /// assert_eq!(params.to_normalized(ParamId::new(7), 1.0)?.get(), 0.5);
    /// # Ok(())
    /// # }
    /// ```
    pub fn plain_range(&self, id: ParamId) -> Result<RangeInclusive<f64>, Error> {
        let at_min = self.to_plain(id, Normalized::MIN)?;
        let at_max = self.to_plain(id, Normalized::MAX)?;
        Ok(at_min.min(at_max)..=at_min.max(at_max))
    }

    /// Returns the value from 0 to 1 of a plain one (`plainParamToNormalized`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id`, or `plain` is not finite.
    /// - [`ErrorKind::Malformed`]: the answer is outside `0..=1` or NaN.
    ///
    /// See [`plain_range`](Self::plain_range) for an example.
    pub fn to_normalized(&self, id: ParamId, plain: f64) -> Result<Normalized, Error> {
        let op = Call::ParamsConvert;
        let id = Self::id(op, id)?;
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

    fn controller2(&self, op: Call) -> Result<ComPtr<IEditController2>, Error> {
        self.controller.cast::<IEditController2>().ok_or_else(|| {
            Error::new(
                op,
                ErrorKind::Unsupported,
                "the controller has no IEditController2",
            )
        })
    }

    /// Tells the plugin how knobs in its window should follow the mouse
    /// (`IEditController2::setKnobMode`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Unsupported`]: the plugin has no `IEditController2`.
    /// - Any answer but `kResultOk` is the kind its `tresult` names ([`ErrorKind::Refused`] for
    ///   `kResultFalse`).
    ///
    /// Every error is "set the knob mode".
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ErrorKind, KnobMode};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut params = plugin.params().ok_or("no edit controller")?;
    /// // This plugin's controller has no `IEditController2`, so there is nothing to tell.
    /// assert!(!params.can_open_help());
    /// let answer = params.set_knob_mode(KnobMode::Linear);
    /// assert_eq!(answer.unwrap_err().kind(), ErrorKind::Unsupported);
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_knob_mode(&mut self, mode: KnobMode) -> Result<(), Error> {
        let op = Call::ParamsKnobMode;
        let c = self.controller2(op)?;
        // SAFETY: `[UI-thread]`, on the main thread.
        let r = unsafe { c.setKnobMode(mode.raw()) };
        only_ok(op, r, "the controller refused the knob mode")
    }

    /// Returns whether the plugin has a help page (`openHelp(onlyCheck = true)`).
    #[must_use]
    pub fn can_open_help(&self) -> bool {
        self.help_call(true).is_ok()
    }

    /// Opens the plugin's help page (`openHelp(false)`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Unsupported`]: the plugin has no `IEditController2`.
    /// - Any answer but `kResultOk` is the kind its `tresult` names ([`ErrorKind::Refused`] for
    ///   `kResultFalse`: no help page).
    ///
    /// Every error is "open the plugin's help page".
    pub fn open_help(&mut self) -> Result<(), Error> {
        self.help_call(false)
    }

    fn help_call(&self, only_check: bool) -> Result<(), Error> {
        let op = Call::ParamsOpenHelp;
        let c = self.controller2(op)?;
        // SAFETY: `[UI-thread]`, on the main thread.
        let r = unsafe { c.openHelp(u8::from(only_check)) };
        only_ok(op, r, "the controller has no help page")
    }

    /// Returns whether the plugin has an about box (`openAboutBox(onlyCheck = true)`).
    #[must_use]
    pub fn can_open_about(&self) -> bool {
        self.about_call(true).is_ok()
    }

    /// Opens the plugin's about box (`openAboutBox(false)`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Unsupported`]: the plugin has no `IEditController2`.
    /// - Any answer but `kResultOk` is the kind its `tresult` names ([`ErrorKind::Refused`] for
    ///   `kResultFalse`: no about box).
    ///
    /// Every error is "open the plugin's about box".
    pub fn open_about(&mut self) -> Result<(), Error> {
        self.about_call(false)
    }

    fn about_call(&self, only_check: bool) -> Result<(), Error> {
        let op = Call::ParamsOpenAbout;
        let c = self.controller2(op)?;
        // SAFETY: `[UI-thread]`, on the main thread.
        let r = unsafe { c.openAboutBox(u8::from(only_check)) };
        only_ok(op, r, "the controller has no about box")
    }

    /// The parameter `id` as the host edits it from outside: not automatable, not read-only, not
    /// hidden. `ending` skips the flag check: an edit the plugin let begin is ended even if its
    /// flags changed since.
    fn host_edit_target(&self, id: ParamId, ending: bool) -> Result<u32, Error> {
        let op = Call::ParamsEdit;
        let raw = Self::id(op, id)?;
        if ending {
            return Ok(raw);
        }
        let info = self.info(id).map_err(|error| match error.kind() {
            ErrorKind::NotFound => Error::new(
                op,
                ErrorKind::NotFound,
                "the controller has no such parameter",
            ),
            _ => error,
        })?;
        if info
            .flags
            .intersects(ParamFlags::CAN_AUTOMATE | ParamFlags::IS_READ_ONLY | ParamFlags::IS_HIDDEN)
        {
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
                    Call::ParamsEdit,
                    ErrorKind::Unsupported,
                    "the controller has no IEditControllerHostEditing",
                )
            })
    }

    /// Tells the plugin that the host starts to edit a parameter (`beginEditFromHost`).
    ///
    /// Call it before a run of [`set_value`](Self::set_value), and [`end_edit`](Self::end_edit)
    /// after it. The header allows it only for a parameter that is not automatable, not read-only
    /// and not hidden.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`]: the controller has no parameter `id`.
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id`, or the parameter is one the host does
    ///   not bracket this way. The plugin is not called.
    /// - [`ErrorKind::Malformed`]: the scan for `id` meets a bad count or record, as
    ///   [`info`](Self::info) does.
    /// - [`ErrorKind::Unsupported`]: the controller has no `IEditControllerHostEditing`.
    /// - [`ErrorKind::Refused`]: the controller did not answer `kResultOk`.
    ///
    /// # Examples
    ///
    /// "Mode" of the test plugin is a list that cannot be automated; "Gain" can:
    ///
    /// ```
    /// use tutti_vst3::ErrorKind;
    /// use tutti_vst3::tutti_param::ParamId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_exts")? };
    /// # set(tutti_vst3_test_plugin::ext::CONNECTION_POINT | tutti_vst3_test_plugin::ext::HOST_EDITING);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut params = plugin.params().ok_or("no edit controller")?;
    /// let mode = ParamId::new(13);
    /// params.begin_edit(mode)?;
    /// params.set_value(mode, params.info(mode)?.step_value(2))?;
    /// params.end_edit(mode)?;
    /// assert_eq!(params.value_to_text(mode, params.value(mode)?)?, "Mid");
    ///
    /// let gain = params.begin_edit(ParamId::new(7)).unwrap_err();
    /// assert_eq!(gain.kind(), ErrorKind::InvalidInput);
    /// # Ok(())
    /// # }
    /// ```
    pub fn begin_edit(&mut self, id: ParamId) -> Result<(), Error> {
        let target = self.host_edit_target(id, false)?;
        let editing = self.host_editing()?;
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { editing.beginEditFromHost(target) };
        only_ok(
            Call::ParamsEdit,
            r,
            "the controller refused to begin the edit",
        )
    }

    /// Tells the plugin that the host's edit of a parameter is over (`endEditFromHost`).
    ///
    /// It does not check the parameter's flags again: an edit that began is ended, even if the
    /// plugin changed the flags in between.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: VST 3 reserves `id`.
    /// - [`ErrorKind::Unsupported`]: the controller has no `IEditControllerHostEditing`.
    /// - [`ErrorKind::Refused`]: the controller did not answer `kResultOk`.
    ///
    /// See [`begin_edit`](Self::begin_edit) for an example.
    pub fn end_edit(&mut self, id: ParamId) -> Result<(), Error> {
        let target = self.host_edit_target(id, true)?;
        let editing = self.host_editing()?;
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { editing.endEditFromHost(target) };
        only_ok(
            Call::ParamsEdit,
            r,
            "the controller refused to end the edit",
        )
    }
}

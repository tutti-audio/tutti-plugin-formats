use std::collections::HashSet;
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use bitflags::bitflags;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_param::ParamId;
use tutti_units::Normalized;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::NoteExpressionTypeInfo_::NoteExpressionTypeFlags_::kAssociatedParameterIDValid;
use tutti_vst3_sys::Steinberg::Vst::{
    IKeyswitchController, IKeyswitchControllerTrait, INoteExpressionController,
    INoteExpressionControllerTrait, INoteExpressionPhysicalUIMapping,
    INoteExpressionPhysicalUIMappingTrait, KeyswitchInfo as RawKeyswitch,
    NoteExpressionTypeInfo as RawInfo, PhysicalUIMap, PhysicalUIMapList, String128,
};

use crate::error::{Call, Error, ErrorKind};
use crate::events::{BusChannel, NoteExpressionTypeId};
use crate::ext::walk::{MAX_ITEMS, Reader, Source, channel_raw, checked_count, walk_type};
use crate::id::{UnitId, param_id};
use crate::plugin::bus_index;
use crate::plugin::{Main, Parts};
use crate::text::field;
use crate::tresult::{Reading, read, refusal};

bitflags! {
    /// How an expression's value acts (`NoteExpressionTypeInfo::NoteExpressionTypeFlags`).
    ///
    /// The header's `kAssociatedParameterIDValid` is not here: it is
    /// [`NoteExpressionInfo::associated_param`] being `Some`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::NoteExpressionFlags;
    ///
    /// // Such as a pitch bend: it goes both ways from the middle.
    /// let bend = NoteExpressionFlags::IS_BIPOLAR | NoteExpressionFlags::IS_ABSOLUTE;
    /// assert!(bend.contains(NoteExpressionFlags::IS_BIPOLAR));
    /// ```
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct NoteExpressionFlags: u32 {
        /// The value is centered, else it is unipolar (`kIsBipolar`).
        const IS_BIPOLAR = 1;
        /// The expression happens once per note, at its start (`kIsOneShot`).
        const IS_ONE_SHOT = 1 << 1;
        /// The expression sets the value, it is not an offset (`kIsAbsolute`).
        const IS_ABSOLUTE = 1 << 2;
    }
}

/// The range and starting value of an expression (`NoteExpressionValueDescription`).
///
/// # Examples
///
/// ```
/// use tutti_vst3::ValueDescription;
/// use tutti_vst3::tutti_units::Normalized;
///
/// // An on/off switch per note, off at the start.
/// let toggle = ValueDescription::new(Normalized::MIN, Normalized::MIN, Normalized::MAX)
///     .with_step_count(1);
/// assert_eq!(toggle.step_count, 1);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ValueDescription {
    /// The value an expression starts at.
    pub default: Normalized,
    /// The least value.
    pub minimum: Normalized,
    /// The greatest value.
    pub maximum: Normalized,
    /// 0 continuous, 1 a toggle, else the number of steps.
    pub step_count: u32,
}

impl ValueDescription {
    /// Creates a continuous range from `minimum` to `maximum` that starts at `default`.
    ///
    /// See [`ValueDescription`] for an example.
    #[must_use]
    pub const fn new(default: Normalized, minimum: Normalized, maximum: Normalized) -> Self {
        Self {
            default,
            minimum,
            maximum,
            step_count: 0,
        }
    }

    /// Sets the number of steps: 0 is continuous, 1 is a switch.
    ///
    /// See [`ValueDescription`] for an example.
    #[must_use]
    pub const fn with_step_count(mut self, step_count: u32) -> Self {
        self.step_count = step_count;
        self
    }
}

/// The description of one note expression of a plugin (`NoteExpressionTypeInfo`).
///
/// A *note expression* changes one note of a chord on its own, such as its volume or pitch.
/// [`PluginNoteExpressions::list`] gives them.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{NoteExpressionFlags, NoteExpressionInfo, NoteExpressionTypeId, UnitId};
/// use tutti_vst3::tutti_param::ParamId;
///
/// let id = NoteExpressionTypeId::new(100_001).unwrap();
/// let bright = NoteExpressionInfo::new(id, "Brightness")
///     .with_short_title("Bright")
///     .with_units("%")
///     .with_unit(UnitId::ROOT)
///     .with_associated_param(ParamId::new(7))
///     .with_flags(NoteExpressionFlags::IS_BIPOLAR);
/// assert_eq!(bright.value.default.get(), 0.5);
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteExpressionInfo {
    /// The expression's id: one per channel.
    pub type_id: NoteExpressionTypeId,
    /// The title ("Volume").
    pub title: String,
    /// The short title ("Vol").
    pub short_title: String,
    /// The unit of the value ("dB").
    pub units: String,
    /// The unit it is sorted under; `None` for no unit (`-1`).
    pub unit: Option<UnitId>,
    /// What its values are.
    pub value: ValueDescription,
    /// The parameter it is mirrored by, so that a global automation and the expression are one
    /// thing.
    pub associated_param: Option<ParamId>,
    /// What it is.
    pub flags: NoteExpressionFlags,
}

impl NoteExpressionInfo {
    /// Creates an expression `type_id` called `title`.
    ///
    /// Its value is continuous from 0 to 1 and starts at 0.5. It has no unit and no flags.
    ///
    /// See [`NoteExpressionInfo`] for an example.
    #[must_use]
    pub fn new(type_id: NoteExpressionTypeId, title: impl Into<String>) -> Self {
        Self {
            type_id,
            title: title.into(),
            short_title: String::new(),
            units: String::new(),
            unit: None,
            value: ValueDescription::new(literal(0.5), literal(0.0), literal(1.0)),
            associated_param: None,
            flags: NoteExpressionFlags::empty(),
        }
    }

    /// Sets the flags.
    ///
    /// See [`NoteExpressionInfo`] for an example.
    #[must_use]
    pub fn with_flags(mut self, flags: NoteExpressionFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Sets the short title, for a narrow strip ("Vol").
    ///
    /// See [`NoteExpressionInfo`] for an example.
    #[must_use]
    pub fn with_short_title(mut self, short_title: impl Into<String>) -> Self {
        self.short_title = short_title.into();
        self
    }

    /// Sets the unit of the value, such as "dB".
    ///
    /// See [`NoteExpressionInfo`] for an example.
    #[must_use]
    pub fn with_units(mut self, units: impl Into<String>) -> Self {
        self.units = units.into();
        self
    }

    /// Sorts the expression under the unit `unit`, a part of the plugin.
    ///
    /// See [`NoteExpressionInfo`] for an example.
    #[must_use]
    pub fn with_unit(mut self, unit: UnitId) -> Self {
        self.unit = Some(unit);
        self
    }

    /// Sets the range and starting value.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{NoteExpressionInfo, NoteExpressionTypeId, ValueDescription};
    /// use tutti_vst3::tutti_units::Normalized;
    ///
    /// let full = ValueDescription::new(Normalized::MAX, Normalized::MIN, Normalized::MAX);
    /// let id = NoteExpressionTypeId::new(0).unwrap();
    /// let volume = NoteExpressionInfo::new(id, "Volume").with_value(full);
    /// assert_eq!(volume.value.default, Normalized::MAX);
    /// ```
    #[must_use]
    pub fn with_value(mut self, value: ValueDescription) -> Self {
        self.value = value;
        self
    }

    /// Names the parameter that mirrors the expression.
    ///
    /// A host then records automation of the parameter and of the note as one thing.
    ///
    /// See [`NoteExpressionInfo`] for an example.
    #[must_use]
    pub fn with_associated_param(mut self, param: ParamId) -> Self {
        self.associated_param = Some(param);
        self
    }
}

/// When a key switch is played (`KeyswitchTypeIDs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KeyswitchType {
    /// Pressed before the note starts (`kNoteOnKeyswitchTypeID`).
    NoteOn,
    /// Pressed while the note sounds (`kOnTheFlyKeyswitchTypeID`).
    OnTheFly,
    /// Pressed before the note enters its release (`kOnReleaseKeyswitchTypeID`).
    OnRelease,
    /// A key that stays down while the notes are played (`kKeyRangeTypeID`).
    KeyRange,
}

/// The description of one key switch of a plugin (`KeyswitchInfo`).
///
/// A *key switch* is a key that does not sound, but picks how the other keys play, such as
/// "Staccato". [`PluginKeyswitches::list`] gives them.
///
/// The header's `flags` are "not yet used" and are not read.
///
/// # Examples
///
/// ```
/// use tutti_midi1::channel_voice::NoteNumber;
/// use tutti_vst3::{KeyswitchInfo, KeyswitchType, UnitId};
///
/// let low = NoteNumber::new(24).unwrap(); // C0
/// let legato = KeyswitchInfo::new(KeyswitchType::OnTheFly, "Legato", low, low)
///     .with_short_title("Leg")
///     .with_remapped(NoteNumber::new(36).unwrap())
///     .with_unit(UnitId::ROOT);
/// assert_eq!(legato.min, legato.max);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct KeyswitchInfo {
    /// When it is played.
    pub kind: KeyswitchType,
    /// The title ("Accentuation").
    pub title: String,
    /// The short title ("Acc").
    pub short_title: String,
    /// The lowest key of the switch.
    pub min: NoteNumber,
    /// The highest key of the switch.
    pub max: NoteNumber,
    /// A key the plugin offers instead, a better place on the keyboard.
    pub remapped: Option<NoteNumber>,
    /// The unit it belongs to; `None` for no unit.
    pub unit: Option<UnitId>,
}

impl KeyswitchInfo {
    /// Creates a key switch of `kind` called `title` on the keys `min` to `max`.
    ///
    /// See [`KeyswitchInfo`] for an example.
    #[must_use]
    pub fn new(
        kind: KeyswitchType,
        title: impl Into<String>,
        min: NoteNumber,
        max: NoteNumber,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            short_title: String::new(),
            min,
            max,
            remapped: None,
            unit: None,
        }
    }

    /// Sets the short title.
    ///
    /// See [`KeyswitchInfo`] for an example.
    #[must_use]
    pub fn with_short_title(mut self, short_title: impl Into<String>) -> Self {
        self.short_title = short_title.into();
        self
    }

    /// Sets the key the plugin offers instead.
    ///
    /// See [`KeyswitchInfo`] for an example.
    #[must_use]
    pub fn with_remapped(mut self, remapped: NoteNumber) -> Self {
        self.remapped = Some(remapped);
        self
    }

    /// Puts the key switch under the unit `unit`, a part of the plugin.
    ///
    /// See [`KeyswitchInfo`] for an example.
    #[must_use]
    pub fn with_unit(mut self, unit: UnitId) -> Self {
        self.unit = Some(unit);
        self
    }
}

/// A way a player's finger can move on an expressive keyboard (`PhysicalUITypeIDs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PhysicalUiType {
    /// Where the finger touches, left to right (`kPUIXMovement`).
    XMovement,
    /// Where the finger touches, near to far (`kPUIYMovement`).
    YMovement,
    /// How hard the key is pressed (`kPUIPressure`).
    Pressure,
}

impl PhysicalUiType {
    const ALL: [Self; 3] = [Self::XMovement, Self::YMovement, Self::Pressure];

    const fn raw(self) -> u32 {
        match self {
            Self::XMovement => 0,
            Self::YMovement => 1,
            Self::Pressure => 2,
        }
    }
}

/// A value of `[0, 1]` written in this file.
fn literal(x: f64) -> Normalized {
    Normalized::new(x).unwrap()
}

fn malformed(op: Call, reason: &'static str) -> Error {
    Error::malformed(op, reason)
}

fn unit_of(op: Call, raw: i32) -> Result<Option<UnitId>, Error> {
    match raw {
        -1 => Ok(None),
        n => UnitId::new(n)
            .map(Some)
            .ok_or_else(|| malformed(op, "a unit id is below -1")),
    }
}

/// `kAssociatedParameterIDValid`, which is `c_uint` on unix and `c_int` on Windows.
#[allow(clippy::unnecessary_cast, clippy::cast_sign_loss)]
const ASSOCIATED_VALID: u32 = kAssociatedParameterIDValid as u32;

fn decode_expression(raw: &RawInfo) -> Result<NoteExpressionInfo, Error> {
    let op = Call::NoteExpression;
    let type_id = NoteExpressionTypeId::new(raw.typeId)
        .ok_or_else(|| malformed(op, "a note expression has the invalid type id"))?;
    let title = field(&raw.title, op, "a note expression's title is not text")?;
    let short_title = field(
        &raw.shortTitle,
        op,
        "a note expression's short title is not text",
    )?;
    let units = field(&raw.units, op, "a note expression's units are not text")?;
    let unit = unit_of(op, raw.unitId)?;
    let value = &raw.valueDesc;
    let normalized = |v: f64| {
        Normalized::new(v)
            .ok_or_else(|| malformed(op, "a note expression's value is not in [0, 1]"))
    };
    let step_count = u32::try_from(value.stepCount)
        .map_err(|_| malformed(op, "a note expression has a negative step count"))?;
    let value = ValueDescription {
        default: normalized(value.defaultValue)?,
        minimum: normalized(value.minimum)?,
        maximum: normalized(value.maximum)?,
        step_count,
    };
    let raw_flags = raw.flags as u32;
    let associated_param = if raw_flags & ASSOCIATED_VALID != 0 {
        Some(param_id(raw.associatedParameterId).ok_or_else(|| {
            malformed(
                op,
                "a note expression's associated parameter id is above 0x7FFFFFFF",
            )
        })?)
    } else {
        None
    };
    Ok(NoteExpressionInfo {
        type_id,
        title,
        short_title,
        units,
        unit,
        value,
        associated_param,
        flags: NoteExpressionFlags::from_bits_retain(raw_flags & !(ASSOCIATED_VALID)),
    })
}

fn decode_keyswitch(raw: &RawKeyswitch) -> Result<KeyswitchInfo, Error> {
    let op = Call::Keyswitch;
    let kind = match raw.typeId {
        0 => KeyswitchType::NoteOn,
        1 => KeyswitchType::OnTheFly,
        2 => KeyswitchType::OnRelease,
        3 => KeyswitchType::KeyRange,
        _ => {
            return Err(malformed(
                op,
                "a key switch has a type the header does not define",
            ));
        }
    };
    let key = |raw: i32| {
        u8::try_from(raw)
            .ok()
            .and_then(NoteNumber::new)
            .ok_or_else(|| malformed(op, "a key switch's key is not in [0, 127]"))
    };
    let remapped = match raw.keyRemapped {
        -1 => None,
        n => Some(key(n)?),
    };
    Ok(KeyswitchInfo {
        kind,
        title: field(&raw.title, op, "a key switch's title is not text")?,
        short_title: field(
            &raw.shortTitle,
            op,
            "a key switch's short title is not text",
        )?,
        min: key(raw.keyswitchMin)?,
        max: key(raw.keyswitchMax)?,
        remapped,
        unit: unit_of(op, raw.unitId)?,
    })
}

/// The things a plugin lets each note change on its own, such as volume or brightness.
///
/// These are its *note expressions*: with them, one note of a chord can swell while the others
/// stay. Ask with [`Plugin::note_expressions`](crate::Plugin::note_expressions), which returns
/// `None` for a plugin without them. Send the values with the notes, as
/// [`NoteExpression`](crate::NoteExpression) events.
///
/// # Examples
///
/// List what a note can change on the first channel:
///
/// ```
/// use tutti_vst3::BusChannel;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::NOTE_EXPRESSION);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let expressions = plugin.note_expressions().ok_or("no note expressions")?;
/// let mut titles = Vec::new();
/// // Event input bus 0, MIDI channel 1.
/// for info in expressions.list(0, BusChannel::new(0))? {
///     titles.push(info?.title);
/// }
/// assert_eq!(titles, ["Volume", "Bright", "Toggle"]);
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// A [`NoteExpression`](crate::NoteExpression) event names the note and the
/// [`NoteExpressionTypeId`]. The plugin says, for each channel of each
/// event bus, which expressions it takes and how to show their values as text.
///
/// A bus is its index among the plugin's event buses. A channel is a [`BusChannel`], as a bus is
/// not limited to 16 channels.
///
/// When a plugin changes what a channel has (a new preset, say), it raises
/// [`RestartFlags::NOTE_EXPRESSION_CHANGED`](crate::RestartFlags::NOTE_EXPRESSION_CHANGED)
/// (`kNoteExpressionChanged`): list them again.
///
/// # Errors
///
/// A failed call says "read the note expressions". The headers ask for one expression of each type
/// a channel, a type id that is not `kInvalidTypeID`, a unit id that is `-1` (none) or a unit, and
/// values in `[0, 1]`. An item that breaks one is [`ErrorKind::Malformed`].
///
/// # Specification
///
/// `INoteExpressionController` (`ivstnoteexpression.h`). Every call is `[UI-thread & Connected]`,
/// and the view is `!Send`. Every state of the plugin offers it.
pub struct PluginNoteExpressions<'a, C> {
    controller: ComPtr<INoteExpressionController>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginNoteExpressions<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginNoteExpressions")
            .field("interface", &self.controller.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginNoteExpressions<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?.cast::<INoteExpressionController>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Returns an iterator over the expressions of the channel `channel` of the event bus `bus`.
    ///
    /// They come in the plugin's order, as owned copies. The count is read once. The iterator knows
    /// its length, is fused and clones. An item that fails is that item's `Err` and the walk goes
    /// on.
    ///
    /// # Errors
    ///
    /// The call fails with [`ErrorKind::InvalidInput`] for a `bus` or `channel` that does not fit
    /// the header's `int32` and `int16`.
    ///
    /// An item is [`ErrorKind::Malformed`] when:
    ///
    /// - the count is negative or above 1,048,576 (2^20) (one item, then the end);
    /// - the type id is invalid, or an earlier item's;
    /// - a text is not text;
    /// - the unit id is below `-1`;
    /// - a value is not in `[0, 1]`, or the step count is negative;
    /// - the associated parameter is above `0x7FFFFFFF`.
    ///
    /// It is the kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) when
    /// the plugin does not answer `kResultOk` for an index below its count.
    ///
    /// See [`PluginNoteExpressions`] for an example.
    pub fn list(&self, bus: usize, channel: BusChannel) -> Result<Expressions<'_, 'a, C>, Error> {
        let op = Call::NoteExpression;
        let (bus, channel) = (bus_index(op, bus)?, channel_raw(op, channel)?);
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let count = unsafe { self.controller.getNoteExpressionCount(bus, channel) };
        let count = checked_count(
            i64::from(count),
            MAX_ITEMS,
            "the plugin counted more note expressions than a host lists",
        );
        Ok(Expressions::new(
            op,
            count,
            self,
            (bus, channel, HashSet::new()),
        ))
    }

    /// Returns a value of the expression `id` as the plugin shows it
    /// (`getNoteExpressionStringByValue`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: `bus` or `channel` does not fit.
    /// - The kind the plugin's `tresult` names, for any other answer but `kResultOk`
    ///   ([`ErrorKind::Refused`] for `kResultFalse`, `kInvalidArgument` and `kInternalError`;
    ///   [`ErrorKind::Unsupported`] for `kNotImplemented`).
    /// - [`ErrorKind::Malformed`]: the text is not text.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{BusChannel, NoteExpressionTypeId};
    /// use tutti_vst3::tutti_units::Normalized;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::NOTE_EXPRESSION);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let expressions = plugin.note_expressions().ok_or("no note expressions")?;
    /// let volume = NoteExpressionTypeId::new(0).ok_or("id")?;
    /// let half = Normalized::new(0.5).ok_or("value")?;
    /// let text = expressions.value_to_text(0, BusChannel::new(0), volume, half)?;
    /// assert_eq!(text, "50%");
    /// let back = expressions.text_to_value(0, BusChannel::new(0), volume, &text)?;
    /// assert_eq!(back, half);
    /// # Ok(())
    /// # }
    /// ```
    pub fn value_to_text(
        &self,
        bus: usize,
        channel: BusChannel,
        id: NoteExpressionTypeId,
        value: Normalized,
    ) -> Result<String, Error> {
        let op = Call::NoteExpression;
        let (bus, channel) = (bus_index(op, bus)?, channel_raw(op, channel)?);
        let mut text: String128 = [0; 128];
        // SAFETY: `[UI-thread & Connected]`; `text` is the plugin's out-parameter.
        let r = unsafe {
            self.controller.getNoteExpressionStringByValue(
                bus,
                channel,
                id.get(),
                value.get(),
                &mut text,
            )
        };
        match read(r) {
            Reading::Ok => field(&text, op, "a note expression's text is not text"),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to give the value's text",
            )),
        }
    }

    /// Returns the value that `text` stands for in the expression `id`
    /// (`getNoteExpressionValueByString`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: `bus` or `channel` does not fit, or `text` has a NUL. The
    ///   header's text is a NUL-terminated `TChar*`, so its length is the plugin's to bound.
    /// - The kind the plugin's `tresult` names, for any other answer but `kResultOk`
    ///   ([`ErrorKind::Refused`] for `kResultFalse`, `kInvalidArgument` and `kInternalError`;
    ///   [`ErrorKind::Unsupported`] for `kNotImplemented`).
    /// - [`ErrorKind::Malformed`]: the value is outside `[0, 1]`.
    ///
    /// See [`value_to_text`](Self::value_to_text) for an example.
    pub fn text_to_value(
        &self,
        bus: usize,
        channel: BusChannel,
        id: NoteExpressionTypeId,
        text: &str,
    ) -> Result<Normalized, Error> {
        let op = Call::NoteExpression;
        let (bus, channel) = (bus_index(op, bus)?, channel_raw(op, channel)?);
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if units.contains(&0) {
            return Err(Error::new(
                op,
                ErrorKind::InvalidInput,
                "the text holds a NUL",
            ));
        }
        units.push(0);
        let mut value = 0.0;
        // SAFETY: `[UI-thread & Connected]`; `units` is NUL-terminated and `value` is the plugin's
        // out-parameter.
        let r = unsafe {
            self.controller.getNoteExpressionValueByString(
                bus,
                channel,
                id.get(),
                units.as_mut_ptr(),
                &mut value,
            )
        };
        match read(r) {
            Reading::Ok => Normalized::new(value).ok_or_else(|| {
                malformed(op, "a note expression's value for a text is not in [0, 1]")
            }),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to give the text's value",
            )),
        }
    }
}

/// The keys of an instrument that change how it plays, such as "Staccato" or "Mute".
///
/// These are its *key switches*. Ask with [`Plugin::keyswitches`](crate::Plugin::keyswitches),
/// which returns `None` for a plugin without them. Show them on your piano keyboard, so that a user
/// does not play one by mistake.
///
/// # Examples
///
/// ```
/// use tutti_vst3::BusChannel;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::KEYSWITCH);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// let switches = plugin.keyswitches().ok_or("no key switches")?;
/// let first = switches.list(0, BusChannel::new(0))?.next().ok_or("none")??;
/// assert_eq!((first.title.as_str(), first.min.get()), ("Staccato", 24));
/// # Ok(())
/// # }
/// ```
///
/// When a plugin changes what a channel has, it raises
/// [`RestartFlags::KEYSWITCH_CHANGED`](crate::RestartFlags::KEYSWITCH_CHANGED)
/// (`kKeyswitchChanged`): list them again. A failed call says "read the key switches".
///
/// # Specification
///
/// `IKeyswitchController` (`ivstnoteexpression.h`). Every call is `[UI-thread & Connected]`, and
/// the view is `!Send`. Every state of the plugin offers it.
pub struct PluginKeyswitches<'a, C> {
    controller: ComPtr<IKeyswitchController>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginKeyswitches<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginKeyswitches")
            .field("interface", &self.controller.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginKeyswitches<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?.cast::<IKeyswitchController>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Returns an iterator over the key switches of the channel `channel` of the event bus `bus`.
    ///
    /// It behaves as [`PluginNoteExpressions::list`] does.
    ///
    /// # Errors
    ///
    /// The call fails with [`ErrorKind::InvalidInput`] for a `bus` or `channel` that does not fit.
    ///
    /// An item is [`ErrorKind::Malformed`] when:
    ///
    /// - the count is negative or above 1,048,576 (2^20) (one item, then the end);
    /// - the type is not one the header defines;
    /// - a key is not in `[0, 127]` (the remapped key may be `-1`);
    /// - a text is not text, or the unit id is below `-1`.
    ///
    /// It is the kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) when
    /// the plugin does not answer `kResultOk` for an index below its count.
    ///
    /// See [`PluginKeyswitches`] for an example.
    pub fn list(&self, bus: usize, channel: BusChannel) -> Result<Keyswitches<'_, 'a, C>, Error> {
        let op = Call::Keyswitch;
        let (bus, channel) = (bus_index(op, bus)?, channel_raw(op, channel)?);
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let count = unsafe { self.controller.getKeyswitchCount(bus, channel) };
        let count = checked_count(
            i64::from(count),
            MAX_ITEMS,
            "the plugin counted more key switches than a host lists",
        );
        Ok(Keyswitches::new(op, count, self, (bus, channel)))
    }
}

walk_type! {
    /// An iterator over the note expressions of a channel, from [`PluginNoteExpressions::list`].
    Expressions over PluginNoteExpressions with (i32, i16, HashSet<NoteExpressionTypeId>) => NoteExpressionInfo
}

impl<C: Main> Source
    for Reader<'_, PluginNoteExpressions<'_, C>, (i32, i16, HashSet<NoteExpressionTypeId>)>
{
    type Item = NoteExpressionInfo;

    fn read(&mut self, index: usize) -> Result<NoteExpressionInfo, Error> {
        let op = Call::NoteExpression;
        let (bus, channel, seen) = &mut self.state;
        // SAFETY: an all-zero `NoteExpressionTypeInfo` is valid plain data.
        let mut raw: RawInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `[UI-thread & Connected]`; `raw` is the plugin's out-parameter.
        let r = unsafe {
            self.view.controller.getNoteExpressionInfo(
                *bus,
                *channel,
                i32::try_from(index).unwrap_or(i32::MAX),
                &mut raw,
            )
        };
        if read(r) != Reading::Ok {
            return Err(refusal(
                op,
                r,
                "the plugin has no note expression for an index below its count",
            ));
        }
        let info = decode_expression(&raw)?;
        if !seen.insert(info.type_id) {
            return Err(malformed(
                op,
                "two note expressions of a channel have the same id",
            ));
        }
        Ok(info)
    }
}

walk_type! {
    /// An iterator over the key switches of a channel, from [`PluginKeyswitches::list`].
    Keyswitches over PluginKeyswitches with (i32, i16) => KeyswitchInfo
}

impl<C: Main> Source for Reader<'_, PluginKeyswitches<'_, C>, (i32, i16)> {
    type Item = KeyswitchInfo;

    fn read(&mut self, index: usize) -> Result<KeyswitchInfo, Error> {
        let (bus, channel) = self.state;
        // SAFETY: an all-zero `KeyswitchInfo` is valid plain data.
        let mut raw: RawKeyswitch = unsafe { std::mem::zeroed() };
        // SAFETY: `[UI-thread & Connected]`; `raw` is the plugin's out-parameter.
        let r = unsafe {
            self.view.controller.getKeyswitchInfo(
                bus,
                channel,
                i32::try_from(index).unwrap_or(i32::MAX),
                &mut raw,
            )
        };
        if read(r) != Reading::Ok {
            return Err(refusal(
                Call::Keyswitch,
                r,
                "the plugin has no key switch for an index below its count",
            ));
        }
        decode_keyswitch(&raw)
    }
}

/// Which note expression follows each finger movement on an expressive keyboard.
///
/// A player of such a keyboard can slide or press a key that is down. This says what the plugin
/// wants each movement to change. Ask with [`Plugin::physical_ui`](crate::Plugin::physical_ui),
/// which returns `None` for a plugin that says nothing about it.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{BusChannel, PhysicalUiType};
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::PHYSICAL_UI);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// let physical = plugin.physical_ui().ok_or("no mapping")?;
/// let mapping = physical.mapping(0, BusChannel::new(0))?;
/// for (movement, expression) in mapping {
///     // Pressure drives expression 0; sliding near to far drives none.
///     match movement {
///         PhysicalUiType::Pressure => assert_eq!(expression.map(|id| id.get()), Some(0)),
///         PhysicalUiType::YMovement => assert_eq!(expression, None),
///         _ => {}
///     }
/// }
/// # Ok(())
/// # }
/// ```
///
/// A failed call says "read the physical UI mapping".
///
/// # Specification
///
/// `INoteExpressionPhysicalUIMapping` (`ivstphysicalui.h`). Every call is
/// `[UI-thread & Connected]`, and the view is `!Send`. Every state of the plugin offers it.
pub struct PluginPhysicalUi<'a, C> {
    controller: ComPtr<INoteExpressionPhysicalUIMapping>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginPhysicalUi<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginPhysicalUi")
            .field("interface", &self.controller.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginPhysicalUi<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts
                .controller?
                .cast::<INoteExpressionPhysicalUIMapping>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Returns the expression each movement is mapped to on a channel of the event bus `bus`.
    ///
    /// There is one item for each movement, `None` where the plugin maps it to no expression. The
    /// host names the movements and the plugin fills in the expressions, so the items cannot fail.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: `bus` or `channel` does not fit.
    /// - The kind the plugin's `tresult` names, when it does not answer `kResultOk`:
    ///   [`ErrorKind::Refused`] for `kResultFalse` (no mapping for the channel, the header's own
    ///   answer for every channel but the mapped one) and `kInvalidArgument`, and
    ///   [`ErrorKind::Unsupported`] for `kNotImplemented`.
    ///
    /// See [`PluginPhysicalUi`] for an example.
    pub fn mapping(&self, bus: usize, channel: BusChannel) -> Result<PhysicalUiMapping, Error> {
        let op = Call::PhysicalUi;
        let (bus, channel) = (bus_index(op, bus)?, channel_raw(op, channel)?);
        let mut map: Vec<PhysicalUIMap> = PhysicalUiType::ALL
            .iter()
            .map(|t| PhysicalUIMap {
                physicalUITypeID: t.raw(),
                noteExpressionTypeID: u32::MAX,
            })
            .collect();
        let mut list = PhysicalUIMapList {
            count: map.len() as u32,
            map: map.as_mut_ptr(),
        };
        // SAFETY: `[UI-thread & Connected]`; `list` points at `map`, which holds `count` entries and lives
        // through the call.
        let r = unsafe {
            self.controller
                .getPhysicalUIMapping(bus, channel, &mut list)
        };
        match read(r) {
            Reading::Ok => {}
            _ => {
                return Err(refusal(
                    op,
                    r,
                    "the plugin refused the physical UI mapping of the channel",
                ));
            }
        }
        Ok(PhysicalUiMapping(
            PhysicalUiType::ALL
                .into_iter()
                .zip(map)
                .map(|(t, m)| (t, NoteExpressionTypeId::new(m.noteExpressionTypeID)))
                .collect::<Vec<_>>()
                .into_iter(),
        ))
    }
}

/// An iterator over the movements of a mapping, from [`PluginPhysicalUi::mapping`].
///
/// It owns its items and borrows nothing.
#[derive(Clone, Debug)]
pub struct PhysicalUiMapping(std::vec::IntoIter<(PhysicalUiType, Option<NoteExpressionTypeId>)>);

impl Iterator for PhysicalUiMapping {
    type Item = (PhysicalUiType, Option<NoteExpressionTypeId>);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for PhysicalUiMapping {}
impl FusedIterator for PhysicalUiMapping {}

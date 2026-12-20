//! `ivstnoteexpression.h` and `ivstphysicalui.h`: the note expressions of an instrument, its key switches and the
//! mapping of physical controls to expressions.
//!
//! A note expression is a value that changes one sounding note (a [`NoteExpression`](crate::events::NoteExpression)
//! event names the note and the [`NoteExpressionTypeId`]). The plugin describes, for each channel of each event
//! bus, which expressions it understands, how to show their values as text, which key switches (articulations) it
//! has, and which physical axis of a key (pressure, sideways movement) a controller should send to which
//! expression.
//!
//! # Using it
//!
//! - [`Plugin::note_expressions`](crate::plugin::Plugin::note_expressions) gives [`PluginNoteExpressions`]:
//!   [`list`](PluginNoteExpressions::list) the expressions of a channel, [`value_to_text`] and [`text_to_value`]
//!   convert a value;
//! - [`Plugin::keyswitches`](crate::plugin::Plugin::keyswitches) gives [`PluginKeyswitches`];
//! - [`Plugin::physical_ui`](crate::plugin::Plugin::physical_ui) gives [`PluginPhysicalUi`].
//!
//! Each is `None` when the plugin's controller does not have the interface. A channel is a [`BusChannel`] of an
//! event bus (a bus is not limited to 16 channels), a bus is its index in the plugin's event buses.
//!
//! When the plugin changes what a channel has (a preset, say) it tells the host with
//! [`RestartFlags::NOTE_EXPRESSION_CHANGED`](crate::host::RestartFlags::NOTE_EXPRESSION_CHANGED)
//! (`kNoteExpressionChanged`) or [`RestartFlags::KEYSWITCH_CHANGED`](crate::host::RestartFlags::KEYSWITCH_CHANGED)
//! (`kKeyswitchChanged`); the app lists them again.
//!
//! # Walking a table
//!
//! [`list`](PluginNoteExpressions::list) of the expressions and of the key switches reads the plugin's count once
//! and gives an iterator over owned items; each item is its own call (`getNoteExpressionInfo(index)`), made when
//! the iterator reaches it. An item that fails is that item's `Err` and the walk goes on to the next index, so
//! `len()` stays the count and a caller that wants every readable item skips the errors. A count that is
//! negative or above 1,048,576 (2^20) is one `Err` item (the count) and the end of the walk. The iterator is fused
//! and clones.
//!
//! # Values from the plugin
//!
//! The headers say: one expression type per channel, an id that is not `kInvalidTypeID`, a unit id that is `-1`
//! (none) or a unit, and normalized values in `[0, 1]`. An item that breaks one is [`ErrorKind::Malformed`] and
//! the walk goes on. A key switch has a range of keys in `[0, 127]` and a type the header defines.
//!
//! # Errors
//!
//! Calls fail with [`Operation::NoteExpression`], [`Operation::Keyswitch`] or [`Operation::PhysicalUi`].
//! [`ErrorKind::InvalidInput`] is the app's argument (a bus that does not fit an `int32`, a channel that does
//! not fit an `int16`, a text with a NUL), [`ErrorKind::Malformed`] the plugin breaking a rule, and the
//! plugin's own refusal carries the kind its `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`,
//! `kInvalidArgument` and `kInternalError`; see [`Error`]).
//!
//! # Examples
//!
//! The titles of the expressions of the first channel of the first event bus, skipping an expression the plugin
//! could not describe:
//!
//! ```no_run
//! use tutti_vst3::events::BusChannel;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn titles(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_vst3::Error> {
//!     let Some(view) = plugin.note_expressions() else { return Ok(Vec::new()) };
//!     Ok(view
//!         .list(0, BusChannel::from_raw(0))?
//!         .filter_map(|expression| expression.ok())
//!         .map(|expression| expression.title)
//!         .collect())
//! }
//! # let _ = titles;
//! ```
//!
//! [`value_to_text`]: PluginNoteExpressions::value_to_text
//! [`text_to_value`]: PluginNoteExpressions::text_to_value
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`Operation::NoteExpression`]: crate::Operation::NoteExpression
//! [`Operation::Keyswitch`]: crate::Operation::Keyswitch
//! [`Operation::PhysicalUi`]: crate::Operation::PhysicalUi

use std::collections::HashSet;
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use bitflags::bitflags;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{Normalized, ParamId};
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::NoteExpressionTypeInfo_::NoteExpressionTypeFlags_::kAssociatedParameterIDValid;
use tutti_vst3_sys::Steinberg::Vst::{
    IKeyswitchController, IKeyswitchControllerTrait, INoteExpressionController,
    INoteExpressionControllerTrait, INoteExpressionPhysicalUIMapping,
    INoteExpressionPhysicalUIMappingTrait, KeyswitchInfo as RawKeyswitch,
    NoteExpressionTypeInfo as RawInfo, PhysicalUIMap, PhysicalUIMapList, String128,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::events::{BusChannel, NoteExpressionTypeId};
use crate::ext::walk::{
    MAX_ITEMS, Reader, Source, channel_raw, checked_count, index_raw, walk_type,
};
use crate::id::{UnitId, param_id};
use crate::plugin::{Main, Parts};
use crate::text::field;
use crate::tresult::{Reading, read, refusal};

bitflags! {
    /// What a note expression is (`NoteExpressionTypeInfo::NoteExpressionTypeFlags`), without
    /// `kAssociatedParameterIDValid`, which is [`NoteExpressionInfo::associated_param`] being `Some`.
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

/// What values of an expression run through (`NoteExpressionValueDescription`).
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
    /// A continuous description from `minimum` to `maximum` starting at `default`.
    #[must_use]
    pub const fn new(default: Normalized, minimum: Normalized, maximum: Normalized) -> Self {
        Self {
            default,
            minimum,
            maximum,
            step_count: 0,
        }
    }

    /// The description with `step_count` steps.
    #[must_use]
    pub const fn with_step_count(mut self, step_count: u32) -> Self {
        self.step_count = step_count;
        self
    }
}

/// A note expression of a channel (`NoteExpressionTypeInfo`).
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
    /// The parameter it is mirrored by, so that a global automation and the expression are one thing.
    pub associated_param: Option<ParamId>,
    /// What it is.
    pub flags: NoteExpressionFlags,
}

impl NoteExpressionInfo {
    /// An expression `type_id` called `title`, continuous in `[0, 1]` from 0.5, with no unit or flags.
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

    /// The expression with the flags `flags`.
    #[must_use]
    pub fn with_flags(mut self, flags: NoteExpressionFlags) -> Self {
        self.flags = flags;
        self
    }

    /// The expression with the short title `short_title`.
    #[must_use]
    pub fn with_short_title(mut self, short_title: impl Into<String>) -> Self {
        self.short_title = short_title.into();
        self
    }

    /// The expression with the units of its value `units` ("dB").
    #[must_use]
    pub fn with_units(mut self, units: impl Into<String>) -> Self {
        self.units = units.into();
        self
    }

    /// The expression sorted under the unit `unit`.
    #[must_use]
    pub fn with_unit(mut self, unit: Option<UnitId>) -> Self {
        self.unit = unit;
        self
    }

    /// The expression with the value description `value`.
    #[must_use]
    pub fn with_value(mut self, value: ValueDescription) -> Self {
        self.value = value;
        self
    }

    /// The expression mirrored by the parameter `param`.
    #[must_use]
    pub fn with_associated_param(mut self, param: Option<ParamId>) -> Self {
        self.associated_param = param;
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
    /// A key that is held while the notes are played (`kKeyRangeTypeID`).
    KeyRange,
}

/// A key switch of a channel (`KeyswitchInfo`; its `flags` are "not yet used" and not read).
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
    /// A key switch of `kind` called `title` on the keys `min` to `max`.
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

    /// The key switch with the short title `short_title`.
    #[must_use]
    pub fn with_short(mut self, short_title: impl Into<String>) -> Self {
        self.short_title = short_title.into();
        self
    }

    /// The key switch with the remapped key `remapped`.
    #[must_use]
    pub fn with_remapped(mut self, remapped: Option<NoteNumber>) -> Self {
        self.remapped = remapped;
        self
    }

    /// The key switch under the unit `unit`.
    #[must_use]
    pub fn with_unit(mut self, unit: Option<UnitId>) -> Self {
        self.unit = unit;
        self
    }
}

/// A physical axis a controller moves (`PhysicalUITypeIDs`).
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

fn malformed(op: Operation, reason: &'static str) -> Error {
    Error::malformed(op, reason)
}

fn unit_of(op: Operation, raw: i32) -> Result<Option<UnitId>, Error> {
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
    let op = Operation::NoteExpression;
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
    let op = Operation::Keyswitch;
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

/// The note expressions of the plugin (`INoteExpressionController`): the view
/// [`Plugin::note_expressions`](crate::plugin::Plugin::note_expressions) gives. The module docs are the guide.
///
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`.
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

    /// The expressions of the channel `channel` of the event bus `bus`, in the plugin's order, as owned
    /// copies.
    ///
    /// The iterator knows its length (the count, read once), is fused and clones. An item that fails is that
    /// item's `Err` and the walk goes on, so `len()` stays the count.
    ///
    /// # Errors
    ///
    /// The call itself fails with [`ErrorKind::InvalidInput`] for a `bus` or `channel` that does not fit the
    /// header's `int32` and `int16`. An item is [`ErrorKind::Malformed`] when the count is negative or above
    /// 1,048,576 (2^20) (one item, then the end), or the expression's type id is invalid or the same as an
    /// earlier item's, its text is not text, its unit id is below `-1`, a value is not in `[0, 1]`, its step
    /// count is negative, or its associated parameter is above `0x7FFFFFFF`; an item is the kind the plugin's
    /// `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) when it answers other than `kResultOk` for
    /// an index below its count.
    pub fn list(&self, bus: u32, channel: BusChannel) -> Result<Expressions<'_, 'a, C>, Error> {
        let op = Operation::NoteExpression;
        let (bus, channel) = (index_raw(op, bus)?, channel_raw(op, channel)?);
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

    /// The text of the value `value` of the expression `id` on a channel (`getNoteExpressionStringByValue`);
    /// `None` when the plugin answers `kResultFalse` or `kNotImplemented`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a `bus` or `channel` that does not fit; the kind the plugin's `tresult`
    /// names ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`) for any other answer but
    /// `kResultOk`, `kResultFalse` and `kNotImplemented`; [`ErrorKind::Malformed`] for text that is not text.
    pub fn value_to_text(
        &self,
        bus: u32,
        channel: BusChannel,
        id: NoteExpressionTypeId,
        value: Normalized,
    ) -> Result<Option<String>, Error> {
        let op = Operation::NoteExpression;
        let (bus, channel) = (index_raw(op, bus)?, channel_raw(op, channel)?);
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
            Reading::Ok => field(&text, op, "a note expression's text is not text").map(Some),
            Reading::False | Reading::NotImplemented => Ok(None),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to give the value's text",
            )),
        }
    }

    /// The value the text `text` means for the expression `id` on a channel
    /// (`getNoteExpressionValueByString`); `None` when the plugin answers `kResultFalse` or
    /// `kNotImplemented`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a `bus` or `channel` that does not fit or a `text` with a NUL (the
    /// header's text is a NUL-terminated `TChar*`, so its length is the plugin's to bound); the kind the
    /// plugin's `tresult` names ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`) for any
    /// other answer but `kResultOk`, `kResultFalse` and `kNotImplemented`; [`ErrorKind::Malformed`] for a value
    /// outside `[0, 1]`.
    pub fn text_to_value(
        &self,
        bus: u32,
        channel: BusChannel,
        id: NoteExpressionTypeId,
        text: &str,
    ) -> Result<Option<Normalized>, Error> {
        let op = Operation::NoteExpression;
        let (bus, channel) = (index_raw(op, bus)?, channel_raw(op, channel)?);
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
            Reading::Ok => Normalized::new(value).map(Some).ok_or_else(|| {
                malformed(op, "a note expression's value for a text is not in [0, 1]")
            }),
            Reading::False | Reading::NotImplemented => Ok(None),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to give the text's value",
            )),
        }
    }
}

/// The key switches of the plugin (`IKeyswitchController`): the view
/// [`Plugin::keyswitches`](crate::plugin::Plugin::keyswitches) gives.
///
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`.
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

    /// The key switches of the channel `channel` of the event bus `bus`, as owned copies; the iterator is
    /// the same shape as [`PluginNoteExpressions::list`].
    ///
    /// # Errors
    ///
    /// The call itself fails with [`ErrorKind::InvalidInput`] for a `bus` or `channel` that does not fit. An
    /// item is [`ErrorKind::Malformed`] when the count is negative or above 1,048,576 (2^20) (one item, then the
    /// end), or the type is not one the header defines, a key is not in `[0, 127]` (the remapped key may be
    /// `-1`), a text is not text or the unit id is below `-1`; an item is the kind the plugin's `tresult`
    /// names ([`ErrorKind::Refused`] for `kResultFalse`) when it answers other than `kResultOk` for an index
    /// below its count.
    pub fn list(&self, bus: u32, channel: BusChannel) -> Result<Keyswitches<'_, 'a, C>, Error> {
        let op = Operation::Keyswitch;
        let (bus, channel) = (index_raw(op, bus)?, channel_raw(op, channel)?);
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
    /// The note expressions of a channel: see [`PluginNoteExpressions::list`].
    Expressions over PluginNoteExpressions with (i32, i16, HashSet<NoteExpressionTypeId>) => NoteExpressionInfo
}

impl<C: Main> Source
    for Reader<'_, PluginNoteExpressions<'_, C>, (i32, i16, HashSet<NoteExpressionTypeId>)>
{
    type Item = NoteExpressionInfo;

    fn read(&mut self, index: usize) -> Result<NoteExpressionInfo, Error> {
        let op = Operation::NoteExpression;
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
    /// The key switches of a channel: see [`PluginKeyswitches::list`].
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
                Operation::Keyswitch,
                r,
                "the plugin has no key switch for an index below its count",
            ));
        }
        decode_keyswitch(&raw)
    }
}

/// The physical UI mapping of the plugin (`INoteExpressionPhysicalUIMapping`): the view
/// [`Plugin::physical_ui`](crate::plugin::Plugin::physical_ui) gives.
///
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`.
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

    /// The expression each physical axis is mapped to on the channel `channel` of the event bus `bus`: one
    /// item for each axis, `None` where the plugin maps it to no expression. The whole answer is `None` when
    /// the plugin has no mapping for the channel (`kResultFalse`, the header's own answer for every channel
    /// but the mapped one).
    ///
    /// The host sets the list's count and the axes, and the plugin fills the expression ids, so the call
    /// fills an owned buffer and the items cannot fail.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a `bus` or `channel` that does not fit; the kind the plugin's `tresult`
    /// names ([`ErrorKind::Unsupported`] for `kNotImplemented`, [`ErrorKind::Refused`] for `kInvalidArgument`)
    /// when it answers other than `kResultOk` or `kResultFalse`.
    pub fn mapping(
        &self,
        bus: u32,
        channel: BusChannel,
    ) -> Result<Option<PhysicalUiMapping>, Error> {
        let op = Operation::PhysicalUi;
        let (bus, channel) = (index_raw(op, bus)?, channel_raw(op, channel)?);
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
            Reading::False => return Ok(None),
            _ => {
                return Err(refusal(
                    op,
                    r,
                    "the plugin refused the physical UI mapping of the channel",
                ));
            }
        }
        Ok(Some(PhysicalUiMapping(
            PhysicalUiType::ALL
                .into_iter()
                .zip(map)
                .map(|(t, m)| (t, NoteExpressionTypeId::new(m.noteExpressionTypeID)))
                .collect::<Vec<_>>()
                .into_iter(),
        )))
    }
}

/// The axes of a physical UI mapping: see [`PluginPhysicalUi::mapping`]. Owned: it borrows nothing.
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

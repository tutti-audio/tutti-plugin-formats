//! `IMidiMapping`, `IMidiMapping2`, `IMidiLearn` and `IMidiLearn2`: which MIDI controller drives which
//! parameter, and the live MIDI input a plugin may learn from.
//!
//! VST 3 has no MIDI controller events: a host turns a controller message into a change of the parameter the
//! plugin names for it. The plugin names them through [`PluginMidiMapping`]: [`assignment`] asks `IMidiMapping`
//! for one controller of one channel; [`midi1_assignments`] and [`midi2_assignments`] ask `IMidiMapping2` (VST
//! 3.8.0) to list every assignment (MIDI 1.0 controllers, and MIDI 2.0 registered and assignable controllers).
//! Each call needs its own interface and is [`ErrorKind::Unsupported`] without it: a MIDI 2.0 capable host asks
//! for the 3.8.0 interface first and falls back to the old one, and [`kind`] says which the plugin has.
//!
//! [`PluginMidiLearn`] is the other way: the host tells the plugin about live controller input, so that the plugin
//! can assign a parameter to it. The plugin answers with
//! [`RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED`](crate::host::RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED); the app
//! then asks for
//! the assignments again.
//!
//! # Values from the plugin
//!
//! A parameter id above `0x7FFFFFFF` is [`ErrorKind::Malformed`] wherever it comes. In an assignment list a
//! negative bus index, a channel above 15 or (MIDI 1.0) a controller number outside `0..130` is too. The lists
//! come from one call that fills a buffer the host sized, and each entry is an item of its own: an entry that
//! breaks a rule is that item's `Err` and the iterator goes on, so a caller that wants every readable
//! assignment skips the errors. A count above 1,048,576 (2^20) is [`ErrorKind::Malformed`] for the whole call.
//!
//! # Errors
//!
//! Calls fail with [`Operation::MidiMapping`] or [`Operation::MidiLearn`]. [`ErrorKind::Unsupported`] is a
//! call whose interface the plugin does not have (it has the other generation), [`ErrorKind::InvalidInput`]
//! the app's argument (a bus or channel that does not fit the header's `int32` and `int16`), and a plugin's
//! answer other than `kResultOk` is the kind its `tresult` names ([`ErrorKind::Refused`] for `kInvalidArgument`
//! and `kInternalError`; see [`Error`]).
//!
//! # Examples
//!
//! The parameter a plugin drives with pitch bend, and every readable MIDI 1.0 assignment of a plugin that has
//! the 3.8.0 interface:
//!
//! ```no_run
//! use tutti_vst3::bus::Direction;
//! use tutti_vst3::events::BusChannel;
//! use tutti_vst3::ext::midi_mapping::CtrlNumber;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn pitch_bend_param(
//!     plugin: &mut Plugin<Inactive>,
//! ) -> Result<Option<tutti_units::ParamId>, tutti_vst3::Error> {
//!     let Some(map) = plugin.midi_mapping() else { return Ok(None) };
//!     map.assignment(0, BusChannel::from_raw(0), CtrlNumber::PITCH_BEND)
//! }
//!
//! fn readable(plugin: &mut Plugin<Inactive>) -> Result<usize, tutti_vst3::Error> {
//!     let Some(map) = plugin.midi_mapping() else { return Ok(0) };
//!     Ok(map.midi1_assignments(Direction::Input)?.filter_map(Result::ok).count())
//! }
//! # let _ = (pitch_bend_param, readable);
//! ```
//!
//! [`assignment`]: PluginMidiMapping::assignment
//! [`midi1_assignments`]: PluginMidiMapping::midi1_assignments
//! [`midi2_assignments`]: PluginMidiMapping::midi2_assignments
//! [`kind`]: PluginMidiMapping::kind
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`Operation::MidiMapping`]: crate::Operation::MidiMapping
//! [`Operation::MidiLearn`]: crate::Operation::MidiLearn

use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use tutti_midi1::MidiChannel;
use tutti_midi1::control_change::ControllerNumber;
use tutti_units::ParamId;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IMidiLearn, IMidiLearn2, IMidiLearn2Trait, IMidiLearnTrait, IMidiMapping, IMidiMapping2,
    IMidiMapping2Trait, IMidiMappingTrait, Midi1ControllerParamIDAssignment,
    Midi1ControllerParamIDAssignmentList, Midi2Controller as RawMidi2Controller,
    Midi2ControllerParamIDAssignment, Midi2ControllerParamIDAssignmentList,
};
use tutti_vst3_sys::Steinberg::tresult;

use crate::bus::Direction;
use crate::error::{Error, ErrorKind, Operation};
use crate::events::BusChannel;
use crate::ext::walk::{MAX_ITEMS, channel_raw, index_raw};
use crate::id::param_id;
use crate::plugin::{Main, Parts, direction_raw};
use crate::tresult::{Reading, only_ok, read, refusal};

/// A MIDI 1.0 controller number as a mapping carries it (`CtrlNumber`, an `int16`): `0..kCountCtrlNumber`, the
/// 128 controllers and past them the channel pressure and the pitch bend (`ivstmidicontrollers.h`).
///
/// The numbers from `kCtrlProgramChange` (130) on are "extra for kLegacyMIDICCOutEvent": a mapping never
/// carries them, so they are the constants of [`LegacyMidiCcOut`](crate::events::LegacyMidiCcOut), and the
/// validator calls a plugin's answer for one "a wrong ControllerNumbers value (bigger than the max)".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "i16", into = "i16"))]
pub struct CtrlNumber(i16);

impl CtrlNumber {
    /// `kCountCtrlNumber`: the first number a mapping does not carry.
    pub const COUNT: i16 = 130;
    /// Channel pressure (`kAfterTouch`).
    pub const AFTER_TOUCH: Self = Self(128);
    /// Pitch bend (`kPitchBend`).
    pub const PITCH_BEND: Self = Self(129);

    /// A controller number, or `None` for one outside `0..`[`COUNT`](Self::COUNT).
    #[must_use]
    pub const fn new(raw: i16) -> Option<Self> {
        if raw >= 0 && raw < Self::COUNT {
            Some(Self(raw))
        } else {
            None
        }
    }

    /// The number the plugin uses.
    #[must_use]
    pub const fn get(self) -> i16 {
        self.0
    }
}

impl From<ControllerNumber> for CtrlNumber {
    fn from(n: ControllerNumber) -> Self {
        Self(i16::from(n.get()))
    }
}

impl From<CtrlNumber> for i16 {
    fn from(n: CtrlNumber) -> i16 {
        n.0
    }
}

/// The error of [`CtrlNumber`]'s `TryFrom<i16>`: the number is outside `0..130`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CtrlNumberOutOfRange(i16);

impl CtrlNumberOutOfRange {
    /// The number that was refused.
    #[must_use]
    pub const fn raw(self) -> i16 {
        self.0
    }
}

impl fmt::Display for CtrlNumberOutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the MIDI controller number {:?} is not in 0..130, which a mapping carries",
            self.0
        )
    }
}

impl std::error::Error for CtrlNumberOutOfRange {}

impl TryFrom<i16> for CtrlNumber {
    type Error = CtrlNumberOutOfRange;

    fn try_from(raw: i16) -> Result<Self, Self::Error> {
        Self::new(raw).ok_or(CtrlNumberOutOfRange(raw))
    }
}

/// A MIDI 2.0 registered or assignable controller (`Midi2Controller`): a bank and an index, 7 bits each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(try_from = "(u8, bool, u8)", into = "(u8, bool, u8)")
)]
pub struct Midi2Controller {
    bank: u8,
    registered: bool,
    index: u8,
}

impl Midi2Controller {
    /// The controller `index` of `bank`, registered or assignable; `None` for a bank or index above 127.
    #[must_use]
    pub const fn new(bank: u8, registered: bool, index: u8) -> Option<Self> {
        if bank > 127 || index > 127 {
            None
        } else {
            Some(Self {
                bank,
                registered,
                index,
            })
        }
    }

    /// The bank (the most significant byte of the controller).
    #[must_use]
    pub const fn bank(self) -> u8 {
        self.bank
    }

    /// Whether the controller is a registered one, else an assignable one.
    #[must_use]
    pub const fn registered(self) -> bool {
        self.registered
    }

    /// The index within the bank (the least significant byte).
    #[must_use]
    pub const fn index(self) -> u8 {
        self.index
    }

    fn raw(self) -> RawMidi2Controller {
        let mut raw = RawMidi2Controller { __bits0: [0; 2] };
        raw.set_bank(self.bank);
        raw.set_registered(u8::from(self.registered));
        raw.set_index(self.index);
        raw
    }

    /// The controller of the generated struct: a 7-bit bank and a 7-bit index cannot be out of range.
    fn from_raw(raw: &RawMidi2Controller) -> Self {
        Self {
            bank: raw.bank(),
            registered: raw.registered() != 0,
            index: raw.index(),
        }
    }
}

/// The error of [`Midi2Controller`]'s `TryFrom<(u8, bool, u8)>`: the bank or the index is above 127.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Midi2ControllerOutOfRange((u8, bool, u8));

impl Midi2ControllerOutOfRange {
    /// The bank, the registered flag and the index that were refused.
    #[must_use]
    pub const fn raw(self) -> (u8, bool, u8) {
        self.0
    }
}

impl fmt::Display for Midi2ControllerOutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the MIDI 2.0 controller {:?} has a bank or index above 127",
            self.0
        )
    }
}

impl std::error::Error for Midi2ControllerOutOfRange {}

impl TryFrom<(u8, bool, u8)> for Midi2Controller {
    type Error = Midi2ControllerOutOfRange;

    fn try_from((bank, registered, index): (u8, bool, u8)) -> Result<Self, Self::Error> {
        Self::new(bank, registered, index)
            .ok_or(Midi2ControllerOutOfRange((bank, registered, index)))
    }
}

impl From<Midi2Controller> for (u8, bool, u8) {
    fn from(c: Midi2Controller) -> Self {
        (c.bank, c.registered, c.index)
    }
}

/// A MIDI 1.0 controller assigned to a parameter (`Midi1ControllerParamIDAssignment`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Midi1Assignment {
    /// The parameter the controller drives.
    pub param: ParamId,
    /// The event bus (its index).
    pub bus: u32,
    /// The MIDI channel.
    pub channel: MidiChannel,
    /// The controller.
    pub controller: CtrlNumber,
}

impl Midi1Assignment {
    /// The assignment of `controller` on `channel` of `bus` to `param`.
    #[must_use]
    pub const fn new(
        param: ParamId,
        bus: u32,
        channel: MidiChannel,
        controller: CtrlNumber,
    ) -> Self {
        Self {
            param,
            bus,
            channel,
            controller,
        }
    }
}

/// A MIDI 2.0 controller assigned to a parameter (`Midi2ControllerParamIDAssignment`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Midi2Assignment {
    /// The parameter the controller drives.
    pub param: ParamId,
    /// The event bus (its index).
    pub bus: u32,
    /// The MIDI channel.
    pub channel: MidiChannel,
    /// The controller.
    pub controller: Midi2Controller,
}

impl Midi2Assignment {
    /// The assignment of `controller` on `channel` of `bus` to `param`.
    #[must_use]
    pub const fn new(
        param: ParamId,
        bus: u32,
        channel: MidiChannel,
        controller: Midi2Controller,
    ) -> Self {
        Self {
            param,
            bus,
            channel,
            controller,
        }
    }
}

/// Which generation of the mapping interface the plugin has (`IMidiMapping2` replaces `IMidiMapping`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum MappingKind {
    /// The plugin has `IMidiMapping2`; a MIDI 2.0 host uses it.
    Midi2,
    /// The plugin has only `IMidiMapping`.
    Midi1Legacy,
}

/// The answer of a live input call: `kResultOk` took it, `kResultFalse` did not.
fn learned(op: Operation, r: tresult, reason: &'static str) -> Result<bool, Error> {
    match read(r) {
        Reading::Ok => Ok(true),
        Reading::False => Ok(false),
        _ => Err(refusal(op, r, reason)),
    }
}

fn malformed(reason: &'static str) -> Error {
    Error::malformed(Operation::MidiMapping, reason)
}

fn no_interface(op: Operation, reason: &'static str) -> Error {
    Error::new(op, ErrorKind::Unsupported, reason)
}

fn bus_of(raw: i32) -> Result<u32, Error> {
    u32::try_from(raw).map_err(|_| malformed("an assignment has a negative bus index"))
}

fn channel_of(raw: u8) -> Result<MidiChannel, Error> {
    MidiChannel::new(raw).ok_or_else(|| malformed("an assignment's channel is above 15"))
}

fn param_of(raw: u32) -> Result<ParamId, Error> {
    param_id(raw).ok_or_else(|| malformed("an assignment's parameter id is above 0x7FFFFFFF"))
}

/// The MIDI mapping of the plugin (`IMidiMapping` and `IMidiMapping2`): the view
/// [`Plugin::midi_mapping`](crate::plugin::Plugin::midi_mapping) gives. The module docs are the guide.
///
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`.
pub struct PluginMidiMapping<'a, C> {
    legacy: Option<ComPtr<IMidiMapping>>,
    current: Option<ComPtr<IMidiMapping2>>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginMidiMapping<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginMidiMapping")
            .field("legacy", &self.legacy.is_some())
            .field("current", &self.current.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginMidiMapping<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        let controller = parts.controller?;
        let legacy = controller.cast::<IMidiMapping>();
        let current = controller.cast::<IMidiMapping2>();
        (legacy.is_some() || current.is_some()).then_some(Self {
            legacy,
            current,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Which interface the plugin has: [`MappingKind::Midi2`] if it has `IMidiMapping2`, as a MIDI 2.0 host
    /// asks for it first.
    #[must_use]
    pub fn kind(&self) -> MappingKind {
        if self.current.is_some() {
            MappingKind::Midi2
        } else {
            MappingKind::Midi1Legacy
        }
    }

    /// The parameter the plugin prefers for the controller `controller` on the channel `channel` of the event
    /// bus `bus` (`getMidiControllerAssignment`); `None` when the plugin answers `kResultFalse`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin does not have `IMidiMapping`; [`ErrorKind::InvalidInput`] for
    /// a `bus` or `channel` that does not fit the header's `int32` and `int16`; the kind the plugin's `tresult`
    /// names ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`) for any answer but
    /// `kResultOk` and `kResultFalse`; [`ErrorKind::Malformed`] for a parameter id above `0x7FFFFFFF`.
    pub fn assignment(
        &self,
        bus: u32,
        channel: BusChannel,
        controller: CtrlNumber,
    ) -> Result<Option<ParamId>, Error> {
        let op = Operation::MidiMapping;
        let legacy = self
            .legacy
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiMapping"))?;
        let (bus, channel) = (index_raw(op, bus)?, channel_raw(op, channel)?);
        let mut id = 0;
        // SAFETY: `[UI-thread & Connected]`; `id` is the plugin's out-parameter.
        let r =
            unsafe { legacy.getMidiControllerAssignment(bus, channel, controller.get(), &mut id) };
        match read(r) {
            Reading::Ok => param_of(id).map(Some),
            Reading::False => Ok(None),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to name the controller's parameter",
            )),
        }
    }

    /// Every MIDI 1.0 controller assignment of the plugin for `direction` (`getMidi1ControllerAssignments`).
    ///
    /// The count call sizes an owned buffer the plugin fills ("the list is preallocated by the host"). The
    /// iterator knows its length, is fused and clones; an entry that breaks a rule is that item's `Err` and the
    /// others are read (`filter_map(Result::ok)` keeps the good ones).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin does not have `IMidiMapping2`; the kind the plugin's `tresult`
    /// names ([`ErrorKind::Refused`] for `kResultFalse`) when the fill call answers other than `kResultOk`;
    /// [`ErrorKind::Malformed`] when the count is above 1,048,576 (2^20). An item is [`ErrorKind::Malformed`] when
    /// its parameter id is above `0x7FFFFFFF`, its bus index is negative, its channel above 15 or its
    /// controller number outside `0..130`.
    pub fn midi1_assignments(&self, direction: Direction) -> Result<Assignments1, Error> {
        let op = Operation::MidiMapping;
        let current = self
            .current
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiMapping2"))?;
        let direction = direction_raw(direction) as _;
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let count = unsafe { current.getNumMidi1ControllerAssignments(direction) } as usize;
        if count > MAX_ITEMS {
            return Err(malformed(
                "the plugin counted more MIDI 1.0 assignments than a host lists",
            ));
        }
        let mut map = vec![
            Midi1ControllerParamIDAssignment {
                pId: 0,
                busIndex: 0,
                channel: 0,
                controller: 0,
            };
            count
        ];
        if count > 0 {
            let list = Midi1ControllerParamIDAssignmentList {
                count: count as u32,
                map: map.as_mut_ptr(),
            };
            // SAFETY: `[UI-thread & Connected]`; `list` points at `map`, which holds `count` entries and lives
            // through the call.
            let r = unsafe { current.getMidi1ControllerAssignments(direction, &list) };
            only_ok(op, r, "the plugin refused to fill the MIDI 1.0 assignments")?;
        }
        Ok(Assignments1(map.into_iter()))
    }

    /// Every MIDI 2.0 controller assignment of the plugin for `direction` (`getMidi2ControllerAssignments`);
    /// the same shape as [`midi1_assignments`](Self::midi1_assignments).
    ///
    /// # Errors
    ///
    /// As [`midi1_assignments`](Self::midi1_assignments), but an item cannot have a controller out of range.
    pub fn midi2_assignments(&self, direction: Direction) -> Result<Assignments2, Error> {
        let op = Operation::MidiMapping;
        let current = self
            .current
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiMapping2"))?;
        let direction = direction_raw(direction) as _;
        // SAFETY: `[UI-thread & Connected]`, a plain query.
        let count = unsafe { current.getNumMidi2ControllerAssignments(direction) } as usize;
        if count > MAX_ITEMS {
            return Err(malformed(
                "the plugin counted more MIDI 2.0 assignments than a host lists",
            ));
        }
        let mut map = vec![
            Midi2ControllerParamIDAssignment {
                pId: 0,
                busIndex: 0,
                channel: 0,
                controller: RawMidi2Controller { __bits0: [0; 2] },
            };
            count
        ];
        if count > 0 {
            let list = Midi2ControllerParamIDAssignmentList {
                count: count as u32,
                map: map.as_mut_ptr(),
            };
            // SAFETY: as in `midi1_assignments`.
            let r = unsafe { current.getMidi2ControllerAssignments(direction, &list) };
            only_ok(op, r, "the plugin refused to fill the MIDI 2.0 assignments")?;
        }
        Ok(Assignments2(map.into_iter()))
    }
}

/// The MIDI 1.0 assignments of a plugin: see [`PluginMidiMapping::midi1_assignments`]. Owned: it borrows nothing.
#[derive(Clone)]
pub struct Assignments1(std::vec::IntoIter<Midi1ControllerParamIDAssignment>);

impl fmt::Debug for Assignments1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Assignments1")
            .field("left", &self.0.len())
            .finish()
    }
}

impl Iterator for Assignments1 {
    type Item = Result<Midi1Assignment, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let a = self.0.next()?;
        Some((|| {
            Ok(Midi1Assignment {
                param: param_of(a.pId)?,
                bus: bus_of(a.busIndex)?,
                channel: channel_of(a.channel)?,
                controller: CtrlNumber::new(a.controller).ok_or_else(|| {
                    malformed("an assignment's controller number is outside 0..130")
                })?,
            })
        })())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for Assignments1 {}
impl FusedIterator for Assignments1 {}

/// The MIDI 2.0 assignments of a plugin: see [`PluginMidiMapping::midi2_assignments`]. Owned: it borrows nothing.
#[derive(Clone)]
pub struct Assignments2(std::vec::IntoIter<Midi2ControllerParamIDAssignment>);

impl fmt::Debug for Assignments2 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Assignments2")
            .field("left", &self.0.len())
            .finish()
    }
}

impl Iterator for Assignments2 {
    type Item = Result<Midi2Assignment, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let a = self.0.next()?;
        Some((|| {
            Ok(Midi2Assignment {
                param: param_of(a.pId)?,
                bus: bus_of(a.busIndex)?,
                channel: channel_of(a.channel)?,
                controller: Midi2Controller::from_raw(&a.controller),
            })
        })())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for Assignments2 {}
impl FusedIterator for Assignments2 {}

/// The MIDI learn of the plugin (`IMidiLearn` and `IMidiLearn2`): the view
/// [`Plugin::midi_learn`](crate::plugin::Plugin::midi_learn) gives.
///
/// Every call is `[UI-thread & (Initialized | Connected)]`, and the view is `!Send`.
pub struct PluginMidiLearn<'a, C> {
    legacy: Option<ComPtr<IMidiLearn>>,
    current: Option<ComPtr<IMidiLearn2>>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginMidiLearn<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginMidiLearn")
            .field("legacy", &self.legacy.is_some())
            .field("current", &self.current.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginMidiLearn<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        let controller = parts.controller?;
        let legacy = controller.cast::<IMidiLearn>();
        let current = controller.cast::<IMidiLearn2>();
        (legacy.is_some() || current.is_some()).then_some(Self {
            legacy,
            current,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Whether the plugin has `IMidiLearn2`, which a MIDI 2.0 host uses first.
    #[must_use]
    pub fn has_midi2(&self) -> bool {
        self.current.is_some()
    }

    /// Tells the plugin of live input of the controller `controller` on the channel `channel` of the event
    /// bus `bus` (`onLiveMIDIControllerInput`). `true` when the plugin took the input to learn from,
    /// `false` when it did not (`kResultFalse`: it is not learning, or the channel is not the one it wants,
    /// the answer to most live input).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin does not have `IMidiLearn`; [`ErrorKind::InvalidInput`] for a
    /// `bus` or `channel` that does not fit; the kind the plugin's `tresult` names
    /// ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`) for any answer but `kResultOk` and
    /// `kResultFalse`.
    pub fn live_input(
        &mut self,
        bus: u32,
        channel: BusChannel,
        controller: CtrlNumber,
    ) -> Result<bool, Error> {
        let op = Operation::MidiLearn;
        let legacy = self
            .legacy
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiLearn"))?;
        let (bus, channel) = (index_raw(op, bus)?, channel_raw(op, channel)?);
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { legacy.onLiveMIDIControllerInput(bus, channel, controller.get()) };
        learned(op, r, "the plugin refused the live MIDI controller input")
    }

    /// Tells the plugin of live MIDI 1.0 controller input (`onLiveMidi1ControllerInput`).
    ///
    /// # Errors
    ///
    /// As [`live_input`](Self::live_input), with `IMidiLearn2` for the interface and no channel to refuse (a
    /// [`MidiChannel`] fits); `true` and `false` as there.
    pub fn live_midi1(
        &mut self,
        bus: u32,
        channel: MidiChannel,
        controller: CtrlNumber,
    ) -> Result<bool, Error> {
        let op = Operation::MidiLearn;
        let current = self
            .current
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiLearn2"))?;
        let bus = index_raw(op, bus)?;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { current.onLiveMidi1ControllerInput(bus, channel.get(), controller.get()) };
        learned(
            op,
            r,
            "the plugin refused the live MIDI 1.0 controller input",
        )
    }

    /// Tells the plugin of live MIDI 2.0 controller input (`onLiveMidi2ControllerInput`; the controller is
    /// passed by value, 2 bytes as the header lays it out).
    ///
    /// # Errors
    ///
    /// As [`live_midi1`](Self::live_midi1).
    pub fn live_midi2(
        &mut self,
        bus: u32,
        channel: MidiChannel,
        controller: Midi2Controller,
    ) -> Result<bool, Error> {
        let op = Operation::MidiLearn;
        let current = self
            .current
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiLearn2"))?;
        let bus = index_raw(op, bus)?;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { current.onLiveMidi2ControllerInput(bus, channel.get(), controller.raw()) };
        learned(
            op,
            r,
            "the plugin refused the live MIDI 2.0 controller input",
        )
    }
}

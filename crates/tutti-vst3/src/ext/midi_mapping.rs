use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use tutti_midi1::MidiChannel;
use tutti_midi1::control_change::ControllerNumber;
use tutti_param::ParamId;
use tutti_units::Unit;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IMidiLearn, IMidiLearn2, IMidiLearn2Trait, IMidiLearnTrait, IMidiMapping, IMidiMapping2,
    IMidiMapping2Trait, IMidiMappingTrait, Midi1ControllerParamIDAssignment,
    Midi1ControllerParamIDAssignmentList, Midi2Controller as RawMidi2Controller,
    Midi2ControllerParamIDAssignment, Midi2ControllerParamIDAssignmentList,
};
use tutti_vst3_sys::Steinberg::tresult;

use crate::bus::Direction;
use crate::error::{Call, Error, ErrorKind};
use crate::events::BusChannel;
use crate::ext::walk::{MAX_ITEMS, channel_raw};
use crate::id::param_id;
use crate::plugin::bus_index;
use crate::plugin::{Main, Parts, direction_raw};
use crate::tresult::{Reading, only_ok, read, refusal};

/// A MIDI 1.0 controller number as a mapping has it (`CtrlNumber`, an `int16`).
///
/// It is one of the 128 controllers, or past them the channel pressure and the pitch bend
/// (`ivstmidicontrollers.h`): `0..kCountCtrlNumber`.
///
/// The numbers from `kCtrlProgramChange` (130) on are "extra for kLegacyMIDICCOutEvent". A mapping
/// never has them, so they are the constants of [`LegacyMidiCcOut`](crate::LegacyMidiCcOut). The
/// SDK's validator calls a plugin's answer for one "a wrong ControllerNumbers value (bigger than
/// the max)".
///
/// # Examples
///
/// ```
/// use tutti_midi1::control_change::ControllerNumber;
/// use tutti_vst3::CtrlNumber;
///
/// // Controller 1 is the modulation wheel.
/// let wheel = CtrlNumber::from(ControllerNumber::new(1).unwrap());
/// assert_eq!(wheel.get(), 1);
/// assert_eq!(CtrlNumber::PITCH_BEND.get(), 129);
/// assert_eq!(CtrlNumber::new(130), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(min = 0, max = 129))]
#[unit(Serde(feature = "serde"))]
pub struct CtrlNumber(i16);

impl CtrlNumber {
    /// `kCountCtrlNumber`: the first number a mapping does not carry.
    pub const COUNT: i16 = 130;
    /// Channel pressure (`kAfterTouch`).
    pub const AFTER_TOUCH: Self = Self(128);
    /// Pitch bend (`kPitchBend`).
    pub const PITCH_BEND: Self = Self(129);
}

impl From<ControllerNumber> for CtrlNumber {
    fn from(n: ControllerNumber) -> Self {
        Self(i16::from(n.get()))
    }
}

/// A MIDI 2.0 controller: a bank and an index, and whether it is a registered one.
///
/// A *registered* controller has a meaning set by the MIDI standard; an *assignable* one is free
/// for a maker to use. This is `Midi2Controller` in the SDK.
///
/// The value is this crate's own packing of 15 bits, `bank << 8 | registered << 7 | index`.
/// [`new`](Self::new) and [`get`](Self::get) take and give it. It is **not** the SDK's memory
/// layout, so never send `get()` to a plugin or compare it with the C bytes.
///
/// # Examples
///
/// ```
/// use tutti_vst3::Midi2Controller;
///
/// let c = Midi2Controller::from_parts(1, true, 2).unwrap();
/// assert_eq!((c.bank(), c.registered(), c.index()), (1, true, 2));
/// assert_eq!(Midi2Controller::from_parts(128, true, 0), None);
/// ```
///
/// # Specification
///
/// The C struct (`ivstmidimapping2.h`) is the bit-fields `bank` (bits 0 to 6), `registered` (bit
/// 7), `index` (bits 8 to 14) and a reserved bit 15. The binding converts to it and back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Unit)]
#[unit(range(bits = 15))]
#[unit(Serde(feature = "serde"))]
pub struct Midi2Controller(u16);

impl Midi2Controller {
    /// Creates the controller `index` of `bank`.
    ///
    /// Returns `None` for a bank or index above 127.
    ///
    /// See [`Midi2Controller`] for an example.
    #[must_use]
    pub const fn from_parts(bank: u8, registered: bool, index: u8) -> Option<Self> {
        if bank > 127 || index > 127 {
            None
        } else {
            Some(Self(
                (bank as u16) << 8 | (registered as u16) << 7 | index as u16,
            ))
        }
    }

    /// Returns the bank, 0 to 127.
    ///
    /// See [`Midi2Controller`] for an example.
    #[must_use]
    pub const fn bank(self) -> u8 {
        (self.0 >> 8) as u8
    }

    /// Returns whether the controller is a registered one, else an assignable one.
    ///
    /// See [`Midi2Controller`] for an example.
    #[must_use]
    pub const fn registered(self) -> bool {
        self.0 >> 7 & 1 == 1
    }

    /// Returns the index within the bank, 0 to 127.
    ///
    /// See [`Midi2Controller`] for an example.
    #[must_use]
    pub const fn index(self) -> u8 {
        (self.0 & 0x7F) as u8
    }

    fn raw(self) -> RawMidi2Controller {
        let mut raw = RawMidi2Controller { __bits0: [0; 2] };
        raw.set_bank(self.bank());
        raw.set_registered(u8::from(self.registered()));
        raw.set_index(self.index());
        raw
    }

    /// The controller of the generated struct: a 7-bit bank and a 7-bit index cannot be out of
    /// range.
    fn from_raw(raw: RawMidi2Controller) -> Self {
        Self(
            (u16::from(raw.bank()) << 8)
                | (u16::from(raw.registered() != 0) << 7)
                | u16::from(raw.index()),
        )
    }
}

/// A MIDI 1.0 controller and the parameter it should turn (`Midi1ControllerParamIDAssignment`).
///
/// [`PluginMidiMapping::midi1_assignments`] gives them.
///
/// # Examples
///
/// ```
/// use tutti_midi1::MidiChannel;
/// use tutti_vst3::{CtrlNumber, Midi1Assignment};
/// use tutti_vst3::tutti_param::ParamId;
///
/// let channel = MidiChannel::new(0).unwrap();
/// let bend = Midi1Assignment::new(ParamId::new(11), 0, channel, CtrlNumber::PITCH_BEND);
/// assert_eq!(bend.param, ParamId::new(11));
/// ```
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
    /// Creates the assignment of `controller` on `channel` of `bus` to `param`.
    ///
    /// See [`Midi1Assignment`] for an example.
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

/// A MIDI 2.0 controller and the parameter it should turn (`Midi2ControllerParamIDAssignment`).
///
/// [`PluginMidiMapping::midi2_assignments`] gives them.
///
/// # Examples
///
/// ```
/// use tutti_midi1::MidiChannel;
/// use tutti_vst3::{Midi2Assignment, Midi2Controller};
/// use tutti_vst3::tutti_param::ParamId;
///
/// let controller = Midi2Controller::from_parts(1, true, 2).unwrap();
/// let channel = MidiChannel::new(0).unwrap();
/// let cutoff = Midi2Assignment::new(ParamId::new(7), 0, channel, controller);
/// assert_eq!(cutoff.controller.index(), 2);
/// ```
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
    /// Creates the assignment of `controller` on `channel` of `bus` to `param`.
    ///
    /// See [`Midi2Assignment`] for an example.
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

/// Which version of the mapping interface the plugin has (`IMidiMapping2` replaces `IMidiMapping`).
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
fn learned(op: Call, r: tresult, reason: &'static str) -> Result<bool, Error> {
    match read(r) {
        Reading::Ok => Ok(true),
        Reading::False => Ok(false),
        _ => Err(refusal(op, r, reason)),
    }
}

fn malformed(reason: &'static str) -> Error {
    Error::malformed(Call::MidiMapping, reason)
}

fn no_interface(op: Call, reason: &'static str) -> Error {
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

/// The knobs a plugin wants a MIDI controller to turn, such as the modulation wheel or a pedal.
///
/// A host asks once, then turns the matching parameter when the player moves the controller. Ask
/// with [`Plugin::midi_mapping`](crate::Plugin::midi_mapping), which returns `None` for a plugin
/// with no mapping.
///
/// # Examples
///
/// Which parameter should the modulation wheel turn?
///
/// ```
/// use tutti_vst3::{BusChannel, CtrlNumber};
/// use tutti_vst3::tutti_param::ParamId;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::MIDI_MAPPING);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let mapping = plugin.midi_mapping().ok_or("no mapping")?;
/// let wheel = CtrlNumber::new(1).ok_or("controller")?;
/// let param = mapping.assignment(0, BusChannel::new(0), wheel)?;
/// assert_eq!(param, ParamId::new(7));
/// # Ok(())
/// # }
/// ```
///
/// # How it works
///
/// VST 3 has no events for MIDI controllers. A host turns a controller message into a change of the
/// parameter the plugin names for it.
///
/// There are two generations of the interface, and each method needs its own: it is
/// [`ErrorKind::Unsupported`] without. A MIDI 2.0 host asks for the newer one (VST 3.8.0) first and
/// falls back to the old one; [`kind`](Self::kind) says which the plugin has.
///
/// The newer one lists every assignment, of MIDI 1.0 controllers and of MIDI 2.0 registered and
/// assignable ones.
///
/// When the plugin raises
/// [`RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED`](crate::RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED),
/// ask for the assignments again.
///
/// # Errors
///
/// A failed call says "read the MIDI mapping". A parameter id above `0x7FFFFFFF` is
/// [`ErrorKind::Malformed`] wherever it comes.
///
/// # Specification
///
/// `IMidiMapping` (`ivsteditcontroller.h`) and `IMidiMapping2` (`ivstmidimapping2.h`). Every call
/// is `[UI-thread & Connected]`, and the view is `!Send`. Every state of the plugin offers it.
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

    /// Returns which interface the plugin has.
    ///
    /// It is [`MappingKind::Midi2`] if the plugin has `IMidiMapping2`, as a MIDI 2.0 host asks for
    /// that first. With `Midi2`, use [`midi1_assignments`](Self::midi1_assignments) and
    /// [`midi2_assignments`](Self::midi2_assignments); otherwise use
    /// [`assignment`](Self::assignment).
    #[must_use]
    pub fn kind(&self) -> MappingKind {
        if self.current.is_some() {
            MappingKind::Midi2
        } else {
            MappingKind::Midi1Legacy
        }
    }

    /// Returns the parameter the plugin prefers for a controller (`getMidiControllerAssignment`).
    ///
    /// The controller is on the channel `channel` of the event bus `bus`.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Unsupported`]: the plugin has no `IMidiMapping`.
    /// - [`ErrorKind::InvalidInput`]: `bus` or `channel` does not fit the header's `int32` and
    ///   `int16`.
    /// - The kind the plugin's `tresult` names, for any answer but `kResultOk`
    ///   ([`ErrorKind::Refused`] for `kResultFalse`, which means no assignment, and for
    ///   `kInvalidArgument` and `kInternalError`).
    /// - [`ErrorKind::Malformed`]: the parameter id is above `0x7FFFFFFF`.
    ///
    /// See [`PluginMidiMapping`] for an example.
    pub fn assignment(
        &self,
        bus: usize,
        channel: BusChannel,
        controller: CtrlNumber,
    ) -> Result<ParamId, Error> {
        let op = Call::MidiMapping;
        let legacy = self
            .legacy
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiMapping"))?;
        let (bus, channel) = (bus_index(op, bus)?, channel_raw(op, channel)?);
        let mut id = 0;
        // SAFETY: `[UI-thread & Connected]`; `id` is the plugin's out-parameter.
        let r =
            unsafe { legacy.getMidiControllerAssignment(bus, channel, controller.get(), &mut id) };
        match read(r) {
            Reading::Ok => param_of(id),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to name the controller's parameter",
            )),
        }
    }

    /// Returns every MIDI 1.0 controller assignment for `direction`
    /// (`getMidi1ControllerAssignments`).
    ///
    /// The count call sizes a buffer that the plugin fills ("the list is preallocated by the
    /// host"). The iterator knows its length, is fused and clones. A broken entry is that item's
    /// `Err`, and the others are read; `filter_map(Result::ok)` keeps the good ones.
    ///
    /// # Errors
    ///
    /// The call fails with:
    ///
    /// - [`ErrorKind::Unsupported`]: the plugin has no `IMidiMapping2`;
    /// - the kind the plugin's `tresult` names, when the fill call does not answer `kResultOk`
    ///   ([`ErrorKind::Refused`] for `kResultFalse`);
    /// - [`ErrorKind::Malformed`]: the count is above 1,048,576 (2^20).
    ///
    /// An item is [`ErrorKind::Malformed`] when its parameter id is above `0x7FFFFFFF`, its bus
    /// index is negative, its channel is above 15 or its controller number is outside `0..130`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Direction;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::MIDI_MAPPING2);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.nth(2).ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mapping = plugin.midi_mapping().ok_or("no mapping")?;
    /// let found: Vec<_> = mapping.midi1_assignments(Direction::Input)?.collect::<Result<_, _>>()?;
    /// assert_eq!(found.len(), 2);
    /// assert_eq!(found[0].controller.get(), 1); // the modulation wheel
    /// # Ok(())
    /// # }
    /// ```
    pub fn midi1_assignments(&self, direction: Direction) -> Result<Midi1Assignments, Error> {
        let op = Call::MidiMapping;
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
        Ok(Midi1Assignments(map.into_iter()))
    }

    /// Returns every MIDI 2.0 controller assignment for `direction`
    /// (`getMidi2ControllerAssignments`).
    ///
    /// It behaves as [`midi1_assignments`](Self::midi1_assignments) does.
    ///
    /// # Errors
    ///
    /// As [`midi1_assignments`](Self::midi1_assignments), but an item cannot have a controller out
    /// of range.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Direction;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::MIDI_MAPPING2);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.nth(2).ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mapping = plugin.midi_mapping().ok_or("no mapping")?;
    /// let first = mapping.midi2_assignments(Direction::Input)?.next().ok_or("none")??;
    /// assert!(first.controller.registered());
    /// assert_eq!((first.controller.bank(), first.controller.index()), (1, 2));
    /// // The plugin assigns nothing to what it sends out.
    /// assert_eq!(mapping.midi2_assignments(Direction::Output)?.len(), 0);
    /// # Ok(())
    /// # }
    /// ```
    pub fn midi2_assignments(&self, direction: Direction) -> Result<Midi2Assignments, Error> {
        let op = Call::MidiMapping;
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
        Ok(Midi2Assignments(map.into_iter()))
    }
}

/// An iterator over MIDI 1.0 assignments, from [`PluginMidiMapping::midi1_assignments`].
///
/// It owns its items and borrows nothing.
#[derive(Clone)]
pub struct Midi1Assignments(std::vec::IntoIter<Midi1ControllerParamIDAssignment>);

impl fmt::Debug for Midi1Assignments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Midi1Assignments")
            .field("left", &self.0.len())
            .finish()
    }
}

impl Iterator for Midi1Assignments {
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

impl ExactSizeIterator for Midi1Assignments {}
impl FusedIterator for Midi1Assignments {}

/// An iterator over MIDI 2.0 assignments, from [`PluginMidiMapping::midi2_assignments`].
///
/// It owns its items and borrows nothing.
#[derive(Clone)]
pub struct Midi2Assignments(std::vec::IntoIter<Midi2ControllerParamIDAssignment>);

impl fmt::Debug for Midi2Assignments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Midi2Assignments")
            .field("left", &self.0.len())
            .finish()
    }
}

impl Iterator for Midi2Assignments {
    type Item = Result<Midi2Assignment, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let a = self.0.next()?;
        Some((|| {
            Ok(Midi2Assignment {
                param: param_of(a.pId)?,
                bus: bus_of(a.busIndex)?,
                channel: channel_of(a.channel)?,
                controller: Midi2Controller::from_raw(a.controller),
            })
        })())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for Midi2Assignments {}
impl FusedIterator for Midi2Assignments {}

/// "MIDI learn": the user moves a knob on a controller, and the plugin binds it to a setting.
///
/// For that, the host must tell the plugin what the player is moving. Ask with
/// [`Plugin::midi_learn`](crate::Plugin::midi_learn), which returns `None` for a plugin that cannot
/// learn.
///
/// # Examples
///
/// Pass each controller the player moves on to the plugin:
///
/// ```
/// use tutti_vst3::{BusChannel, CtrlNumber};
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::MIDI_LEARN);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// let mut learn = plugin.midi_learn().ok_or("cannot learn")?;
/// let wheel = CtrlNumber::new(1).ok_or("controller")?;
/// // `true`: the plugin took the move to learn from.
/// assert!(learn.live_input(0, BusChannel::new(0), wheel)?);
/// # Ok(())
/// # }
/// ```
///
/// After it learns, the plugin raises
/// [`RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED`](crate::RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED).
/// Ask [`PluginMidiMapping`] for the assignments again then.
///
/// A failed call says "send live MIDI input to the plugin".
///
/// # Specification
///
/// `IMidiLearn` (`ivstmidilearn.h`) and `IMidiLearn2` (`ivstmidimapping2.h`). Every call is
/// `[UI-thread & (Initialized | Connected)]`, and the view is `!Send`. Every state of the plugin
/// offers it.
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

    /// Returns whether the plugin has `IMidiLearn2`, which a MIDI 2.0 host uses first.
    #[must_use]
    pub fn has_midi2(&self) -> bool {
        self.current.is_some()
    }

    /// Tells the plugin that the player moved a controller (`onLiveMIDIControllerInput`).
    ///
    /// Returns `true` when the plugin took the input to learn from. It returns `false` when it did
    /// not (`kResultFalse`: it is not learning, or wants another channel), which is the answer to
    /// most live input.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Unsupported`]: the plugin has no `IMidiLearn`.
    /// - [`ErrorKind::InvalidInput`]: `bus` or `channel` does not fit.
    /// - The kind the plugin's `tresult` names, for any answer but `kResultOk` and `kResultFalse`
    ///   ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`).
    ///
    /// See [`PluginMidiLearn`] for an example.
    pub fn live_input(
        &mut self,
        bus: usize,
        channel: BusChannel,
        controller: CtrlNumber,
    ) -> Result<bool, Error> {
        let op = Call::MidiLearn;
        let legacy = self
            .legacy
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiLearn"))?;
        let (bus, channel) = (bus_index(op, bus)?, channel_raw(op, channel)?);
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { legacy.onLiveMIDIControllerInput(bus, channel, controller.get()) };
        learned(op, r, "the plugin refused the live MIDI controller input")
    }

    /// Tells the plugin of live MIDI 1.0 controller input (`onLiveMidi1ControllerInput`).
    ///
    /// Returns `true` or `false` as [`live_input`](Self::live_input) does.
    ///
    /// # Errors
    ///
    /// As [`live_input`](Self::live_input), with `IMidiLearn2` as the interface needed. A
    /// [`MidiChannel`] always fits.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_midi1::MidiChannel;
    /// use tutti_vst3::{CtrlNumber, Midi2Controller};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::MIDI_LEARN2);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.nth(2).ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut learn = plugin.midi_learn().ok_or("cannot learn")?;
    /// let channel = MidiChannel::new(0).ok_or("channel")?;
    /// assert!(learn.live_midi1(0, channel, CtrlNumber::AFTER_TOUCH)?);
    /// let cutoff = Midi2Controller::from_parts(0, true, 74).ok_or("controller")?;
    /// assert!(learn.live_midi2(0, channel, cutoff)?);
    /// # Ok(())
    /// # }
    /// ```
    pub fn live_midi1(
        &mut self,
        bus: usize,
        channel: MidiChannel,
        controller: CtrlNumber,
    ) -> Result<bool, Error> {
        let op = Call::MidiLearn;
        let current = self
            .current
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiLearn2"))?;
        let bus = bus_index(op, bus)?;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { current.onLiveMidi1ControllerInput(bus, channel.get(), controller.get()) };
        learned(
            op,
            r,
            "the plugin refused the live MIDI 1.0 controller input",
        )
    }

    /// Tells the plugin of live MIDI 2.0 controller input (`onLiveMidi2ControllerInput`).
    ///
    /// The controller is passed by value, 2 bytes as the header lays it out.
    ///
    /// # Errors
    ///
    /// As [`live_midi1`](Self::live_midi1).
    ///
    /// See [`live_midi1`](Self::live_midi1) for an example.
    pub fn live_midi2(
        &mut self,
        bus: usize,
        channel: MidiChannel,
        controller: Midi2Controller,
    ) -> Result<bool, Error> {
        let op = Call::MidiLearn;
        let current = self
            .current
            .as_ref()
            .ok_or_else(|| no_interface(op, "the plugin has no IMidiLearn2"))?;
        let bus = bus_index(op, bus)?;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { current.onLiveMidi2ControllerInput(bus, channel.get(), controller.raw()) };
        learned(
            op,
            r,
            "the plugin refused the live MIDI 2.0 controller input",
        )
    }
}

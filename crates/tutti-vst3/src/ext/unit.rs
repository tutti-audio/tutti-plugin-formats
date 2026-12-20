//! `ivstunits.h`: the units a plugin is built of, the programs it offers and the data they carry.
//!
//! A plugin with more than one voice, part or section describes its structure as **units**: a tree whose root
//! is the component itself (id 0). A unit may use a **program list**, a named list of programs, and each
//! program has a name and optionally attributes and pitch names (a drum kit names its keys). Parameters belong
//! to units ([`ParamInfo::unit`](crate::ext::controller::ParamInfo::unit)), and a parameter flagged as
//! a program change selects the program of its unit's list.
//!
//! # Using it
//!
//! 1. [`Plugin::units`](crate::plugin::Plugin::units) gives [`PluginUnits`], `None` when the plugin's
//!    controller has no `IUnitInfo`. [`units`](PluginUnits::units) and [`program_lists`](PluginUnits::program_lists)
//!    list the tree and the lists; [`programs`](PluginUnits::programs) lists the programs of one list.
//!    A table is an iterator that knows its length. The count is read once, and each item is asked for when the
//!    iterator reaches it: an item that breaks a rule, or that the plugin declines (its table shrank since it
//!    counted), is that item's `Err` and the walk goes on to the next index. Only a count that is not a count is
//!    the end of the walk, after one `Err` item.
//! 2. [`select`](PluginUnits::select) tells the plugin which unit the host shows; [`selected`](PluginUnits::selected)
//!    asks. [`by_bus`](PluginUnits::by_bus) asks which unit a bus channel belongs to.
//! 3. [`Plugin::program_data`](crate::plugin::Plugin::program_data) and
//!    [`Plugin::unit_data`](crate::plugin::Plugin::unit_data) save and load the data of one program or unit
//!    into the app's writers and readers, and [`PluginUnits::set_program_data`] sends a preset to the
//!    destination its list or unit names.
//!
//! # What the host must do
//!
//! The plugin tells the host what changed through `IUnitHandler` and `IUnitHandler2`, which the binding
//! implements when the app offers [`HostExtensions::UNIT_HANDLER`](crate::host::HostExtensions::UNIT_HANDLER):
//!
//! - `notifyUnitSelection` is [`Notices::unit`](crate::host::Notices::unit), the latest unit the plugin selected;
//! - `notifyProgramListChange` is [`Changed::PROGRAM_LIST`](crate::host::Changed::PROGRAM_LIST) and an ordered
//!   [`HostEvent::ProgramListChange`](crate::host::HostEvent::ProgramListChange) naming the list and the program
//!   (or all of them): read the list again;
//! - `notifyUnitByBusChange` is [`Changed::UNIT_BY_BUS`](crate::host::Changed::UNIT_BY_BUS): ask
//!   [`by_bus`](PluginUnits::by_bus) again.
//!
//! The host promises, by offering the flag, to act on them.
//!
//! # Values from the plugin
//!
//! A record is checked as the SDK's validator checks it (`testsuite/unit/`), and never repaired: an
//! [`ErrorKind::Malformed`] error says the plugin broke the header. A unit has a non-negative id, no other unit
//! has it, a parent that is not itself, a program list id not below `-1`, and a name unless it is the root;
//! the unit without a parent is the root and its id is 0 (the header's `kNoParentUnitId` is "for the root unit";
//! the SDK's validator does not check this one, the binding does). A table the plugin counts as negative, or the units
//! as zero (the root is the component itself, so "getUnitCount must return 1 at least"), is one
//! `Err` item. A program list has a non-negative, unique id, a name and a count that is not negative; a program
//! has a name.
//!
//! # Errors
//!
//! Every call fails with [`Operation::Units`], [`Operation::Programs`], [`Operation::ProgramDataSave`] or
//! [`Operation::ProgramDataLoad`]. [`ErrorKind::Refused`] is the plugin's answer `kResultFalse`,
//! `kInvalidArgument` or `kInternalError` where the call expects `kResultOk`; the kind follows the answer
//! ([`ErrorKind::Unsupported`] for `kNoInterface` and `kNotImplemented`, [`ErrorKind::WrongState`] for
//! `kNotInitialized`, [`ErrorKind::OutOfMemory`] for `kOutOfMemory`, `Malformed` for a code no header
//! defines), and the `tresult` stays on the error. [`ErrorKind::Malformed`] is also the plugin breaking a rule,
//! [`ErrorKind::InvalidInput`] the app's argument (an index that does not fit an `int32`, a text with a NUL, a
//! blob over [`MAX_PROGRAM_DATA_LEN`]), [`ErrorKind::Io`] and [`ErrorKind::Panicked`] the app's reader or
//! writer, and [`ErrorKind::NotFound`] a list the plugin does not have.
//!
//! # Examples
//!
//! The programs of every list:
//!
//! ```no_run
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn program_names(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_vst3::Error> {
//!     let Some(units) = plugin.units() else { return Ok(Vec::new()) };
//!     let mut names = Vec::new();
//!     for list in units.program_lists() {
//!         let list = list?;
//!         for program in units.programs(list.id)? {
//!             names.push(format!("{}: {}", list.name, program?.name));
//!         }
//!     }
//!     Ok(names)
//! }
//! # let _ = program_names;
//! ```
//!
//! A unit that breaks a rule is that item's `Err`; the walk goes on and `len()` stays the plugin's count:
//!
//! ```no_run
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn unit_names(plugin: &mut Plugin<Inactive>) -> Vec<String> {
//!     let Some(units) = plugin.units() else { return Vec::new() };
//!     units.units().filter_map(Result::ok).map(|unit| unit.name).collect()
//! }
//! # let _ = unit_names;
//! ```
//!
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::NotFound`]: crate::ErrorKind::NotFound
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`ErrorKind::WrongState`]: crate::ErrorKind::WrongState
//! [`ErrorKind::OutOfMemory`]: crate::ErrorKind::OutOfMemory
//! [`ErrorKind::Io`]: crate::ErrorKind::Io
//! [`ErrorKind::Panicked`]: crate::ErrorKind::Panicked
//! [`Operation::Units`]: crate::Operation::Units
//! [`Operation::Programs`]: crate::Operation::Programs
//! [`Operation::ProgramDataSave`]: crate::Operation::ProgramDataSave
//! [`Operation::ProgramDataLoad`]: crate::Operation::ProgramDataLoad

use std::collections::HashSet;
use std::ffi::CString;
use std::fmt;
use std::io::{Read, Seek, Write};
use std::marker::PhantomData;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IProgramListData, IProgramListDataTrait, IUnitData, IUnitDataTrait, IUnitInfo, IUnitInfoTrait,
    ProgramListInfo as RawList, String128, UnitInfo as RawUnit,
};
use tutti_vst3_sys::Steinberg::tresult;

use crate::bus::{Direction, MediaType};
use crate::error::{Error, ErrorKind, Operation};
use crate::events::BusChannel;
use crate::ext::io::{self, Reasons};
use crate::ext::walk::{MAX_ITEMS, Reader, Source, checked_count, index_raw, walk_type};
use crate::id::{ProgramListId, UnitId};
use crate::plugin::{Main, Parts, direction_raw, media_raw};
use crate::text::field;
use crate::tresult::{Reading, only_ok, read, refusal};

mod values;

pub use values::{attributes, musical_character, musical_instrument, musical_style};

/// The most bytes of one program's or unit's data a call reads from the app's reader: 16 MiB. A preset is
/// small next to a state (`MAX_BLOB_LEN`, 256 MiB), and the reader is read to memory before the plugin is called.
pub const MAX_PROGRAM_DATA_LEN: usize = 16 << 20;

/// A unit of the plugin (`UnitInfo`): a node of its structure tree.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UnitInfo {
    /// The unit's id; the root unit is [`UnitId::ROOT`].
    pub id: UnitId,
    /// The unit it is a child of; `None` for the root (`kNoParentUnitId`).
    pub parent: Option<UnitId>,
    /// The unit's name: empty only for the root.
    pub name: String,
    /// The program list the unit uses; `None` when it has no programs (`kNoProgramListId`).
    pub program_list: Option<ProgramListId>,
}

impl UnitInfo {
    /// A unit `id` called `name`, with no parent and no program list.
    #[must_use]
    pub fn new(id: UnitId, name: impl Into<String>) -> Self {
        Self {
            id,
            parent: None,
            name: name.into(),
            program_list: None,
        }
    }

    /// The unit as a child of `parent`.
    #[must_use]
    pub fn with_parent(mut self, parent: Option<UnitId>) -> Self {
        self.parent = parent;
        self
    }

    /// The unit using the program list `program_list`.
    #[must_use]
    pub fn with_program_list(mut self, program_list: Option<ProgramListId>) -> Self {
        self.program_list = program_list;
        self
    }
}

/// A list of programs (`ProgramListInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProgramListInfo {
    /// The list's id.
    pub id: ProgramListId,
    /// The list's name.
    pub name: String,
    /// How many programs the list has.
    pub program_count: u32,
}

impl ProgramListInfo {
    /// A list `id` called `name` with `program_count` programs.
    #[must_use]
    pub fn new(id: ProgramListId, name: impl Into<String>, program_count: u32) -> Self {
        Self {
            id,
            name: name.into(),
            program_count,
        }
    }
}

/// A program of a list: its place in the list and its name (`getProgramName`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProgramInfo {
    /// The program's index in its list: the identity of a program is its list and its index.
    pub index: u32,
    /// The program's name.
    pub name: String,
}

impl ProgramInfo {
    /// The program `index` called `name`.
    #[must_use]
    pub fn new(index: u32, name: impl Into<String>) -> Self {
        Self {
            index,
            name: name.into(),
        }
    }
}

const UNIT_REASON: &str = "the plugin has no unit for an index below its count";
const LIST_REASON: &str = "the plugin has no program list for an index below its count";
const PROGRAM_REASON: &str = "the plugin has no name for a program below its list's count";

fn units_malformed(reason: &'static str) -> Error {
    Error::malformed(Operation::Units, reason)
}

fn programs_malformed(reason: &'static str) -> Error {
    Error::malformed(Operation::Programs, reason)
}

fn decode_unit(raw: &RawUnit) -> Result<UnitInfo, Error> {
    let op = Operation::Units;
    let id = UnitId::new(raw.id).ok_or_else(|| units_malformed("a unit's id is negative"))?;
    let parent = match raw.parentUnitId {
        -1 => None,
        n => Some(UnitId::new(n).ok_or_else(|| units_malformed("a unit's parent id is below -1"))?),
    };
    if parent == Some(id) {
        return Err(units_malformed("a unit is its own parent"));
    }
    if parent.is_none() && id != UnitId::ROOT {
        return Err(units_malformed(
            "the unit without a parent is the root, whose id is 0",
        ));
    }
    let program_list = match raw.programListId {
        -1 => None,
        n => Some(
            ProgramListId::new(n)
                .ok_or_else(|| units_malformed("a unit's program list id is below -1"))?,
        ),
    };
    let name = field(&raw.name, op, "a unit's name is not text")?;
    if name.is_empty() && id != UnitId::ROOT {
        return Err(units_malformed("a unit other than the root has no name"));
    }
    Ok(UnitInfo {
        id,
        parent,
        name,
        program_list,
    })
}

fn decode_list(raw: &RawList) -> Result<ProgramListInfo, Error> {
    let op = Operation::Programs;
    let id = ProgramListId::new(raw.id)
        .ok_or_else(|| programs_malformed("a program list's id is negative"))?;
    let name = field(&raw.name, op, "a program list's name is not text")?;
    if name.is_empty() {
        return Err(programs_malformed("a program list has no name"));
    }
    let program_count = u32::try_from(raw.programCount)
        .map_err(|_| programs_malformed("a program list has a negative program count"))?;
    Ok(ProgramListInfo {
        id,
        name,
        program_count,
    })
}

walk_type! {
    /// The units of a [`PluginUnits`]: see [`PluginUnits::units`].
    Units over PluginUnits with HashSet<UnitId> => UnitInfo
}

impl<C: Main> Source for Reader<'_, PluginUnits<'_, C>, HashSet<UnitId>> {
    type Item = UnitInfo;

    fn read(&mut self, index: usize) -> Result<UnitInfo, Error> {
        let unit = decode_unit(&self.view.unit_raw(index)?)?;
        if !self.state.insert(unit.id) {
            return Err(units_malformed("two units have the same id"));
        }
        Ok(unit)
    }
}

walk_type! {
    /// The program lists of a [`PluginUnits`]: see [`PluginUnits::program_lists`].
    ProgramLists over PluginUnits with HashSet<ProgramListId> => ProgramListInfo
}

impl<C: Main> Source for Reader<'_, PluginUnits<'_, C>, HashSet<ProgramListId>> {
    type Item = ProgramListInfo;

    fn read(&mut self, index: usize) -> Result<ProgramListInfo, Error> {
        let list = decode_list(&self.view.list_raw(index)?)?;
        if !self.state.insert(list.id) {
            return Err(programs_malformed("two program lists have the same id"));
        }
        Ok(list)
    }
}

walk_type! {
    /// The programs of one list of a [`PluginUnits`]: see [`PluginUnits::programs`].
    Programs over PluginUnits with ProgramListId => ProgramInfo
}

impl<C: Main> Source for Reader<'_, PluginUnits<'_, C>, ProgramListId> {
    type Item = ProgramInfo;

    fn read(&mut self, index: usize) -> Result<ProgramInfo, Error> {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        let name = self.view.name_raw(self.state, index)?;
        if name.is_empty() {
            return Err(programs_malformed("a program has no name"));
        }
        Ok(ProgramInfo::new(index, name))
    }
}

/// The units and programs of the plugin (`IUnitInfo`): the view [`Plugin::units`](crate::plugin::Plugin::units)
/// gives. The module docs are the guide.
///
/// Every call is `[UI-thread & (Initialized | Connected)]`, and the view is `!Send`.
pub struct PluginUnits<'a, C> {
    parts: Parts<'a>,
    info: ComPtr<IUnitInfo>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginUnits<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginUnits")
            .field("plugin", &self.parts.shared.id)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginUnits<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            info: parts.controller?.cast::<IUnitInfo>()?,
            parts,
            _context: PhantomData,
        })
    }

    fn unit_count(&self) -> Result<usize, &'static str> {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query on the main thread.
        let count = unsafe { self.info.getUnitCount() };
        match checked_count(
            i64::from(count),
            MAX_ITEMS,
            "the plugin counted more units than a host lists",
        )? {
            0 => Err(
                "the plugin counted no units, though the root unit is the component itself (getUnitCount is 1 at least)",
            ),
            n => Ok(n),
        }
    }

    fn unit_raw(&self, index: usize) -> Result<RawUnit, Error> {
        let index = index_raw(Operation::Units, u32::try_from(index).unwrap_or(u32::MAX))?;
        // SAFETY: an all-zero `UnitInfo` is valid plain data.
        let mut raw: RawUnit = unsafe { std::mem::zeroed() };
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `raw` is the plugin's out-parameter.
        let r = unsafe { self.info.getUnitInfo(index, &mut raw) };
        match read(r) {
            Reading::Ok => Ok(raw),
            _ => Err(refusal(Operation::Units, r, UNIT_REASON)),
        }
    }

    /// The units, in the plugin's order, as owned copies.
    ///
    /// The iterator knows its length (`getUnitCount`, read once), is fused and clones, and checks each record
    /// (see the [module docs](self#values-from-the-plugin)). An item that fails is that item's `Err` and the
    /// walk goes on, so `len()` stays the count; a caller that wants every readable unit skips the errors
    /// (`filter_map(Result::ok)`).
    ///
    /// # Errors
    ///
    /// An item is [`ErrorKind::Malformed`] when the count is negative, above 1,048,576 (2^20) or zero (one item,
    /// then the end), or the unit's id is negative or an earlier unit's, its parent is below `-1` or itself,
    /// its program list id is below `-1`, its name is not text or empty (the root's may be empty), or it has
    /// no parent and an id other than 0; [`ErrorKind::Refused`] when the plugin answers other than `kResultOk`
    /// for an index below its count.
    #[must_use]
    pub fn units(&self) -> Units<'_, 'a, C> {
        Units::new(Operation::Units, self.unit_count(), self, HashSet::new())
    }

    /// The unit `id`, found by a scan; `None` when the plugin has none. A unit whose record cannot be read is
    /// skipped.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the count is negative, above 1,048,576 (2^20) or zero, or the unit found is
    /// malformed.
    pub fn unit(&self, id: UnitId) -> Result<Option<UnitInfo>, Error> {
        let count = self.unit_count().map_err(units_malformed)?;
        for index in 0..count {
            if let Ok(raw) = self.unit_raw(index)
                && raw.id == id.get()
            {
                return decode_unit(&raw).map(Some);
            }
        }
        Ok(None)
    }

    fn list_count(&self) -> Result<usize, &'static str> {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        let count = unsafe { self.info.getProgramListCount() };
        checked_count(
            i64::from(count),
            MAX_ITEMS,
            "the plugin counted more program lists than a host lists",
        )
    }

    fn list_raw(&self, index: usize) -> Result<RawList, Error> {
        let index = index_raw(
            Operation::Programs,
            u32::try_from(index).unwrap_or(u32::MAX),
        )?;
        // SAFETY: an all-zero `ProgramListInfo` is valid plain data.
        let mut raw: RawList = unsafe { std::mem::zeroed() };
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `raw` is the plugin's out-parameter.
        let r = unsafe { self.info.getProgramListInfo(index, &mut raw) };
        match read(r) {
            Reading::Ok => Ok(raw),
            _ => Err(refusal(Operation::Programs, r, LIST_REASON)),
        }
    }

    /// The program lists, in the plugin's order, as owned copies; the iterator is the same shape as
    /// [`units`](Self::units).
    ///
    /// # Errors
    ///
    /// An item is [`ErrorKind::Malformed`] when the count is negative or above 1,048,576 (2^20) (one item, then the
    /// end), or the list's id is negative or an earlier list's, its name is not text or empty, or its program
    /// count is negative; [`ErrorKind::Refused`] when the plugin answers other than `kResultOk` for an index
    /// below its count.
    #[must_use]
    pub fn program_lists(&self) -> ProgramLists<'_, 'a, C> {
        ProgramLists::new(Operation::Programs, self.list_count(), self, HashSet::new())
    }

    /// The program list `id`, found by a scan; `None` when the plugin has none.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the count is negative or above 1,048,576 (2^20), or the list found is
    /// malformed.
    pub fn program_list(&self, id: ProgramListId) -> Result<Option<ProgramListInfo>, Error> {
        let count = self.list_count().map_err(programs_malformed)?;
        for index in 0..count {
            if let Ok(raw) = self.list_raw(index)
                && raw.id == id.get()
            {
                return decode_list(&raw).map(Some);
            }
        }
        Ok(None)
    }

    /// The programs of the list `list`: one item per program, the length the list's `program_count`.
    ///
    /// Each item is read when it is asked for. The count is a snapshot: a plugin whose list shrank answers
    /// `kResultFalse` for an index it counted, and that item is an `Err`; the walk goes on.
    ///
    /// # Errors
    ///
    /// The call fails with [`ErrorKind::NotFound`] when the plugin has no such list, and with
    /// [`ErrorKind::Malformed`] as [`program_list`](Self::program_list) does. A list counting more than 1,048,576
    /// (2^20) programs gives an iterator of one [`ErrorKind::Malformed`] item and the end. An item is
    /// [`ErrorKind::Refused`] (or the kind the answer names) when the plugin answers other than `kResultOk`,
    /// and [`ErrorKind::Malformed`] when the name is not text or empty.
    pub fn programs(&self, list: ProgramListId) -> Result<Programs<'_, 'a, C>, Error> {
        let info = self.program_list(list)?.ok_or_else(|| {
            Error::new(
                Operation::Programs,
                ErrorKind::NotFound,
                "the plugin has no such program list",
            )
        })?;
        let count = checked_count(
            i64::from(info.program_count),
            MAX_ITEMS,
            "a program list counted more programs than a host lists",
        );
        Ok(Programs::new(Operation::Programs, count, self, list))
    }

    /// `getProgramName`: the plugin's answer and the text it wrote.
    fn name_call(&self, list: ProgramListId, index: u32) -> Result<(tresult, String128), Error> {
        let index = index_raw(Operation::Programs, index)?;
        let mut name: String128 = [0; 128];
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `name` is the plugin's out-parameter.
        let r = unsafe { self.info.getProgramName(list.get(), index, &mut name) };
        Ok((r, name))
    }

    /// The name of a program of a table the plugin counted: any answer but `kResultOk` is its refusal.
    fn name_raw(&self, list: ProgramListId, index: u32) -> Result<String, Error> {
        let op = Operation::Programs;
        let (r, name) = self.name_call(list, index)?;
        match read(r) {
            Reading::Ok => field(&name, op, "a program's name is not text"),
            _ => Err(refusal(op, r, PROGRAM_REASON)),
        }
    }

    /// The name of the program `index` of the list `list` (`getProgramName`); `None` when the plugin answers
    /// `kResultFalse` or `kNotImplemented` (no such program). An empty name is returned as it is.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an index that does not fit an `int32`; [`ErrorKind::Refused`] for any
    /// other answer but `kResultOk`; [`ErrorKind::Malformed`] for text that is not text.
    pub fn program_name(&self, list: ProgramListId, index: u32) -> Result<Option<String>, Error> {
        let op = Operation::Programs;
        let (r, name) = self.name_call(list, index)?;
        match read(r) {
            Reading::Ok => field(&name, op, "a program's name is not text").map(Some),
            Reading::False | Reading::NotImplemented => Ok(None),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to give the program's name",
            )),
        }
    }

    /// The value of the attribute `attribute` of a program (`getProgramInfo`): the keys are
    /// [`attributes`] (`PresetAttributes`), such as the instrument or the style. `None` when the plugin answers
    /// `kResultFalse` or `kNotImplemented`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an index that does not fit an `int32` or an attribute with a NUL (the
    /// plugin is not called); [`ErrorKind::Refused`] for any other answer but `kResultOk`;
    /// [`ErrorKind::Malformed`] for text that is not text.
    pub fn program_info(
        &self,
        list: ProgramListId,
        index: u32,
        attribute: &str,
    ) -> Result<Option<String>, Error> {
        let op = Operation::Programs;
        let index = index_raw(op, index)?;
        let attribute = CString::new(attribute)
            .map_err(|_| Error::new(op, ErrorKind::InvalidInput, "the attribute holds a NUL"))?;
        let mut value: String128 = [0; 128];
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `attribute` is NUL-terminated and `value` is the
        // plugin's out-parameter.
        let r = unsafe {
            self.info
                .getProgramInfo(list.get(), index, attribute.as_ptr(), &mut value)
        };
        match read(r) {
            Reading::Ok => field(&value, op, "a program's attribute is not text").map(Some),
            Reading::False | Reading::NotImplemented => Ok(None),
            _ => Err(refusal(op, r, "the plugin refused to give the attribute")),
        }
    }

    /// Whether the program has names for its pitches (`hasProgramPitchNames`: `kResultFalse` is no).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an index that does not fit an `int32`.
    pub fn has_pitch_names(&self, list: ProgramListId, index: u32) -> Result<bool, Error> {
        let index = index_raw(Operation::Programs, index)?;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        let r = unsafe { self.info.hasProgramPitchNames(list.get(), index) };
        Ok(read(r) == Reading::Ok)
    }

    /// The name the program gives the key `pitch` (`getProgramPitchName`); `None` when the plugin answers
    /// `kResultFalse` or `kNotImplemented`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an index that does not fit an `int32`; [`ErrorKind::Refused`] for any
    /// other answer but `kResultOk`; [`ErrorKind::Malformed`] for text that is not text.
    pub fn pitch_name(
        &self,
        list: ProgramListId,
        index: u32,
        pitch: NoteNumber,
    ) -> Result<Option<String>, Error> {
        let op = Operation::Programs;
        let index = index_raw(op, index)?;
        let mut name: String128 = [0; 128];
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `name` is the plugin's out-parameter.
        let r = unsafe {
            self.info
                .getProgramPitchName(list.get(), index, i16::from(pitch.get()), &mut name)
        };
        match read(r) {
            Reading::Ok => field(&name, op, "a pitch name is not text").map(Some),
            Reading::False | Reading::NotImplemented => Ok(None),
            _ => Err(refusal(op, r, "the plugin refused to give the pitch name")),
        }
    }

    /// The unit the plugin has selected (`getSelectedUnit`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the id is negative: a plugin always has a selected unit, the root at
    /// least.
    pub fn selected(&self) -> Result<UnitId, Error> {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        let raw = unsafe { self.info.getSelectedUnit() };
        UnitId::new(raw).ok_or_else(|| units_malformed("the selected unit's id is negative"))
    }

    /// Selects the unit `unit` (`selectUnit`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin does not answer `kResultOk`.
    pub fn select(&mut self, unit: UnitId) -> Result<(), Error> {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { self.info.selectUnit(unit.get()) };
        only_ok(Operation::Units, r, "the plugin refused to select the unit")
    }

    /// The unit a channel of a bus belongs to (`getUnitByBus`), where the relation is unambiguous; `None` when
    /// the plugin answers `kResultFalse` or `kNotImplemented`. Mainly for the MIDI channels of an event input.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a bus index that does not fit an `int32`;
    /// [`ErrorKind::Malformed`] when the unit's id is negative; [`ErrorKind::Refused`] for any other answer
    /// but `kResultOk`.
    pub fn by_bus(
        &self,
        media: MediaType,
        direction: Direction,
        bus: u32,
        channel: BusChannel,
    ) -> Result<Option<UnitId>, Error> {
        let op = Operation::Units;
        let bus = index_raw(op, bus)?;

        let mut unit = 0;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `unit` is the plugin's out-parameter.
        let r = unsafe {
            self.info.getUnitByBus(
                media_raw(media) as _,
                direction_raw(direction) as _,
                bus,
                i32::from(channel.raw()),
                &mut unit,
            )
        };
        match read(r) {
            Reading::Ok => UnitId::new(unit)
                .map(Some)
                .ok_or_else(|| units_malformed("a bus channel's unit id is negative")),
            Reading::False | Reading::NotImplemented => Ok(None),
            _ => Err(refusal(op, r, "the plugin refused to name the bus's unit")),
        }
    }

    /// Sends a preset to the program `index` of the list `list` (`setUnitProgramData`): the plugin reads it
    /// through its `IProgramListData`. `data` is read to its end, once, before the plugin is called, and
    /// replayed from memory.
    ///
    /// # Errors
    ///
    /// With [`Operation::ProgramDataLoad`], [`ErrorKind::InvalidInput`] for an index that does not fit an `int32` or a
    /// blob over [`MAX_PROGRAM_DATA_LEN`]; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for the reader (the
    /// plugin is not called); [`ErrorKind::Malformed`] when the plugin misuses the stream;
    /// [`ErrorKind::Refused`] (or the kind the answer names) for any answer but `kResultOk`.
    pub fn set_program_data(
        &mut self,
        list: ProgramListId,
        index: u32,
        data: &mut dyn Read,
    ) -> Result<(), Error> {
        let index = index_raw(Operation::ProgramDataLoad, index)?;
        self.send_data(list.get(), index, data)
    }

    /// Sends a preset to the unit `unit` (`setUnitProgramData` with a program index below zero): the plugin
    /// reads it through its `IUnitData`.
    ///
    /// # Errors
    ///
    /// As [`set_program_data`](Self::set_program_data), without the index.
    pub fn set_unit_data(&mut self, unit: UnitId, data: &mut dyn Read) -> Result<(), Error> {
        self.send_data(unit.get(), -1, data)
    }

    fn send_data(&self, destination: i32, index: i32, data: &mut dyn Read) -> Result<(), Error> {
        io::load(
            &self.parts,
            Operation::ProgramDataLoad,
            LOAD_REASONS,
            TOO_LONG,
            data,
            |raw| {
                // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread; `raw` is a live
                // stream for the length of the call.
                unsafe { self.info.setUnitProgramData(destination, index, raw) }
            },
        )
    }
}

const SAVE_REASONS: Reasons = (
    "the writer failed while the plugin saved the data",
    "the writer panicked while the plugin saved the data",
    "the plugin refused to save the data",
);
const LOAD_REASONS: Reasons = (
    "the reader failed while the plugin loaded the data",
    "the reader panicked while the plugin loaded the data",
    "the plugin refused the data",
);
const TOO_LONG: &str = "the data is longer than MAX_PROGRAM_DATA_LEN";

/// The data of the programs of a list (`IProgramListData`, on the component): the view
/// [`Plugin::program_data`](crate::plugin::Plugin::program_data) gives.
///
/// Every call is `[UI-thread & (Initialized | Connected)]`, and the view is `!Send`.
pub struct PluginProgramData<'a, C> {
    parts: Parts<'a>,
    data: ComPtr<IProgramListData>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginProgramData<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginProgramData")
            .field("plugin", &self.parts.shared.id)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginProgramData<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            data: parts.component.cast::<IProgramListData>()?,
            parts,
            _context: PhantomData,
        })
    }

    /// Whether the list supports program data (`programDataSupported`: `kResultFalse` is no).
    #[must_use]
    pub fn supported(&self, list: ProgramListId) -> bool {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        read(unsafe { self.data.programDataSupported(list.get()) }) == Reading::Ok
    }

    /// Saves the data of the program `index` of the list `list` into `out` (`getProgramData`), from where
    /// `out` stands.
    ///
    /// # Errors
    ///
    /// With [`Operation::ProgramDataSave`], [`ErrorKind::InvalidInput`] for an index that does not fit an
    /// `int32`; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `out`; [`ErrorKind::Malformed`] when the plugin
    /// misuses the stream (a negative count, a null buffer, a call from another thread);
    /// [`ErrorKind::Refused`] (or the kind the answer names) for any answer but `kResultOk`.
    pub fn save(
        &self,
        list: ProgramListId,
        index: u32,
        out: &mut (impl Write + Seek),
    ) -> Result<(), Error> {
        let index = index_raw(Operation::ProgramDataSave, index)?;
        io::save(
            &self.parts,
            Operation::ProgramDataSave,
            SAVE_REASONS,
            out,
            |raw| {
                // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread; `raw` is a live
                // stream for the length of the call.
                unsafe { self.data.getProgramData(list.get(), index, raw) }
            },
        )
    }

    /// Loads the data of the program `index` of the list `list` from `data` (`setProgramData`), read to its
    /// end before the plugin is called.
    ///
    /// # Errors
    ///
    /// With [`Operation::ProgramDataLoad`], [`ErrorKind::InvalidInput`] for an index that does not fit an
    /// `int32` or a blob over [`MAX_PROGRAM_DATA_LEN`]; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for the
    /// reader (the plugin is not called); [`ErrorKind::Malformed`] when the plugin misuses the stream;
    /// [`ErrorKind::Refused`] (or the kind the answer names) for any answer but `kResultOk`.
    pub fn load(
        &mut self,
        list: ProgramListId,
        index: u32,
        data: &mut dyn Read,
    ) -> Result<(), Error> {
        let index = index_raw(Operation::ProgramDataLoad, index)?;
        io::load(
            &self.parts,
            Operation::ProgramDataLoad,
            LOAD_REASONS,
            TOO_LONG,
            data,
            |raw| {
                // SAFETY: as in `save`.
                unsafe { self.data.setProgramData(list.get(), index, raw) }
            },
        )
    }
}

/// The data of the units (`IUnitData`, on the component): the view
/// [`Plugin::unit_data`](crate::plugin::Plugin::unit_data) gives.
///
/// Every call is `[UI-thread & (Initialized | Connected)]`, and the view is `!Send`.
pub struct PluginUnitData<'a, C> {
    parts: Parts<'a>,
    data: ComPtr<IUnitData>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginUnitData<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginUnitData")
            .field("plugin", &self.parts.shared.id)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginUnitData<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            data: parts.component.cast::<IUnitData>()?,
            parts,
            _context: PhantomData,
        })
    }

    /// Whether the unit supports export and import of data (`unitDataSupported`: `kResultFalse` is no).
    #[must_use]
    pub fn supported(&self, unit: UnitId) -> bool {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        read(unsafe { self.data.unitDataSupported(unit.get()) }) == Reading::Ok
    }

    /// Saves the data of the unit `unit` into `out` (`getUnitData`).
    ///
    /// # Errors
    ///
    /// As [`PluginProgramData::save`], without the index.
    pub fn save(&self, unit: UnitId, out: &mut (impl Write + Seek)) -> Result<(), Error> {
        io::save(
            &self.parts,
            Operation::ProgramDataSave,
            SAVE_REASONS,
            out,
            |raw| {
                // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread; `raw` is a live
                // stream for the length of the call.
                unsafe { self.data.getUnitData(unit.get(), raw) }
            },
        )
    }

    /// Loads the data of the unit `unit` from `data` (`setUnitData`).
    ///
    /// # Errors
    ///
    /// As [`PluginProgramData::load`], without the index.
    pub fn load(&mut self, unit: UnitId, data: &mut dyn Read) -> Result<(), Error> {
        io::load(
            &self.parts,
            Operation::ProgramDataLoad,
            LOAD_REASONS,
            TOO_LONG,
            data,
            |raw| {
                // SAFETY: as in `save`.
                unsafe { self.data.setUnitData(unit.get(), raw) }
            },
        )
    }
}

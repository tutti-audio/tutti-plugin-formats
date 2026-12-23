use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IProgramListData, IProgramListDataTrait, IUnitData, IUnitDataTrait, IUnitInfo, IUnitInfoTrait,
    ProgramListInfo as RawList, String128, UnitInfo as RawUnit,
};
use tutti_vst3_sys::Steinberg::tresult;

use crate::bus::{Direction, MediaType};
use crate::error::{Call, Error, ErrorKind};
use crate::events::BusChannel;
use crate::ext::io::{self, Reasons};
use crate::ext::walk::{MAX_ITEMS, Reader, Source, checked_count, index_raw, walk_type};
use crate::id::{ProgramListId, UnitId};
use crate::plugin::{Main, Parts, direction_raw, media_raw};
use crate::text::field;
use crate::tresult::{Reading, only_ok, read, refusal};

/// The most bytes of one program's or unit's data a call reads from its reader: 16 MiB. A preset is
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

/// The units as a tree, to resolve the path of a unit: collected from [`PluginUnits::units`], so the plugin is
/// read once for any number of lookups. The empty tree (a plugin with no `IUnitInfo`) has the root alone.
///
/// Of two units with one id the first is kept.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{UnitId, UnitInfo, UnitTree};
///
/// let voices = UnitId::new(1).unwrap();
/// let tree: UnitTree = [
///     UnitInfo::new(UnitId::ROOT, "Synth"),
///     UnitInfo::new(voices, "Voices").with_parent(Some(UnitId::ROOT)),
/// ]
/// .into_iter()
/// .collect();
/// assert_eq!(tree.path(voices)?, ["Voices"]);
/// assert!(tree.path(UnitId::ROOT)?.is_empty());
/// # Ok::<(), tutti_vst3::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnitTree {
    units: HashMap<UnitId, UnitInfo>,
}

impl FromIterator<UnitInfo> for UnitTree {
    fn from_iter<I: IntoIterator<Item = UnitInfo>>(units: I) -> Self {
        let mut tree = Self::default();
        for unit in units {
            tree.units.entry(unit.id).or_insert(unit);
        }
        tree
    }
}

impl UnitTree {
    /// The names of the units from the root's child down to `unit`, outermost first. The root is the component
    /// itself (`IUnitInfo`), so its name, the plugin's own and optional, is not part of a path, and its path is
    /// empty.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when the tree has no unit `unit` other than the root; [`ErrorKind::Malformed`]
    /// when a unit on the way up has a parent the tree does not have or none at all, or the parents loop.
    pub fn path(&self, unit: UnitId) -> Result<Vec<&str>, Error> {
        let mut path = Vec::new();
        if unit == UnitId::ROOT {
            return Ok(path);
        }
        let mut at = self.units.get(&unit).ok_or_else(|| {
            Error::new(
                Call::Units,
                ErrorKind::NotFound,
                "the plugin has no unit with this id",
            )
        })?;
        // A chain longer than the tree has a unit twice.
        for _ in 0..self.units.len() {
            path.push(at.name.as_str());
            match at.parent {
                Some(UnitId::ROOT) => {
                    path.reverse();
                    return Ok(path);
                }
                Some(parent) => {
                    at = self.units.get(&parent).ok_or_else(|| {
                        units_malformed("a unit's parent is a unit the plugin does not have")
                    })?;
                }
                None => return Err(units_malformed("a unit other than the root has no parent")),
            }
        }
        Err(units_malformed("a unit's parents loop"))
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
    Error::malformed(Call::Units, reason)
}

fn programs_malformed(reason: &'static str) -> Error {
    Error::malformed(Call::Programs, reason)
}

fn decode_unit(raw: &RawUnit) -> Result<UnitInfo, Error> {
    let op = Call::Units;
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
    let op = Call::Programs;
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

/// The units and programs of the plugin (`IUnitInfo`): the view [`Plugin::units`](crate::Plugin::units)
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
        let index = index_raw(Call::Units, u32::try_from(index).unwrap_or(u32::MAX))?;
        // SAFETY: an all-zero `UnitInfo` is valid plain data.
        let mut raw: RawUnit = unsafe { std::mem::zeroed() };
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `raw` is the plugin's out-parameter.
        let r = unsafe { self.info.getUnitInfo(index, &mut raw) };
        match read(r) {
            Reading::Ok => Ok(raw),
            _ => Err(refusal(Call::Units, r, UNIT_REASON)),
        }
    }

    /// The units, in the plugin's order, as owned copies.
    ///
    /// The iterator knows its length (`getUnitCount`, read once), is fused and clones, and checks each record
    /// (see the [module docs](crate#values-from-the-plugin)). An item that fails is that item's `Err` and the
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
        Units::new(Call::Units, self.unit_count(), self, HashSet::new())
    }

    /// The unit `id`, found by a scan; a unit whose record cannot be read is
    /// skipped.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when the plugin has no unit with `id`; [`ErrorKind::Malformed`] when the count is negative, above 1,048,576 (2^20) or zero, or the unit found is
    /// malformed.
    pub fn unit(&self, id: UnitId) -> Result<UnitInfo, Error> {
        let count = self.unit_count().map_err(units_malformed)?;
        for index in 0..count {
            if let Ok(raw) = self.unit_raw(index)
                && raw.id == id.get()
            {
                return decode_unit(&raw);
            }
        }
        Err(Error::new(
            Call::Units,
            ErrorKind::NotFound,
            "the plugin has no unit with this id",
        ))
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
        let index = index_raw(Call::Programs, u32::try_from(index).unwrap_or(u32::MAX))?;
        // SAFETY: an all-zero `ProgramListInfo` is valid plain data.
        let mut raw: RawList = unsafe { std::mem::zeroed() };
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `raw` is the plugin's out-parameter.
        let r = unsafe { self.info.getProgramListInfo(index, &mut raw) };
        match read(r) {
            Reading::Ok => Ok(raw),
            _ => Err(refusal(Call::Programs, r, LIST_REASON)),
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
        ProgramLists::new(Call::Programs, self.list_count(), self, HashSet::new())
    }

    /// The program list `id`, found by a scan.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when the plugin has no list with `id`; [`ErrorKind::Malformed`] when the count is negative or above 1,048,576 (2^20), or the list found is
    /// malformed.
    pub fn program_list(&self, id: ProgramListId) -> Result<ProgramListInfo, Error> {
        let count = self.list_count().map_err(programs_malformed)?;
        for index in 0..count {
            if let Ok(raw) = self.list_raw(index)
                && raw.id == id.get()
            {
                return decode_list(&raw);
            }
        }
        Err(Error::new(
            Call::Programs,
            ErrorKind::NotFound,
            "the plugin has no program list with this id",
        ))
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
        let info = self.program_list(list)?;
        let count = checked_count(
            i64::from(info.program_count),
            MAX_ITEMS,
            "a program list counted more programs than a host lists",
        );
        Ok(Programs::new(Call::Programs, count, self, list))
    }

    /// `getProgramName`: the plugin's answer and the text it wrote.
    fn name_call(&self, list: ProgramListId, index: u32) -> Result<(tresult, String128), Error> {
        let index = index_raw(Call::Programs, index)?;
        let mut name: String128 = [0; 128];
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `name` is the plugin's out-parameter.
        let r = unsafe { self.info.getProgramName(list.get(), index, &mut name) };
        Ok((r, name))
    }

    /// The name of a program of a table the plugin counted: any answer but `kResultOk` is its refusal.
    fn name_raw(&self, list: ProgramListId, index: u32) -> Result<String, Error> {
        let op = Call::Programs;
        let (r, name) = self.name_call(list, index)?;
        match read(r) {
            Reading::Ok => field(&name, op, "a program's name is not text"),
            _ => Err(refusal(op, r, PROGRAM_REASON)),
        }
    }

    /// The name of the program `index` of the list `list` (`getProgramName`); the plugin answers
    /// `kResultFalse` or `kNotImplemented` for no such program (an error). An empty name is returned as it is.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an index that does not fit an `int32`; [`ErrorKind::Refused`] for any
    /// other answer but `kResultOk`; [`ErrorKind::Malformed`] for text that is not text.
    pub fn program_name(&self, list: ProgramListId, index: u32) -> Result<String, Error> {
        let op = Call::Programs;
        let (r, name) = self.name_call(list, index)?;
        match read(r) {
            Reading::Ok => field(&name, op, "a program's name is not text"),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused to give the program's name",
            )),
        }
    }

    /// The value of the attribute `attribute` of a program (`getProgramInfo`): the keys are
    /// [`preset_attribute`](crate::preset_attribute) (`PresetAttributes`), such as the instrument or the style. The plugin answers
    /// `kResultFalse` or `kNotImplemented` when it has no value (an error).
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
    ) -> Result<String, Error> {
        let op = Call::Programs;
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
            Reading::Ok => field(&value, op, "a program's attribute is not text"),
            _ => Err(refusal(op, r, "the plugin refused to give the attribute")),
        }
    }

    /// Whether the program has names for its pitches (`hasProgramPitchNames`: `kResultFalse` is no).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an index that does not fit an `int32`.
    pub fn has_pitch_names(&self, list: ProgramListId, index: u32) -> Result<bool, Error> {
        let index = index_raw(Call::Programs, index)?;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        let r = unsafe { self.info.hasProgramPitchNames(list.get(), index) };
        Ok(read(r) == Reading::Ok)
    }

    /// The name the program gives the key `pitch` (`getProgramPitchName`); The plugin answers
    /// `kResultFalse` or `kNotImplemented` when the key has no name (an error).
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
    ) -> Result<String, Error> {
        let op = Call::Programs;
        let index = index_raw(op, index)?;
        let mut name: String128 = [0; 128];
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `name` is the plugin's out-parameter.
        let r = unsafe {
            self.info
                .getProgramPitchName(list.get(), index, i16::from(pitch.get()), &mut name)
        };
        match read(r) {
            Reading::Ok => field(&name, op, "a pitch name is not text"),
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
        only_ok(Call::Units, r, "the plugin refused to select the unit")
    }

    /// The unit a channel of a bus belongs to (`getUnitByBus`), where the relation is unambiguous (an error when
    /// the plugin answers `kResultFalse` or `kNotImplemented`). Mainly for the MIDI channels of an event input.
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
    ) -> Result<UnitId, Error> {
        let op = Call::Units;
        let bus = index_raw(op, bus)?;

        let mut unit = 0;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `unit` is the plugin's out-parameter.
        let r = unsafe {
            self.info.getUnitByBus(
                media_raw(media) as _,
                direction_raw(direction) as _,
                bus,
                i32::from(channel.get()),
                &mut unit,
            )
        };
        match read(r) {
            Reading::Ok => UnitId::new(unit)
                .ok_or_else(|| units_malformed("a bus channel's unit id is negative")),
            _ => Err(refusal(op, r, "the plugin refused to name the bus's unit")),
        }
    }

    /// Sends a preset to the program `index` of the list `list` (`setUnitProgramData`): the plugin reads it
    /// through its `IProgramListData`. `data` is read to its end, once, before the plugin is called, and
    /// replayed from memory.
    ///
    /// # Errors
    ///
    /// With "load the data of a program or a unit", [`ErrorKind::InvalidInput`] for an index that does not fit an `int32` or a
    /// blob over [`MAX_PROGRAM_DATA_LEN`]; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for the reader (the
    /// plugin is not called); [`ErrorKind::Malformed`] when the plugin misuses the stream;
    /// [`ErrorKind::Refused`] (or the kind the answer names) for any answer but `kResultOk`.
    pub fn set_program_data(
        &mut self,
        list: ProgramListId,
        index: u32,
        mut data: impl Read,
    ) -> Result<(), Error> {
        let index = index_raw(Call::ProgramDataLoad, index)?;
        self.send_data(list.get(), index, &mut data)
    }

    /// Sends a preset to the unit `unit` (`setUnitProgramData` with a program index below zero): the plugin
    /// reads it through its `IUnitData`.
    ///
    /// # Errors
    ///
    /// As [`set_program_data`](Self::set_program_data), without the index.
    pub fn set_unit_data(&mut self, unit: UnitId, mut data: impl Read) -> Result<(), Error> {
        self.send_data(unit.get(), -1, &mut data)
    }

    fn send_data(&self, destination: i32, index: i32, data: &mut dyn Read) -> Result<(), Error> {
        io::load(
            &self.parts,
            Call::ProgramDataLoad,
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
/// [`Plugin::program_data`](crate::Plugin::program_data) gives.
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

    /// Writes the data of the program `index` of the list `list` to `out` (`getProgramData`), once the plugin
    /// has given all of it: `out` is not touched when the call fails before that.
    ///
    /// # Errors
    ///
    /// With "save the data of a program or a unit", [`ErrorKind::InvalidInput`] for an index that does not fit an
    /// `int32`; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `out`; [`ErrorKind::Malformed`] when the plugin
    /// misuses the stream (a negative count, a null buffer, a call from another thread, more than
    /// [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN) bytes);
    /// [`ErrorKind::Refused`] (or the kind the answer names) for any answer but `kResultOk`.
    pub fn save(&self, list: ProgramListId, index: u32, mut out: impl Write) -> Result<(), Error> {
        let index = index_raw(Call::ProgramDataSave, index)?;
        io::save(
            &self.parts,
            Call::ProgramDataSave,
            SAVE_REASONS,
            &mut out,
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
    /// With "load the data of a program or a unit", [`ErrorKind::InvalidInput`] for an index that does not fit an
    /// `int32` or a blob over [`MAX_PROGRAM_DATA_LEN`]; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for the
    /// reader (the plugin is not called); [`ErrorKind::Malformed`] when the plugin misuses the stream;
    /// [`ErrorKind::Refused`] (or the kind the answer names) for any answer but `kResultOk`.
    pub fn load(
        &mut self,
        list: ProgramListId,
        index: u32,
        mut data: impl Read,
    ) -> Result<(), Error> {
        let index = index_raw(Call::ProgramDataLoad, index)?;
        io::load(
            &self.parts,
            Call::ProgramDataLoad,
            LOAD_REASONS,
            TOO_LONG,
            &mut data,
            |raw| {
                // SAFETY: as in `save`.
                unsafe { self.data.setProgramData(list.get(), index, raw) }
            },
        )
    }
}

/// The data of the units (`IUnitData`, on the component): the view
/// [`Plugin::unit_data`](crate::Plugin::unit_data) gives.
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

    /// Writes the data of the unit `unit` to `out` (`getUnitData`), once the plugin has given all of it.
    ///
    /// # Errors
    ///
    /// As [`PluginProgramData::save`], without the index.
    pub fn save(&self, unit: UnitId, mut out: impl Write) -> Result<(), Error> {
        io::save(
            &self.parts,
            Call::ProgramDataSave,
            SAVE_REASONS,
            &mut out,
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
    pub fn load(&mut self, unit: UnitId, mut data: impl Read) -> Result<(), Error> {
        io::load(
            &self.parts,
            Call::ProgramDataLoad,
            LOAD_REASONS,
            TOO_LONG,
            &mut data,
            |raw| {
                // SAFETY: as in `save`.
                unsafe { self.data.setUnitData(unit.get(), raw) }
            },
        )
    }
}

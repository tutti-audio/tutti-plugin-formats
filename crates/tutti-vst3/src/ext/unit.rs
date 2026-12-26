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
use crate::plugin::bus_index;
use crate::plugin::{Main, Parts, direction_raw, media_raw};
use crate::text::field;
use crate::tresult::{Reading, only_ok, read, refusal};

/// The description of one part of a plugin, such as "Strings" in a synth (`UnitInfo`).
///
/// VST 3 calls such a part a *unit*. Units make a tree: each has a parent, and the root is the
/// plugin itself. A parameter says which unit it is in
/// ([`ParamInfo::unit`](crate::ParamInfo::unit)).
///
/// [`PluginUnits::units`] lists them.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{ProgramListId, UnitId, UnitInfo};
///
/// let strings = UnitInfo::new(UnitId::new(1).unwrap(), "Strings")
///     .with_parent(UnitId::ROOT)
///     .with_program_list(ProgramListId::new(1).unwrap());
/// assert_eq!(strings.parent, Some(UnitId::ROOT));
/// ```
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
    /// Creates a unit `id` called `name`, with no parent and no program list.
    ///
    /// See [`UnitInfo`] for an example.
    #[must_use]
    pub fn new(id: UnitId, name: impl Into<String>) -> Self {
        Self {
            id,
            parent: None,
            name: name.into(),
            program_list: None,
        }
    }

    /// Makes the unit a child of `parent`.
    ///
    /// See [`UnitInfo`] for an example.
    #[must_use]
    pub fn with_parent(mut self, parent: UnitId) -> Self {
        self.parent = Some(parent);
        self
    }

    /// Sets the list of programs the unit uses.
    ///
    /// See [`UnitInfo`] for an example.
    #[must_use]
    pub fn with_program_list(mut self, program_list: ProgramListId) -> Self {
        self.program_list = Some(program_list);
        self
    }
}

/// The parts of a plugin as a tree, to find where a part is, such as "Strings / Soft".
///
/// Collect it from [`PluginUnits::units`]. The plugin is then read once, for any number of lookups.
///
/// The empty tree (a plugin with no `IUnitInfo`) has the root alone. Of two units with one id, the
/// first is kept.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{UnitId, UnitInfo, UnitTree};
///
/// let strings = UnitId::new(1).unwrap();
/// let soft = UnitId::new(3).unwrap();
/// let tree: UnitTree = [
///     UnitInfo::new(UnitId::ROOT, "Synth"),
///     UnitInfo::new(strings, "Strings").with_parent(UnitId::ROOT),
///     UnitInfo::new(soft, "Soft").with_parent(strings),
/// ]
/// .into_iter()
/// .collect();
/// assert_eq!(tree.path(soft)?.join(" / "), "Strings / Soft");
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
    /// Returns the names from the root's child down to `unit`, outermost first.
    ///
    /// The root is the plugin itself. Its name (the plugin's own, and optional) is not part of a
    /// path, so the root's path is empty.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`]: the tree has no unit `unit` other than the root.
    /// - [`ErrorKind::Malformed`]: a unit on the way up has a parent the tree does not have, or
    ///   none at all, or the parents loop.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ErrorKind, UnitId, UnitTree};
    ///
    /// let empty = UnitTree::default();
    /// assert!(empty.path(UnitId::ROOT)?.is_empty());
    /// let missing = empty.path(UnitId::new(7).unwrap()).unwrap_err();
    /// assert_eq!(missing.kind(), ErrorKind::NotFound);
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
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

/// The description of a list of ready-made sounds of a plugin (`ProgramListInfo`).
///
/// VST 3 calls a ready-made sound a *program*. [`PluginUnits::program_lists`] gives the lists.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{ProgramListId, ProgramListInfo};
///
/// let drums = ProgramListInfo::new(ProgramListId::new(2).unwrap(), "Drums", 2);
/// assert_eq!(drums.program_count, 2);
/// ```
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
    /// Creates a list `id` called `name` with `program_count` programs.
    ///
    /// See [`ProgramListInfo`] for an example.
    #[must_use]
    pub fn new(id: ProgramListId, name: impl Into<String>, program_count: u32) -> Self {
        Self {
            id,
            name: name.into(),
            program_count,
        }
    }
}

/// One ready-made sound of a list: its place in the list and its name (`getProgramName`).
///
/// [`PluginUnits::programs`] gives them.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ProgramInfo;
///
/// let second = ProgramInfo::new(1, "Warm");
/// assert_eq!((second.index, second.name.as_str()), (1, "Warm"));
/// ```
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
    /// Creates the program `index` called `name`.
    ///
    /// See [`ProgramInfo`] for an example.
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
    /// An iterator over the units of a plugin, from [`PluginUnits::units`].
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
    /// An iterator over the program lists of a plugin, from [`PluginUnits::program_lists`].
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
    /// An iterator over the programs of one list, from [`PluginUnits::programs`].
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

/// The parts of a plugin and their ready-made sounds.
///
/// A big instrument has parts (*units*, such as each pad of a drum kit) and lists of factory sounds
/// (*programs*) to choose from. Ask with [`Plugin::units`](crate::Plugin::units), which returns
/// `None` for a plugin with neither.
///
/// # Examples
///
/// List each program list and the names in it:
///
/// ```
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let units = plugin.units().ok_or("no units")?;
/// let mut names = Vec::new();
/// for list in units.program_lists() {
///     let list = list?;
///     for program in units.programs(list.id)? {
///         names.push(format!("{}: {}", list.name, program?.name));
///     }
/// }
/// assert_eq!(names[..2], ["Presets: Init", "Presets: Warm"]);
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// [`units`](Self::units) and [`program_lists`](Self::program_lists) list the tree and the lists,
/// and [`programs`](Self::programs) lists one list's programs. [`select`](Self::select) tells the
/// plugin which unit your app shows.
///
/// A parameter belongs to a unit ([`ParamInfo::unit`](crate::ParamInfo::unit)). One flagged as a
/// program change picks the program of its unit's list.
///
/// To save and load the data of one program or unit, use
/// [`Plugin::program_data`](crate::Plugin::program_data) and
/// [`Plugin::unit_data`](crate::Plugin::unit_data).
///
/// # What the plugin tells you
///
/// Offer [`HostExtensions::UNIT_HANDLER`](crate::HostExtensions::UNIT_HANDLER), which promises that
/// your app acts on these:
///
/// - `notifyUnitSelection` is [`Notices::unit`](crate::Notices::unit), the latest unit the plugin
///   selected.
/// - `notifyProgramListChange` is [`Changed::PROGRAM_LIST`](crate::Changed::PROGRAM_LIST) and an
///   ordered [`HostEvent::ProgramListChange`](crate::HostEvent::ProgramListChange) with the list
///   and the program (or all of them): read the list again.
/// - `notifyUnitByBusChange` is [`Changed::UNIT_BY_BUS`](crate::Changed::UNIT_BY_BUS): ask
///   [`by_bus`](Self::by_bus) again.
///
/// # Errors
///
/// A failed call says "read or select a unit", "read a program list or a program", "save the data
/// of a program or a unit" or "load the data of a program or a unit".
///
/// - [`ErrorKind::Refused`]: the plugin answered `kResultFalse`, `kInvalidArgument` or
///   `kInternalError` where `kResultOk` was expected.
/// - Another answer has its own kind: [`ErrorKind::Unsupported`] (`kNoInterface`,
///   `kNotImplemented`), [`ErrorKind::WrongState`] (`kNotInitialized`), [`ErrorKind::OutOfMemory`],
///   or [`ErrorKind::Malformed`] for a code no header defines. The `tresult` stays on the error.
/// - [`ErrorKind::Malformed`] is also the plugin breaking a rule, and [`ErrorKind::InvalidInput`]
///   your argument (an index that does not fit an `int32`, a text with a NUL, data over
///   [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN)).
/// - [`ErrorKind::Io`] and [`ErrorKind::Panicked`] are your reader or writer, and
///   [`ErrorKind::NotFound`] a list the plugin does not have.
///
/// # Checked values
///
/// Each record is checked as it is read. One that breaks a rule of the header is an `Err`, and
/// nothing is clamped.
///
/// The rules are those the SDK's validator checks (`testsuite/unit/`):
///
/// - A unit has an id that is not negative and that no other unit has, a parent that is not itself,
///   a program list id not below `-1`, and a name unless it is the root.
/// - The unit without a parent is the root, and its id is 0. The header's `kNoParentUnitId` is "for
///   the root unit"; the validator does not check this one, the binding does.
/// - A count that is negative, or zero units, is one `Err` item. The root is the plugin itself, so
///   "getUnitCount must return 1 at least".
/// - A program list has an id that is not negative and no other list has, a name and a count that
///   is not negative. A program has a name.
///
/// # Specification
///
/// `IUnitInfo` (`ivstunits.h`). Every call is `[UI-thread & (Initialized | Connected)]`, and the
/// view is `!Send`. Every state of the plugin offers it.
pub struct PluginUnits<'a, C> {
    parts: Parts<'a>,
    info: ComPtr<IUnitInfo>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginUnits<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginUnits")
            .field("plugin", &self.parts.host_state.id)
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

    /// Returns an iterator over the units, in the plugin's order.
    ///
    /// The count (`getUnitCount`) is read once. The iterator knows its length, is fused and clones,
    /// and each item is an owned copy. An item that fails is that item's `Err` and the walk goes
    /// on, so `len()` stays the count. To take every readable unit, skip the errors
    /// (`filter_map(Result::ok)`).
    ///
    /// # Errors
    ///
    /// An item is [`ErrorKind::Malformed`] when:
    ///
    /// - the count is negative, above 1,048,576 (2^20) or zero (one item, then the end);
    /// - the unit's id is negative, or an earlier unit's;
    /// - its parent is below `-1`, or is itself;
    /// - its program list id is below `-1`;
    /// - its name is not text, or is empty (the root's may be);
    /// - it has no parent and its id is not 0.
    ///
    /// It is [`ErrorKind::Refused`] when the plugin does not answer `kResultOk` for an index below
    /// its count.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::UnitTree;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// let tree: UnitTree = units.units().collect::<Result<_, _>>()?;
    /// let soft = units.units().flatten().find(|u| u.name == "Soft").ok_or("no unit")?;
    /// assert_eq!(tree.path(soft.id)?, ["Strings", "Soft"]);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn units(&self) -> Units<'_, 'a, C> {
        Units::new(Call::Units, self.unit_count(), self, HashSet::new())
    }

    /// Returns the unit `id`.
    ///
    /// It scans the plugin's units, and skips one whose record cannot be read.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`]: the plugin has no unit with `id`.
    /// - [`ErrorKind::Malformed`]: the count is negative, above 1,048,576 (2^20) or zero, or the
    ///   unit found is malformed.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::UnitId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// assert_eq!(units.unit(UnitId::ROOT)?.name, "Root");
    /// # Ok(())
    /// # }
    /// ```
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

    /// Returns an iterator over the program lists, in the plugin's order.
    ///
    /// It behaves as [`units`](Self::units) does.
    ///
    /// # Errors
    ///
    /// An item is [`ErrorKind::Malformed`] when:
    ///
    /// - the count is negative or above 1,048,576 (2^20) (one item, then the end);
    /// - the list's id is negative, or an earlier list's;
    /// - its name is not text, or is empty;
    /// - its program count is negative.
    ///
    /// It is [`ErrorKind::Refused`] when the plugin does not answer `kResultOk` for an index below
    /// its count.
    #[must_use]
    pub fn program_lists(&self) -> ProgramLists<'_, 'a, C> {
        ProgramLists::new(Call::Programs, self.list_count(), self, HashSet::new())
    }

    /// Returns the program list `id`.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`]: the plugin has no list with `id`.
    /// - [`ErrorKind::Malformed`]: the count is negative or above 1,048,576 (2^20), or the list
    ///   found is malformed.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ProgramListId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// let drums = units.program_list(ProgramListId::new(2).ok_or("id")?)?;
    /// assert_eq!((drums.name.as_str(), drums.program_count), ("Drums", 2));
    /// # Ok(())
    /// # }
    /// ```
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

    /// Returns an iterator over the programs of the list `list`, one item for each.
    ///
    /// Each item is read when you ask for it. The length is the list's `program_count`, taken now.
    /// If the list then shrinks, the plugin refuses an index it counted; that item is an `Err` and
    /// the walk goes on.
    ///
    /// # Errors
    ///
    /// The call fails as [`program_list`](Self::program_list) does.
    ///
    /// A list with more than 1,048,576 (2^20) programs gives one [`ErrorKind::Malformed`] item and
    /// the end. Otherwise an item is:
    ///
    /// - [`ErrorKind::Refused`], or the kind the answer names, when the plugin does not answer
    ///   `kResultOk`;
    /// - [`ErrorKind::Malformed`] when the name is not text or is empty.
    ///
    /// See [`PluginUnits`] for an example.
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

    /// The name of a program of a table the plugin counted: any answer but `kResultOk` is its
    /// refusal.
    fn name_raw(&self, list: ProgramListId, index: u32) -> Result<String, Error> {
        let op = Call::Programs;
        let (r, name) = self.name_call(list, index)?;
        match read(r) {
            Reading::Ok => field(&name, op, "a program's name is not text"),
            _ => Err(refusal(op, r, PROGRAM_REASON)),
        }
    }

    /// Returns the name of the program `index` of the list `list` (`getProgramName`).
    ///
    /// An empty name is returned as it is.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: `index` does not fit an `int32`.
    /// - [`ErrorKind::Refused`]: any other answer but `kResultOk` (`kResultFalse` or
    ///   `kNotImplemented` for no such program).
    /// - [`ErrorKind::Malformed`]: the text is not text.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ProgramListId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// let presets = ProgramListId::new(1).ok_or("id")?;
    /// assert_eq!(units.program_name(presets, 2)?, "Bright");
    /// assert!(units.program_name(presets, 3).is_err()); // there are three
    /// # Ok(())
    /// # }
    /// ```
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

    /// Returns a fact about a program, such as its instrument or style (`getProgramInfo`).
    ///
    /// The names to ask for are in [`preset_attribute`](crate::preset_attribute).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`], with the plugin not called: `index` does not fit an `int32`,
    ///   or `attribute` has a NUL.
    /// - [`ErrorKind::Refused`]: any other answer but `kResultOk` (`kResultFalse` or
    ///   `kNotImplemented` when the program has no value).
    /// - [`ErrorKind::Malformed`]: the text is not text.
    ///
    /// See [`preset_attribute`](crate::preset_attribute) for an example.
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

    /// Returns whether the program gives names to keys, as a drum kit does
    /// (`hasProgramPitchNames`).
    ///
    /// `kResultFalse` is no.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for an `index` that does not fit an `int32`.
    ///
    /// See [`pitch_name`](Self::pitch_name) for an example.
    pub fn has_pitch_names(&self, list: ProgramListId, index: u32) -> Result<bool, Error> {
        let index = index_raw(Call::Programs, index)?;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        let r = unsafe { self.info.hasProgramPitchNames(list.get(), index) };
        Ok(read(r) == Reading::Ok)
    }

    /// Returns the name the program gives the key `pitch`, such as "Kick" (`getProgramPitchName`).
    ///
    /// Show it beside the key in a piano roll.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: `index` does not fit an `int32`.
    /// - [`ErrorKind::Refused`]: any other answer but `kResultOk` (`kResultFalse` or
    ///   `kNotImplemented` when the key has no name).
    /// - [`ErrorKind::Malformed`]: the text is not text.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_midi1::channel_voice::NoteNumber;
    /// use tutti_vst3::ProgramListId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// let drums = ProgramListId::new(2).ok_or("id")?;
    /// assert!(units.has_pitch_names(drums, 0)?);
    /// // Key 36 is C1, the usual place of the kick drum.
    /// let key = NoteNumber::new(36).ok_or("key")?;
    /// assert_eq!(units.pitch_name(drums, 0, key)?, "Kick");
    /// # Ok(())
    /// # }
    /// ```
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

    /// Returns the unit the user has selected in the plugin (`getSelectedUnit`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the id is negative: a plugin always has a selected unit, the
    /// root at least.
    ///
    /// See [`select`](Self::select) for an example.
    pub fn selected(&self) -> Result<UnitId, Error> {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        let raw = unsafe { self.info.getSelectedUnit() };
        UnitId::new(raw).ok_or_else(|| units_malformed("the selected unit's id is negative"))
    }

    /// Selects the unit `unit` in the plugin (`selectUnit`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin does not answer `kResultOk`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ErrorKind, UnitId};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut units = plugin.units().ok_or("no units")?;
    /// units.select(UnitId::new(1).ok_or("id")?)?;
    /// let missing = units.select(UnitId::new(9).ok_or("id")?);
    /// assert_eq!(missing.unwrap_err().kind(), ErrorKind::Refused);
    /// # Ok(())
    /// # }
    /// ```
    pub fn select(&mut self, unit: UnitId) -> Result<(), Error> {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, on the main thread.
        let r = unsafe { self.info.selectUnit(unit.get()) };
        only_ok(Call::Units, r, "the plugin refused to select the unit")
    }

    /// Returns the unit that a channel of a bus belongs to (`getUnitByBus`).
    ///
    /// Use it mainly for the MIDI channels of an event input: which part does channel 1 play?
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: `bus` does not fit an `int32`.
    /// - [`ErrorKind::Malformed`]: the unit's id is negative.
    /// - [`ErrorKind::Refused`]: any other answer but `kResultOk` (`kResultFalse` or
    ///   `kNotImplemented` when the relation is not clear).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{BusChannel, Direction, MediaType};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// let channel = BusChannel::new(8); // MIDI channel 9
    /// let unit = units.by_bus(MediaType::Event, Direction::Input, 0, channel)?;
    /// assert_eq!(units.unit(unit)?.name, "Keys");
    /// # Ok(())
    /// # }
    /// ```
    pub fn by_bus(
        &self,
        media: MediaType,
        direction: Direction,
        bus: usize,
        channel: BusChannel,
    ) -> Result<UnitId, Error> {
        let op = Call::Units;
        let bus = bus_index(op, bus)?;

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

    /// Gives the plugin data for the program `index` of the list `list` (`setUnitProgramData`).
    ///
    /// The plugin reads it through its `IProgramListData`. `data` is read to its end, once, before
    /// the plugin is called, and replayed from memory.
    ///
    /// # Errors
    ///
    /// With "load the data of a program or a unit":
    ///
    /// - [`ErrorKind::InvalidInput`]: `index` does not fit an `int32`, or the data is over
    ///   [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN);
    /// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`]: the reader (the plugin is not called);
    /// - [`ErrorKind::Malformed`]: the plugin misuses the stream;
    /// - [`ErrorKind::Refused`], or the kind the answer names: any answer but `kResultOk`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ProgramListId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO | tutti_vst3_test_plugin::extras::extra_ext::PROGRAM_DATA | tutti_vst3_test_plugin::extras::extra_ext::UNIT_DATA);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// let presets = ProgramListId::new(1).ok_or("id")?;
    /// units.set_program_data(presets, 0, &b"my sound"[..])?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_program_data(
        &self,
        list: ProgramListId,
        index: u32,
        mut data: impl Read,
    ) -> Result<(), Error> {
        let index = index_raw(Call::ProgramDataLoad, index)?;
        self.send_data(list.get(), index, &mut data)
    }

    /// Gives the plugin data for the unit `unit` (`setUnitProgramData` with a program index below
    /// zero).
    ///
    /// The plugin reads it through its `IUnitData`.
    ///
    /// # Errors
    ///
    /// As [`set_program_data`](Self::set_program_data), without the index.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::UnitId;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO | tutti_vst3_test_plugin::extras::extra_ext::PROGRAM_DATA | tutti_vst3_test_plugin::extras::extra_ext::UNIT_DATA);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let units = plugin.units().ok_or("no units")?;
    /// units.set_unit_data(UnitId::new(1).ok_or("id")?, &b"my part"[..])?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_unit_data(&self, unit: UnitId, mut data: impl Read) -> Result<(), Error> {
        self.send_data(unit.get(), -1, &mut data)
    }

    fn send_data(&self, destination: i32, index: i32, data: &mut dyn Read) -> Result<(), Error> {
        io::load(
            &self.parts,
            Call::ProgramDataLoad,
            LOAD_REASONS,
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

/// The saved data of single programs: copy one sound out of the plugin, or put one back.
///
/// Ask with [`Plugin::program_data`](crate::Plugin::program_data), which returns `None` for a
/// plugin with no `IProgramListData`. The bytes are the plugin's own.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ProgramListId;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO | tutti_vst3_test_plugin::extras::extra_ext::PROGRAM_DATA | tutti_vst3_test_plugin::extras::extra_ext::UNIT_DATA);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// let programs = plugin.program_data().ok_or("no program data")?;
/// let presets = ProgramListId::new(1).ok_or("id")?;
/// assert!(programs.supported(presets));
///
/// let mut saved = Vec::new(); // or a file
/// programs.save(presets, 1, &mut saved)?;
/// programs.load(presets, 1, saved.as_slice())?;
/// # Ok(())
/// # }
/// ```
///
/// # Specification
///
/// `IProgramListData`, on the component (`ivstunits.h`). Every call is `[UI-thread & (Initialized |
/// Connected)]`, and the view is `!Send`. Every state of the plugin offers it.
pub struct PluginProgramData<'a, C> {
    parts: Parts<'a>,
    data: ComPtr<IProgramListData>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginProgramData<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginProgramData")
            .field("plugin", &self.parts.host_state.id)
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

    /// Returns whether the programs of the list can be saved and loaded (`programDataSupported`).
    ///
    /// `kResultFalse` is no.
    ///
    /// See [`PluginProgramData`] for an example.
    #[must_use]
    pub fn supported(&self, list: ProgramListId) -> bool {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        read(unsafe { self.data.programDataSupported(list.get()) }) == Reading::Ok
    }

    /// Writes the data of the program `index` of the list `list` to `out` (`getProgramData`).
    ///
    /// `out` gets the data once the plugin has given all of it: a call that fails before that
    /// leaves it untouched.
    ///
    /// # Errors
    ///
    /// With "save the data of a program or a unit":
    ///
    /// - [`ErrorKind::InvalidInput`]: `index` does not fit an `int32`;
    /// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`]: `out`;
    /// - [`ErrorKind::Malformed`]: the plugin misuses the stream (a negative count, a null buffer,
    ///   a call from another thread, more than [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN) bytes);
    /// - [`ErrorKind::Refused`], or the kind the answer names: any answer but `kResultOk`.
    ///
    /// See [`PluginProgramData`] for an example.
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

    /// Loads the data of the program `index` of the list `list` from `data` (`setProgramData`).
    ///
    /// `data` is read to its end before the plugin is called.
    ///
    /// # Errors
    ///
    /// With "load the data of a program or a unit":
    ///
    /// - [`ErrorKind::InvalidInput`]: `index` does not fit an `int32`, or the data is over
    ///   [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN);
    /// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`]: the reader (the plugin is not called);
    /// - [`ErrorKind::Malformed`]: the plugin misuses the stream;
    /// - [`ErrorKind::Refused`], or the kind the answer names: any answer but `kResultOk`.
    ///
    /// See [`PluginProgramData`] for an example.
    pub fn load(&self, list: ProgramListId, index: u32, mut data: impl Read) -> Result<(), Error> {
        let index = index_raw(Call::ProgramDataLoad, index)?;
        io::load(
            &self.parts,
            Call::ProgramDataLoad,
            LOAD_REASONS,
            &mut data,
            |raw| {
                // SAFETY: as in `save`.
                unsafe { self.data.setProgramData(list.get(), index, raw) }
            },
        )
    }
}

/// The saved data of single parts: copy one part's settings out of the plugin, or put them back.
///
/// Ask with [`Plugin::unit_data`](crate::Plugin::unit_data), which returns `None` for a plugin with
/// no `IUnitData`. The bytes are the plugin's own.
///
/// # Examples
///
/// ```
/// use tutti_vst3::UnitId;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO | tutti_vst3_test_plugin::extras::extra_ext::PROGRAM_DATA | tutti_vst3_test_plugin::extras::extra_ext::UNIT_DATA);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// let parts = plugin.unit_data().ok_or("no unit data")?;
/// let strings = UnitId::new(1).ok_or("id")?;
/// assert!(parts.supported(strings));
///
/// let mut saved = Vec::new(); // or a file
/// parts.save(strings, &mut saved)?;
/// assert_eq!(saved, b"unit-1");
/// parts.load(strings, saved.as_slice())?;
/// # Ok(())
/// # }
/// ```
///
/// # Specification
///
/// `IUnitData`, on the component (`ivstunits.h`). Every call is `[UI-thread & (Initialized |
/// Connected)]`, and the view is `!Send`. Every state of the plugin offers it.
pub struct PluginUnitData<'a, C> {
    parts: Parts<'a>,
    data: ComPtr<IUnitData>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginUnitData<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginUnitData")
            .field("plugin", &self.parts.host_state.id)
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

    /// Returns whether the unit's data can be saved and loaded (`unitDataSupported`).
    ///
    /// `kResultFalse` is no.
    ///
    /// See [`PluginUnitData`] for an example.
    #[must_use]
    pub fn supported(&self, unit: UnitId) -> bool {
        // SAFETY: `[UI-thread & (Initialized | Connected)]`, a plain query.
        read(unsafe { self.data.unitDataSupported(unit.get()) }) == Reading::Ok
    }

    /// Writes the data of the unit `unit` to `out`, once the plugin has given all of it
    /// (`getUnitData`).
    ///
    /// # Errors
    ///
    /// As [`PluginProgramData::save`], without the index.
    ///
    /// See [`PluginUnitData`] for an example.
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
    ///
    /// See [`PluginUnitData`] for an example.
    pub fn load(&self, unit: UnitId, mut data: impl Read) -> Result<(), Error> {
        io::load(
            &self.parts,
            Call::ProgramDataLoad,
            LOAD_REASONS,
            &mut data,
            |raw| {
                // SAFETY: as in `save`.
                unsafe { self.data.setUnitData(unit.get(), raw) }
            },
        )
    }
}

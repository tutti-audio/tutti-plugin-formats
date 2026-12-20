//! `moduleinfo.json`: what a bundle says of its classes without being loaded (`moduleinfo.h`,
//! `moduleinfoparser.cpp`; the portal's "Plugin Format").
//!
//! The file is `Contents/Resources/moduleinfo.json` ([`bundle::module_info_path`](crate::module::bundle::module_info_path)):
//! the same facts as the module's factory, plus the class snapshots and an optional list of compatible
//! classes. [`parse`] reads its text; reading the file is the app's. A module with no such file has to be
//! loaded to learn its classes.
//!
//! # The reader
//!
//! The file is JSON5, and the reader accepts what the SDK's own reader accepts (`json.h:129-138`): trailing
//! commas, comments, unquoted keys, single-quoted strings, hexadecimal numbers, `Infinity` and `NaN`, and a
//! raw line break inside a string. The records are read as the SDK parser reads them (`moduleinfoparser.cpp`):
//!
//! - the top level needs `Name`, `Version`, `Factory Info` and `Classes`; `Compatibility` is optional; any other
//!   key is an error;
//! - `Factory Info` needs `Vendor`, `URL`, `E-Mail` and `Flags` and ignores any other key; `Flags` is an object
//!   of booleans named `Classes Discardable`, `Component Non Discardable` and `Unicode`, and any other name is an
//!   error;
//! - a class needs `CID`, `Category`, `Name`, `Vendor`, `Version`, `SDKVersion`, `Class Flags` (an unsigned
//!   integer) and `Cardinality` (a signed one); `Sub Categories` and `Snapshots` are optional; any other key is
//!   an error;
//! - a snapshot has a non-empty `Path` and a non-zero `Scale Factor` (1 when absent); any other key is an error;
//! - a `Compatibility` entry needs a `New` class id and a non-empty `Old` list and ignores any other key;
//! - in every object but a snapshot's and a compatibility entry's, a key may appear once: a repeat is an error.
//!
//! # Where the binding is stricter
//!
//! The binding reads a record into types, so it refuses what a type cannot hold, and the SDK parser does not:
//! a class id that is not 32 hexadecimal characters, a negative `Cardinality`, a non-finite `Scale Factor`, a
//! number that is not an integer where one is needed (the SDK's `from_chars` stops at the first character that
//! does not belong, so it reads `1.5` as 1), a `Factory Info` that is not an object (the SDK reports its missing
//! keys instead), and arrays and objects nested more than 64 deep. Each is an [`Error`].
//!
//! A class's `Vendor` is the factory's when the class gives none, as for the classes of a loaded factory.
//!
//! # Examples
//!
//! ```
//! use tutti_vst3::factory::Tier;
//! use tutti_vst3::moduleinfo;
//!
//! let text = r#"{
//!   "Name": "Synth",
//!   "Version": "1.0.0",
//!   "Factory Info": {
//!     "Vendor": "Acme",
//!     "URL": "https://acme.example",
//!     "E-Mail": "info@acme.example",
//!     "Flags": { "Unicode": true, "Classes Discardable": false, "Component Non Discardable": false, },
//!   },
//!   "Classes": [
//!     {
//!       "CID": "E831FF31F2D54301928EBBEE25697802",
//!       "Category": "Audio Module Class",
//!       "Name": "Synth",
//!       "Vendor": "Acme",
//!       "Version": "1.0.0",
//!       "SDKVersion": "VST 3.8.0",
//!       "Sub Categories": ["Instrument", "Synth"],
//!       "Class Flags": 1,
//!       "Cardinality": 2147483647,
//!       "Snapshots": [],
//!     },
//!   ],
//! }"#;
//! let info = moduleinfo::parse(text)?;
//! assert_eq!(info.name, "Synth");
//! let class = &info.classes[0].info;
//! assert_eq!(class.name, "Synth");
//! assert_eq!(class.tier(), Tier::ModuleInfo);
//! assert!(class.sub_categories().eq(["Instrument", "Synth"]));
//! # Ok::<(), moduleinfo::Error>(())
//! ```

mod reader;

use std::fmt;

use crate::factory::{
    Cardinality, Category, ClassFlags, ClassInfo, FactoryFlags, FactoryInfo, Tier,
};
use crate::id::ClassId;
use reader::{Member, Node, Number, Value};

/// What a `moduleinfo.json` holds (`ModuleInfo` of `moduleinfo.h`).
///
/// # Examples
///
/// ```
/// use tutti_vst3::factory::FactoryInfo;
/// use tutti_vst3::moduleinfo::ModuleInfo;
///
/// let info = ModuleInfo::new("Synth", "1.0.0", FactoryInfo::new("Acme", "", "", Default::default()));
/// assert!(info.classes.is_empty());
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ModuleInfo {
    /// The module's name (`Name`).
    pub name: String,
    /// The module's version (`Version`).
    pub version: String,
    /// What the factory says of itself (`Factory Info`).
    pub factory: FactoryInfo,
    /// The classes (`Classes`).
    pub classes: Vec<ModuleClass>,
    /// The classes that stand in for older ones (`Compatibility`); empty when the key is absent.
    pub compatibility: Vec<Compatibility>,
}

impl ModuleInfo {
    /// A module with no classes and no compatibility entries.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        factory: FactoryInfo,
    ) -> ModuleInfo {
        ModuleInfo {
            name: name.into(),
            version: version.into(),
            factory,
            classes: Vec::new(),
            compatibility: Vec::new(),
        }
    }
}

/// A class of a `moduleinfo.json`: the class as the factory would report it, and its snapshots.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ModuleClass {
    /// The class, with [`Tier::ModuleInfo`].
    pub info: ClassInfo,
    /// The class's snapshot images (`Snapshots`); empty when the key is absent.
    pub snapshots: Vec<Snapshot>,
}

impl ModuleClass {
    /// A class without snapshots.
    #[must_use]
    pub fn new(info: ClassInfo) -> ModuleClass {
        ModuleClass {
            info,
            snapshots: Vec::new(),
        }
    }
}

/// A snapshot image of a class (`Snapshots` of a class).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Snapshot {
    /// The image's scale factor: 1 for `<uid>_snapshot.png`, 2 for `<uid>_snapshot_2.0x.png`.
    pub scale_factor: f64,
    /// The image's path, relative to the bundle.
    pub path: String,
}

impl Snapshot {
    /// A snapshot image.
    #[must_use]
    pub fn new(scale_factor: f64, path: impl Into<String>) -> Snapshot {
        Snapshot {
            scale_factor,
            path: path.into(),
        }
    }
}

/// A class that stands in for older ones (`IPluginCompatibility`, `iplugincompatibility.h`): a project that
/// holds one of the old classes can be opened with the new one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Compatibility {
    /// The class that takes over (`New`).
    pub new_id: ClassId,
    /// The classes it replaces (`Old`); never empty.
    pub old_ids: Vec<ClassId>,
}

impl Compatibility {
    /// A class and the older ones it replaces.
    #[must_use]
    pub fn new(new_id: ClassId, old_ids: Vec<ClassId>) -> Compatibility {
        Compatibility { new_id, old_ids }
    }
}

/// What went wrong in a `moduleinfo.json`, by kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The text is not JSON5 the SDK's reader accepts.
    Syntax,
    /// A value has the wrong type: a string, number, boolean, array or object was expected.
    Type,
    /// A number is out of its range, or not the integer the key needs.
    Range,
    /// A key appears twice in an object that allows it once.
    DuplicateKey,
    /// A key the object does not allow: the top level, a class and a snapshot allow no others.
    UnexpectedKey,
    /// A key the object needs is absent.
    MissingKey,
    /// A name under `Factory Info`'s `Flags` that is not one of the three.
    UnknownFlag,
    /// A class id that is not 32 hexadecimal characters.
    InvalidClassId,
}

/// A `moduleinfo.json` that is not valid: what is wrong, and where in the text.
///
/// `Display` is the message and the position, `line 3, column 5`. The error is a plain value: it holds no
/// source and no handle.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    message: &'static str,
    key: Option<String>,
    offset: usize,
    line: usize,
    column: usize,
}

impl Error {
    /// What kind of fault it is.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The fixed description of the fault.
    #[must_use]
    pub fn message(&self) -> &'static str {
        self.message
    }

    /// The key the fault is about, when it is about one.
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// The byte offset into the text where the fault is.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// The line of the fault, counted from 1.
    #[must_use]
    pub fn line(&self) -> usize {
        self.line
    }

    /// The column of the fault in characters, counted from 1.
    #[must_use]
    pub fn column(&self) -> usize {
        self.column
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)?;
        if let Some(key) = &self.key {
            write!(f, " ({key:?})")?;
        }
        write!(f, " at line {}, column {}", self.line, self.column)
    }
}

impl std::error::Error for Error {}

/// Reads the text of a `moduleinfo.json`, by the rules in the [module docs](self).
///
/// # Errors
///
/// An [`Error`] naming the first fault and where it is: [`ErrorKind::Syntax`] for text that is not JSON5, and
/// for JSON5 that is not a `moduleinfo.json` the kinds of the other variants.
///
/// # Examples
///
/// ```
/// use tutti_vst3::moduleinfo::{self, ErrorKind};
///
/// // A key the top level does not know is an error, with its position.
/// let error = moduleinfo::parse("{\n  \"Colour\": 1,\n}").unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::UnexpectedKey);
/// assert_eq!((error.line(), error.column()), (2, 3));
/// ```
pub fn parse(text: &str) -> Result<ModuleInfo, Error> {
    let located = |kind, message, key: Option<&str>, offset: usize| {
        let before = &text[..offset.min(text.len())];
        let line = 1 + before.matches('\n').count();
        let column = 1 + before.rsplit('\n').next().map_or(0, |l| l.chars().count());
        Error {
            kind,
            message,
            key: key.map(str::to_owned),
            offset,
            line,
            column,
        }
    };
    let root =
        reader::parse(text).map_err(|e| located(ErrorKind::Syntax, e.message, None, e.at))?;
    Builder { located: &located }.module_info(&root)
}

type Located<'a> = &'a dyn Fn(ErrorKind, &'static str, Option<&str>, usize) -> Error;

struct Builder<'a> {
    located: Located<'a>,
}

impl Builder<'_> {
    fn fail(&self, kind: ErrorKind, message: &'static str, at: usize) -> Error {
        (self.located)(kind, message, None, at)
    }

    fn fail_key(&self, kind: ErrorKind, message: &'static str, key: &str, at: usize) -> Error {
        (self.located)(kind, message, Some(key), at)
    }

    fn text(&self, value: &Value) -> Result<String, Error> {
        match &value.node {
            Node::String(s) => Ok(s.clone()),
            _ => Err(self.fail(ErrorKind::Type, "a string is expected", value.at)),
        }
    }

    fn object<'v>(&self, value: &'v Value, message: &'static str) -> Result<&'v [Member], Error> {
        match &value.node {
            Node::Object(members) => Ok(members),
            _ => Err(self.fail(ErrorKind::Type, message, value.at)),
        }
    }

    fn array<'v>(&self, value: &'v Value, message: &'static str) -> Result<&'v [Value], Error> {
        match &value.node {
            Node::Array(items) => Ok(items),
            _ => Err(self.fail(ErrorKind::Type, message, value.at)),
        }
    }

    fn number(&self, value: &Value) -> Result<Number, Error> {
        match &value.node {
            Node::Number(n) => Ok(*n),
            _ => Err(self.fail(ErrorKind::Type, "a number is expected", value.at)),
        }
    }

    /// An integer of `min..=max` (`getInteger<T>`, `moduleinfoparser.cpp:63-77`).
    fn integer(&self, value: &Value, min: i64, max: i64) -> Result<i64, Error> {
        let number = self.number(value)?;
        let Some(integer) = number.integer else {
            return Err(self.fail(ErrorKind::Range, "an integer is expected", value.at));
        };
        if !(min..=max).contains(&integer) {
            return Err(self.fail(ErrorKind::Range, "the integer is out of range", value.at));
        }
        Ok(integer)
    }

    fn class_id(&self, value: &Value) -> Result<ClassId, Error> {
        self.text(value)?.parse().map_err(|_| {
            self.fail(
                ErrorKind::InvalidClassId,
                "a class id is 32 hexadecimal characters",
                value.at,
            )
        })
    }

    /// The members named `name` in `members` are at most one: `Err` at the second.
    fn once(
        &self,
        seen: &mut Vec<&'static str>,
        name: &'static str,
        at: usize,
    ) -> Result<(), Error> {
        if seen.contains(&name) {
            return Err(self.fail_key(ErrorKind::DuplicateKey, "a key may appear once", name, at));
        }
        seen.push(name);
        Ok(())
    }

    fn require(&self, seen: &[&'static str], name: &'static str, at: usize) -> Result<(), Error> {
        if seen.contains(&name) {
            Ok(())
        } else {
            Err(self.fail_key(ErrorKind::MissingKey, "a required key is missing", name, at))
        }
    }

    /// `parse` (`moduleinfoparser.cpp:383-451`).
    fn module_info(&self, root: &Value) -> Result<ModuleInfo, Error> {
        let members = self.object(root, "the top level is an object")?;
        let mut seen = Vec::new();
        let (mut name, mut version) = (String::new(), String::new());
        let mut factory = None;
        let mut classes = Vec::new();
        let mut compatibility = Vec::new();
        for m in members {
            match m.name.as_str() {
                "Name" => {
                    self.once(&mut seen, "Name", m.name_at)?;
                    name = self.text(&m.value)?;
                }
                "Version" => {
                    self.once(&mut seen, "Version", m.name_at)?;
                    version = self.text(&m.value)?;
                }
                "Factory Info" => {
                    self.once(&mut seen, "Factory Info", m.name_at)?;
                    factory = Some(self.factory_info(&m.value)?);
                }
                "Compatibility" => {
                    self.once(&mut seen, "Compatibility", m.name_at)?;
                    compatibility = self.compatibility(&m.value)?;
                }
                "Classes" => {
                    self.once(&mut seen, "Classes", m.name_at)?;
                    classes = self.classes(&m.value)?;
                }
                other => {
                    return Err(self.fail_key(
                        ErrorKind::UnexpectedKey,
                        "the top level has no such key",
                        other,
                        m.name_at,
                    ));
                }
            }
        }
        for key in ["Name", "Version", "Factory Info", "Classes"] {
            self.require(&seen, key, root.at)?;
        }
        let factory = factory.expect("`Factory Info` is required above");
        // A class that gives no vendor has the factory's, as for a loaded factory.
        for class in &mut classes {
            if class.info.vendor.is_empty() {
                class.info.vendor.clone_from(&factory.vendor);
            }
        }
        Ok(ModuleInfo {
            name,
            version,
            factory,
            classes,
            compatibility,
        })
    }

    /// `parseFactoryInfo` (`:112-191`): other keys are ignored.
    fn factory_info(&self, value: &Value) -> Result<FactoryInfo, Error> {
        let members = self.object(value, "`Factory Info` is an object")?;
        let mut seen = Vec::new();
        let (mut vendor, mut url, mut email) = (String::new(), String::new(), String::new());
        let mut flags = FactoryFlags::empty();
        for m in members {
            match m.name.as_str() {
                "Vendor" => {
                    self.once(&mut seen, "Vendor", m.name_at)?;
                    vendor = self.text(&m.value)?;
                }
                "URL" => {
                    self.once(&mut seen, "URL", m.name_at)?;
                    url = self.text(&m.value)?;
                }
                "E-Mail" => {
                    self.once(&mut seen, "E-Mail", m.name_at)?;
                    email = self.text(&m.value)?;
                }
                "Flags" => {
                    self.once(&mut seen, "Flags", m.name_at)?;
                    flags = self.factory_flags(&m.value)?;
                }
                _ => {}
            }
        }
        for key in ["Vendor", "URL", "E-Mail", "Flags"] {
            self.require(&seen, key, value.at)?;
        }
        Ok(FactoryInfo::new(vendor, url, email, flags))
    }

    /// `Flags` (`:156-181`): a name outside the three is an error; a repeated name is not.
    fn factory_flags(&self, value: &Value) -> Result<FactoryFlags, Error> {
        let members = self.object(value, "`Flags` is an object")?;
        let mut flags = FactoryFlags::empty();
        for m in members {
            let Node::Bool(set) = m.value.node else {
                return Err(self.fail(ErrorKind::Type, "a flag is a boolean", m.value.at));
            };
            let flag = match m.name.as_str() {
                "Classes Discardable" => FactoryFlags::CLASSES_DISCARDABLE,
                "Component Non Discardable" => FactoryFlags::COMPONENT_NON_DISCARDABLE,
                "Unicode" => FactoryFlags::UNICODE,
                other => {
                    return Err(self.fail_key(
                        ErrorKind::UnknownFlag,
                        "no such factory flag",
                        other,
                        m.name_at,
                    ));
                }
            };
            if set {
                flags |= flag;
            }
        }
        Ok(flags)
    }

    /// `parseClasses` (`:193-345`).
    fn classes(&self, value: &Value) -> Result<Vec<ModuleClass>, Error> {
        self.array(value, "`Classes` is an array")?
            .iter()
            .map(|class| self.class(class))
            .collect()
    }

    fn class(&self, value: &Value) -> Result<ModuleClass, Error> {
        let members = self.object(value, "a class is an object")?;
        let mut seen = Vec::new();
        let mut id = None;
        let mut category = String::new();
        let mut name = String::new();
        let (mut vendor, mut version, mut sdk_version) =
            (String::new(), String::new(), String::new());
        let mut sub_categories = Vec::new();
        let (mut class_flags, mut cardinality) = (0u32, 0i32);
        let mut snapshots = Vec::new();
        for m in members {
            match m.name.as_str() {
                "CID" => {
                    self.once(&mut seen, "CID", m.name_at)?;
                    id = Some(self.class_id(&m.value)?);
                }
                "Category" => {
                    self.once(&mut seen, "Category", m.name_at)?;
                    category = self.text(&m.value)?;
                }
                "Name" => {
                    self.once(&mut seen, "Name", m.name_at)?;
                    name = self.text(&m.value)?;
                }
                "Vendor" => {
                    self.once(&mut seen, "Vendor", m.name_at)?;
                    vendor = self.text(&m.value)?;
                }
                "Version" => {
                    self.once(&mut seen, "Version", m.name_at)?;
                    version = self.text(&m.value)?;
                }
                "SDKVersion" => {
                    self.once(&mut seen, "SDKVersion", m.name_at)?;
                    sdk_version = self.text(&m.value)?;
                }
                "Sub Categories" => {
                    self.once(&mut seen, "Sub Categories", m.name_at)?;
                    sub_categories = self
                        .array(&m.value, "`Sub Categories` is an array")?
                        .iter()
                        .map(|c| self.text(c))
                        .collect::<Result<Vec<_>, _>>()?;
                }
                "Class Flags" => {
                    self.once(&mut seen, "Class Flags", m.name_at)?;
                    class_flags = u32::try_from(self.integer(&m.value, 0, i64::from(u32::MAX))?)
                        .expect("range-checked");
                }
                "Cardinality" => {
                    self.once(&mut seen, "Cardinality", m.name_at)?;
                    cardinality = i32::try_from(self.integer(
                        &m.value,
                        i64::from(i32::MIN),
                        i64::from(i32::MAX),
                    )?)
                    .expect("range-checked");
                }
                "Snapshots" => {
                    self.once(&mut seen, "Snapshots", m.name_at)?;
                    snapshots = self
                        .array(&m.value, "`Snapshots` is an array")?
                        .iter()
                        .map(|s| self.snapshot(s))
                        .collect::<Result<Vec<_>, _>>()?;
                }
                other => {
                    return Err(self.fail_key(
                        ErrorKind::UnexpectedKey,
                        "a class has no such key",
                        other,
                        m.name_at,
                    ));
                }
            }
        }
        for key in [
            "CID",
            "Category",
            "Name",
            "Vendor",
            "Version",
            "SDKVersion",
            "Class Flags",
            "Cardinality",
        ] {
            self.require(&seen, key, value.at)?;
        }
        let cardinality = match cardinality {
            0x7FFF_FFFF => Cardinality::Unlimited,
            n => Cardinality::Limited(u32::try_from(n).map_err(|_| {
                self.fail(ErrorKind::Range, "a cardinality is not negative", value.at)
            })?),
        };
        let info = ClassInfo::new(id.expect("`CID` is required above"), name, Tier::ModuleInfo)
            .with_category(Category::parse(category))
            .with_cardinality(cardinality)
            .with_vendor(vendor)
            .with_version(version)
            .with_sdk_version(sdk_version)
            .with_class_flags(ClassFlags::from_bits_retain(class_flags))
            .with_sub_categories(sub_categories.join("|"));
        Ok(ModuleClass { info, snapshots })
    }

    /// A snapshot (`:290-314`): a repeated key is not an error, the last one counts.
    fn snapshot(&self, value: &Value) -> Result<Snapshot, Error> {
        let members = self.object(value, "a snapshot is an object")?;
        let (mut path, mut scale) = (String::new(), 1.0);
        for m in members {
            match m.name.as_str() {
                "Path" => path = self.text(&m.value)?,
                "Scale Factor" => {
                    scale = self.number(&m.value)?.double;
                    if !scale.is_finite() {
                        return Err(self.fail(
                            ErrorKind::Range,
                            "a scale factor is finite",
                            m.value.at,
                        ));
                    }
                }
                other => {
                    return Err(self.fail_key(
                        ErrorKind::UnexpectedKey,
                        "a snapshot has no such key",
                        other,
                        m.name_at,
                    ));
                }
            }
        }
        if scale == 0.0 || path.is_empty() {
            return Err(self.fail(
                ErrorKind::MissingKey,
                "a snapshot needs a path and a scale factor that is not zero",
                value.at,
            ));
        }
        Ok(Snapshot::new(scale, path))
    }

    /// `parseCompatibility` (`:347-381`): other keys are ignored, a repeated one is not an error.
    fn compatibility(&self, value: &Value) -> Result<Vec<Compatibility>, Error> {
        self.array(value, "`Compatibility` is an array")?
            .iter()
            .map(|entry| {
                let members = self.object(entry, "a compatibility entry is an object")?;
                let mut new_id = None;
                let mut old_ids = Vec::new();
                for m in members {
                    match m.name.as_str() {
                        "New" => new_id = Some(self.class_id(&m.value)?),
                        "Old" => {
                            for old in self.array(&m.value, "`Old` is an array")? {
                                old_ids.push(self.class_id(old)?);
                            }
                        }
                        _ => {}
                    }
                }
                let Some(new_id) = new_id else {
                    return Err(self.fail_key(
                        ErrorKind::MissingKey,
                        "a required key is missing",
                        "New",
                        entry.at,
                    ));
                };
                if old_ids.is_empty() {
                    return Err(self.fail_key(
                        ErrorKind::MissingKey,
                        "a required key is missing",
                        "Old",
                        entry.at,
                    ));
                }
                Ok(Compatibility::new(new_id, old_ids))
            })
            .collect()
    }
}

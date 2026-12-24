mod reader;

use std::fmt;
use std::fs::File;
use std::io;
use std::str::FromStr;

use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::Unit;

use crate::compat::PluginCompatibility;
use crate::error::{Call, Error, ErrorKind};
use crate::ext::state::MAX_BLOB_LEN;
use crate::factory::{
    Cardinality, Category, ClassFlags, ClassInfo, FactoryFlags, FactoryInfo, InfoSource,
};
use crate::id::ClassId;
use crate::module::Module;
use crate::module_info_path;
use crate::stream::read_all;
use reader::{Member, Node, Number, Value};

/// What a `moduleinfo.json` holds (`ModuleInfo` of `moduleinfo.h`).
///
/// # Examples
///
/// ```
/// use tutti_vst3::FactoryInfo;
/// use tutti_vst3::ModuleInfo;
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
    /// The class, with [`InfoSource::ModuleInfo`].
    pub class: ClassInfo,
    /// The class's snapshot images (`Snapshots`); empty when the key is absent.
    pub snapshots: Vec<Snapshot>,
    /// How many snapshots of the class were left out: the SDK accepts a negative `Scale Factor`, which a
    /// [`ScaleFactor`] cannot hold.
    pub skipped_snapshots: usize,
}

impl ModuleClass {
    /// A class without snapshots.
    #[must_use]
    pub fn new(class: ClassInfo) -> ModuleClass {
        ModuleClass {
            class,
            snapshots: Vec::new(),
            skipped_snapshots: 0,
        }
    }
}

/// The scale factor of a snapshot image: a finite number above zero.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ScaleFactor;
///
/// assert_eq!(ScaleFactor::new(2.0).unwrap().get(), 2.0);
/// assert!(ScaleFactor::new(f64::NAN).is_none());
/// assert!(ScaleFactor::new(0.0).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Unit)]
#[unit(range(what = "finite and above zero", valid = |raw| raw.is_finite() && raw > 0.0))]
#[unit(Serde(feature = "serde"))]
pub struct ScaleFactor(f64);

/// A snapshot image of a class (`Snapshots` of a class).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Snapshot {
    /// The image's scale factor: 1 for `<uid>_snapshot.png`, 2 for `<uid>_snapshot_2.0x.png`.
    pub scale_factor: ScaleFactor,
    /// The image's path, relative to the bundle, **as the file wrote it**: it may hold `..` or be absolute,
    /// so join it to the bundle and check the result before opening it.
    pub path: String,
}

impl Snapshot {
    /// A snapshot image.
    #[must_use]
    pub fn new(scale_factor: ScaleFactor, path: impl Into<String>) -> Snapshot {
        Snapshot {
            scale_factor,
            path: path.into(),
        }
    }
}

/// A class that stands in for older ones (`IPluginCompatibility`, `iplugincompatibility.h`): a project that
/// holds one of the old classes can be opened with the new one. [`Module::compatibility`](crate::Module::compatibility)
/// gives those of a module.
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
pub enum ModuleInfoErrorKind {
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
/// source and no handle. It is the parser's own error, as `serde_json::Error` is the JSON reader's: it carries
/// a position the crate's [`Error`](crate::Error) has no room for, and its kinds are those of a text, not of a
/// plugin call. `From<ModuleInfoError> for crate::Error` gives the crate's error ([`ErrorKind::Malformed`](crate::ErrorKind::Malformed) of
/// "read the module info") with this one as its source.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModuleInfoError {
    kind: ModuleInfoErrorKind,
    message: &'static str,
    key: Option<String>,
    offset: usize,
    line: usize,
    column: usize,
}

impl ModuleInfoError {
    /// What kind of fault it is.
    #[must_use]
    pub fn kind(&self) -> ModuleInfoErrorKind {
        self.kind
    }

    /// The fixed description of the fault: the name `reason` of [`Error::reason`](crate::Error::reason).
    #[must_use]
    pub fn reason(&self) -> &'static str {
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

impl fmt::Display for ModuleInfoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)?;
        if let Some(key) = &self.key {
            write!(f, " ({key:?})")?;
        }
        write!(f, " at line {}, column {}", self.line, self.column)
    }
}

impl std::error::Error for ModuleInfoError {}

impl From<ModuleInfoError> for crate::Error {
    fn from(error: ModuleInfoError) -> crate::Error {
        crate::Error::with_source(
            crate::error::Call::ModuleInfo,
            crate::ErrorKind::Malformed,
            "the module info is not a valid moduleinfo.json",
            error,
        )
    }
}

/// Reads the text of a `moduleinfo.json`, by the rules in the module docs.
///
/// # Errors
///
/// A [`ModuleInfoError`] naming the first fault and where it is:
///
/// - [`ModuleInfoErrorKind::Syntax`]: the text is not JSON5 the reader accepts (including nesting past 64 levels).
/// - [`ModuleInfoErrorKind::Type`]: a value of the wrong type (an object where a string is wanted, a flag that is not a
///   boolean).
/// - [`ModuleInfoErrorKind::Range`]: a `Class Flags` or `Cardinality` that is not an integer of its range, a negative
///   cardinality, or a scale factor that is not finite.
/// - [`ModuleInfoErrorKind::DuplicateKey`], [`ModuleInfoErrorKind::UnexpectedKey`], [`ModuleInfoErrorKind::MissingKey`] (a snapshot with no
///   path or a zero scale factor is this too), [`ModuleInfoErrorKind::UnknownFlag`] and [`ModuleInfoErrorKind::InvalidClassId`]:
///   what their names say.
///
/// A fault of a `moduleinfo.json` is never a panic and never a partial result.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{ModuleInfo, ModuleInfoErrorKind};
///
/// // A key the top level does not know is an error, with its position.
/// let error = "{\n  \"Colour\": 1,\n}".parse::<ModuleInfo>().unwrap_err();
/// assert_eq!(error.kind(), ModuleInfoErrorKind::UnexpectedKey);
/// assert_eq!((error.line(), error.column()), (2, 3));
/// ```
impl FromStr for ModuleInfo {
    type Err = ModuleInfoError;

    fn from_str(text: &str) -> Result<Self, ModuleInfoError> {
        read(text, |builder, root| builder.module_info(root))
    }
}

/// The compatibility entries of a module: those of the `moduleinfo.json` in its bundle, or else those its factory's
/// compatibility class writes. The host ignores that class where there is a file (`iplugincompatibility.h`).
pub(crate) fn compatibility(
    module: &Module,
    main: MainThreadMarker,
) -> Result<Vec<Compatibility>, Error> {
    if let Some(bundle) = module.bundle() {
        match File::open(module_info_path(bundle)) {
            Ok(mut file) => return of_file(&mut file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::with_source(
                    Call::ModuleInfo,
                    ErrorKind::Io,
                    CANNOT_READ,
                    error,
                ));
            }
        }
    }
    let factory = module.factory(main);
    let class = factory
        .class_infos()?
        .filter_map(Result::ok)
        .find(|class| class.category == Category::PluginCompatibility);
    let Some(class) = class else {
        return Ok(Vec::new());
    };
    let mut json = Vec::new();
    PluginCompatibility::new(main, &factory, &class.id)?.json(&mut json)?;
    let json = String::from_utf8(json).map_err(not_compatibility)?;
    read(&json, |builder, root| builder.compatibility(root)).map_err(not_compatibility)
}

const CANNOT_READ: &str = "the moduleinfo.json cannot be read";

/// The compatibility entries of a `moduleinfo.json`.
fn of_file(file: &mut File) -> Result<Vec<Compatibility>, Error> {
    let reasons = (
        CANNOT_READ,
        CANNOT_READ,
        "the moduleinfo.json is longer than MAX_BLOB_LEN",
    );
    let bytes = read_all(file, MAX_BLOB_LEN, Call::ModuleInfo, reasons)?;
    let text = String::from_utf8(bytes).map_err(|error| {
        Error::with_source(
            Call::ModuleInfo,
            ErrorKind::Malformed,
            "the moduleinfo.json is not UTF-8",
            error,
        )
    })?;
    Ok(text.parse::<ModuleInfo>()?.compatibility)
}

fn not_compatibility(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::with_source(
        Call::Compatibility,
        ErrorKind::Malformed,
        "the plugin's compatibility JSON is not valid",
        error,
    )
}

/// Reads `text` as JSON5, and what `build` takes from it.
fn read<T>(
    text: &str,
    build: impl FnOnce(Builder<'_>, &Value) -> Result<T, ModuleInfoError>,
) -> Result<T, ModuleInfoError> {
    let located = |kind, message, key: Option<&str>, offset: usize| {
        let before = &text[..offset.min(text.len())];
        let line = 1 + before.matches('\n').count();
        let column = 1 + before.rsplit('\n').next().map_or(0, |l| l.chars().count());
        ModuleInfoError {
            kind,
            message,
            key: key.map(str::to_owned),
            offset,
            line,
            column,
        }
    };
    let root = reader::parse(text)
        .map_err(|e| located(ModuleInfoErrorKind::Syntax, e.message, None, e.at))?;
    build(Builder { located: &located }, &root)
}

type Located<'a> =
    &'a dyn Fn(ModuleInfoErrorKind, &'static str, Option<&str>, usize) -> ModuleInfoError;

struct Builder<'a> {
    located: Located<'a>,
}

impl Builder<'_> {
    fn fail(&self, kind: ModuleInfoErrorKind, message: &'static str, at: usize) -> ModuleInfoError {
        (self.located)(kind, message, None, at)
    }

    fn fail_key(
        &self,
        kind: ModuleInfoErrorKind,
        message: &'static str,
        key: &str,
        at: usize,
    ) -> ModuleInfoError {
        (self.located)(kind, message, Some(key), at)
    }

    fn text(&self, value: &Value) -> Result<String, ModuleInfoError> {
        match &value.node {
            Node::String(s) => Ok(s.clone()),
            _ => Err(self.fail(ModuleInfoErrorKind::Type, "a string is expected", value.at)),
        }
    }

    fn object<'v>(
        &self,
        value: &'v Value,
        message: &'static str,
    ) -> Result<&'v [Member], ModuleInfoError> {
        match &value.node {
            Node::Object(members) => Ok(members),
            _ => Err(self.fail(ModuleInfoErrorKind::Type, message, value.at)),
        }
    }

    fn array<'v>(
        &self,
        value: &'v Value,
        message: &'static str,
    ) -> Result<&'v [Value], ModuleInfoError> {
        match &value.node {
            Node::Array(items) => Ok(items),
            _ => Err(self.fail(ModuleInfoErrorKind::Type, message, value.at)),
        }
    }

    fn number(&self, value: &Value) -> Result<Number, ModuleInfoError> {
        match &value.node {
            Node::Number(n) => Ok(*n),
            _ => Err(self.fail(ModuleInfoErrorKind::Type, "a number is expected", value.at)),
        }
    }

    /// An integer of `min..=max` (`getInteger<T>`, `moduleinfoparser.cpp:63-77`).
    fn integer(&self, value: &Value, min: i64, max: i64) -> Result<i64, ModuleInfoError> {
        let number = self.number(value)?;
        let Some(integer) = number.integer else {
            return Err(self.fail(
                ModuleInfoErrorKind::Range,
                "an integer is expected",
                value.at,
            ));
        };
        if !(min..=max).contains(&integer) {
            return Err(self.fail(
                ModuleInfoErrorKind::Range,
                "the integer is out of range",
                value.at,
            ));
        }
        Ok(integer)
    }

    fn class_id(&self, value: &Value) -> Result<ClassId, ModuleInfoError> {
        self.text(value)?.parse().map_err(|_| {
            self.fail(
                ModuleInfoErrorKind::InvalidClassId,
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
    ) -> Result<(), ModuleInfoError> {
        if seen.contains(&name) {
            return Err(self.fail_key(
                ModuleInfoErrorKind::DuplicateKey,
                "a key may appear once",
                name,
                at,
            ));
        }
        seen.push(name);
        Ok(())
    }

    fn require(
        &self,
        seen: &[&'static str],
        name: &'static str,
        at: usize,
    ) -> Result<(), ModuleInfoError> {
        if seen.contains(&name) {
            Ok(())
        } else {
            Err(self.fail_key(
                ModuleInfoErrorKind::MissingKey,
                "a required key is missing",
                name,
                at,
            ))
        }
    }

    /// `parse` (`moduleinfoparser.cpp:383-451`).
    fn module_info(&self, root: &Value) -> Result<ModuleInfo, ModuleInfoError> {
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
                        ModuleInfoErrorKind::UnexpectedKey,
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
            if class.class.vendor.is_empty() {
                class.class.vendor.clone_from(&factory.vendor);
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
    fn factory_info(&self, value: &Value) -> Result<FactoryInfo, ModuleInfoError> {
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
    fn factory_flags(&self, value: &Value) -> Result<FactoryFlags, ModuleInfoError> {
        let members = self.object(value, "`Flags` is an object")?;
        let mut flags = FactoryFlags::empty();
        for m in members {
            let Node::Bool(set) = m.value.node else {
                return Err(self.fail(
                    ModuleInfoErrorKind::Type,
                    "a flag is a boolean",
                    m.value.at,
                ));
            };
            let flag = match m.name.as_str() {
                "Classes Discardable" => FactoryFlags::CLASSES_DISCARDABLE,
                "Component Non Discardable" => FactoryFlags::COMPONENT_NON_DISCARDABLE,
                "Unicode" => FactoryFlags::UNICODE,
                other => {
                    return Err(self.fail_key(
                        ModuleInfoErrorKind::UnknownFlag,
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
    fn classes(&self, value: &Value) -> Result<Vec<ModuleClass>, ModuleInfoError> {
        self.array(value, "`Classes` is an array")?
            .iter()
            .map(|class| self.class(class))
            .collect()
    }

    fn class(&self, value: &Value) -> Result<ModuleClass, ModuleInfoError> {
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
        let mut skipped_snapshots = 0;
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
                    for s in self.array(&m.value, "`Snapshots` is an array")? {
                        match self.snapshot(s)? {
                            Some(snapshot) => snapshots.push(snapshot),
                            None => skipped_snapshots += 1,
                        }
                    }
                }
                other => {
                    return Err(self.fail_key(
                        ModuleInfoErrorKind::UnexpectedKey,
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
                self.fail(
                    ModuleInfoErrorKind::Range,
                    "a cardinality is not negative",
                    value.at,
                )
            })?),
        };
        let info = ClassInfo::new(
            id.expect("`CID` is required above"),
            name,
            InfoSource::ModuleInfo,
        )
        .with_category(Category::parse(category))
        .with_cardinality(cardinality)
        .with_vendor(vendor)
        .with_version(version)
        .with_sdk_version(sdk_version)
        .with_class_flags(ClassFlags::from_bits_retain(class_flags))
        .with_sub_categories(sub_categories.join("|"));
        Ok(ModuleClass {
            class: info,
            snapshots,
            skipped_snapshots,
        })
    }

    /// A snapshot (`:290-318`): a repeated key is not an error, the last one counts. `None` for a snapshot the
    /// SDK accepts and a [`ScaleFactor`] cannot hold: a negative scale factor.
    fn snapshot(&self, value: &Value) -> Result<Option<Snapshot>, ModuleInfoError> {
        let members = self.object(value, "a snapshot is an object")?;
        let (mut path, mut scale) = (String::new(), 1.0);
        let mut scale_at = value.at;
        for m in members {
            match m.name.as_str() {
                "Path" => path = self.text(&m.value)?,
                "Scale Factor" => {
                    scale = self.number(&m.value)?.double;
                    scale_at = m.value.at;
                }
                other => {
                    return Err(self.fail_key(
                        ModuleInfoErrorKind::UnexpectedKey,
                        "a snapshot has no such key",
                        other,
                        m.name_at,
                    ));
                }
            }
        }
        if scale == 0.0 || path.is_empty() {
            return Err(self.fail(
                ModuleInfoErrorKind::MissingKey,
                "a snapshot needs a path and a scale factor that is not zero",
                value.at,
            ));
        }
        if scale.is_finite() && scale < 0.0 {
            return Ok(None);
        }
        let scale = ScaleFactor::new(scale).ok_or_else(|| {
            self.fail(
                ModuleInfoErrorKind::Range,
                "a scale factor is finite and above zero",
                scale_at,
            )
        })?;
        Ok(Some(Snapshot::new(scale, path)))
    }

    /// `parseCompatibility` (`:347-381`): other keys are ignored, a repeated one is not an error.
    fn compatibility(&self, value: &Value) -> Result<Vec<Compatibility>, ModuleInfoError> {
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
                        ModuleInfoErrorKind::MissingKey,
                        "a required key is missing",
                        "New",
                        entry.at,
                    ));
                };
                if old_ids.is_empty() {
                    return Err(self.fail_key(
                        ModuleInfoErrorKind::MissingKey,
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

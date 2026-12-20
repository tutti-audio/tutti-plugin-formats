//! `ipluginbase.h`: the plugin factory: what a module can create.
//!
//! One module holds one factory. It describes itself ([`Factory::info`]), lists its classes with a [`ClassInfo`]
//! each ([`Factory::class_infos`]) and creates the plugin of a class ([`Factory::create_plugin`]).
//!
//! # Using it
//!
//! 1. [`Module::factory`] gives the [`Factory`] of a loaded module. It borrows the module and is read on the main
//!    thread.
//! 2. [`class_infos`](Factory::class_infos) walks the classes in the factory's order. The count is read once;
//!    each item asks the best of `IPluginFactory3`, `2` and `1` the factory has (the item's [`source`](ClassInfo::source)
//!    says which answered), and falls back to the next older one for a class the newer call does not answer
//!    `kResultOk` for. An item the factory refuses or finds malformed is that item's `Err`, and the walk goes on
//!    with the next class.
//! 3. A [`ClassInfo`] says what a class is; classifying it (an instrument, an effect) is the app's:
//!    [`ClassInfo::sub_categories`] splits the `'|'`-separated field, and [`plug_type`] names the strings the
//!    headers define. A [`Category::AudioEffect`] class is a component; the others are its controller and
//!    compatibility classes.
//! 4. [`create_plugin`](Factory::create_plugin) makes the plugin of a component class for a
//!    [`Host`]. A class read from a bundle's `moduleinfo.json` has [`InfoSource::ModuleInfo`] and
//!    needs no module at all.
//!
//! # Errors
//!
//! Reading a class list fails with "read a class", the factory's own description with
//! "read the factory's information" and creating a plugin with "create the plugin". The plugin side that breaks
//! the header is [`ErrorKind::Malformed`] (a negative count, text that is not text), a call it declines is
//! [`ErrorKind::Refused`], and a class it cannot make is [`ErrorKind::NotFound`] or [`ErrorKind::Unsupported`].
//! Each call lists its own.
//!
//! # Examples
//!
//! List the classes, and keep what failed to read in the list:
//!
//! ```no_run
//! use tutti_vst3::factory::Category;
//! use tutti_vst3::module::Module;
//! use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
//!
//! let main = MainThreadMarker::new().expect("on the main thread");
//! let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
//! let factory = module.factory(main);
//! println!("by {}", factory.info()?.vendor);
//! for class in factory.class_infos()? {
//!     match class {
//!         Ok(class) if class.category == Category::AudioEffect => {
//!             println!("{} ({})", class.name, class.sub_categories_text());
//!         }
//!         Ok(_) => {}
//!         // One bad class is one `Err`; the next class is read.
//!         Err(error) => eprintln!("a class was skipped: {error}"),
//!     }
//! }
//! # Ok::<(), tutti_vst3::Error>(())
//! ```

use std::fmt;

use bitflags::bitflags;
use tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::{
    FUnknown, IPluginFactory, IPluginFactory2, IPluginFactory2Trait, IPluginFactory3,
    IPluginFactory3Trait, IPluginFactoryTrait, PClassInfo, PClassInfo2, PClassInfoW, PFactoryInfo,
};

use crate::bus::IoMode;
use crate::error::{Call, Error, ErrorKind};
use crate::ext::walk::{Source, walk_type};
use crate::host::Host;
use crate::id::{ClassId, InterfaceId};
use crate::module::Module;
use crate::plugin::{Inactive, Plugin, RawInterface};
use crate::text;
use crate::tresult::{Reading, read};

/// The sub-category strings the headers define (`ivstaudioprocessor.h`, `PlugType`).
pub mod plug_type {
    /// `kFx`.
    pub const FX: &str = "Fx";
    /// `kInstrument`.
    pub const INSTRUMENT: &str = "Instrument";
    /// `kInstrumentSynth`.
    pub const INSTRUMENT_SYNTH: &str = "Instrument|Synth";
    /// `kSpatial`.
    pub const SPATIAL: &str = "Spatial";
    /// `kAnalyzer`.
    pub const ANALYZER: &str = "Analyzer";
    /// `kOnlyRT`.
    pub const ONLY_REALTIME: &str = "OnlyRT";
    /// `kOnlyOfflineProcess`.
    pub const ONLY_OFFLINE_PROCESS: &str = "OnlyOfflineProcess";
    /// `kNoOfflineProcess`.
    pub const NO_OFFLINE_PROCESS: &str = "NoOfflineProcess";
    /// `kUpDownMix`.
    pub const UP_DOWN_MIX: &str = "Up-Downmix";
    /// `kSurround`.
    pub const SURROUND: &str = "Surround";
    /// `kStereo`.
    pub const STEREO: &str = "Stereo";
    /// `kMono`.
    pub const MONO: &str = "Mono";
}

bitflags! {
    /// What the factory says of itself (`PFactoryInfo::FactoryFlags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct FactoryFlags: u32 {
        /// The classes may be discarded (`kClassesDiscardable`).
        const CLASSES_DISCARDABLE = 1;
        /// The factory checks a licence (`kLicenseCheck`, deprecated).
        const LICENSE_CHECK = 1 << 1;
        /// The component may not be discarded (`kComponentNonDiscardable`).
        const COMPONENT_NON_DISCARDABLE = 1 << 3;
        /// The factory takes Unicode (`kUnicode`).
        const UNICODE = 1 << 4;
    }
}

bitflags! {
    /// What a component class says of itself (`PClassInfo2::classFlags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ClassFlags: u32 {
        /// The component can be distributed: separate controller (`kDistributable`).
        const DISTRIBUTABLE = 1;
        /// The component supports the simple io mode (`kSimpleModeSupported`).
        const SIMPLE_MODE_SUPPORTED = 1 << 1;
    }
}

/// What the factory says of itself (`PFactoryInfo`): the vendor and what it supports.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FactoryInfo {
    /// The vendor's name.
    pub vendor: String,
    /// The vendor's web address.
    pub url: String,
    /// The vendor's contact address.
    pub email: String,
    /// The factory's flags.
    pub flags: FactoryFlags,
}

impl FactoryInfo {
    /// A factory's information from its four parts.
    #[must_use]
    pub fn new(
        vendor: impl Into<String>,
        url: impl Into<String>,
        email: impl Into<String>,
        flags: FactoryFlags,
    ) -> Self {
        Self {
            vendor: vendor.into(),
            url: url.into(),
            email: email.into(),
            flags,
        }
    }
}

/// How many instances of a class can exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Cardinality {
    /// As many as memory allows (`kManyInstances`).
    Unlimited,
    /// At most this many. Any `PClassInfo::cardinality` but `kManyInstances` (`0x7FFFFFFF`) is this; a negative
    /// one is [`ErrorKind::Malformed`].
    Limited(u32),
}

/// A class's category: one of the strings the headers define, else the factory's text.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Category {
    /// An audio module (`kVstAudioEffectClass`): a component.
    AudioEffect,
    /// A component controller (`kVstComponentControllerClass`).
    ComponentController,
    /// A plugin compatibility class (`kPluginCompatibilityClass`).
    PluginCompatibility,
    /// Any other category.
    Other(String),
}

impl fmt::Display for Category {
    /// The text the SDK gives the category: `Audio Module Class`, or the class's own text.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AudioEffect => "Audio Module Class",
            Self::ComponentController => "Component Controller Class",
            Self::PluginCompatibility => "Plugin Compatibility Class",
            Self::Other(text) => text,
        })
    }
}

impl fmt::Display for InfoSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ClassInfoUnicode => "getClassInfoUnicode",
            Self::ClassInfo2 => "getClassInfo2",
            Self::ClassInfo => "getClassInfo",
            Self::ModuleInfo => "moduleinfo.json",
        })
    }
}

impl fmt::Display for ClassInfo {
    /// `name (vendor)`, or the name alone when the class has no vendor.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.vendor.is_empty() {
            f.write_str(&self.name)
        } else {
            write!(f, "{} ({})", self.name, self.vendor)
        }
    }
}

impl Category {
    pub(crate) fn parse(text: String) -> Category {
        if text == "Audio Module Class" {
            Category::AudioEffect
        } else if text == "Component Controller Class" {
            Category::ComponentController
        } else if text == "Plugin Compatibility Class" {
            Category::PluginCompatibility
        } else {
            Category::Other(text)
        }
    }
}

/// Where a [`ClassInfo`] came from: which factory call answered, or the bundle's `moduleinfo.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum InfoSource {
    /// `getClassInfoUnicode` (`IPluginFactory3`): the richest.
    ClassInfoUnicode,
    /// `getClassInfo2` (`IPluginFactory2`).
    ClassInfo2,
    /// `getClassInfo` (`IPluginFactory`): the fallback.
    ClassInfo,
    /// The bundle's `moduleinfo.json`: no factory call was made, and the module was not loaded.
    ModuleInfo,
}

/// One class of a factory.
///
/// A class a factory answered is read with [`Factory::class_infos`]; one read from a bundle's
/// `moduleinfo.json` (the opt-in `moduleinfo` feature) has [`InfoSource::ModuleInfo`]. [`new`](Self::new) and
/// the `with_` methods build one from parts; the other fields are public.
///
/// # Examples
///
/// ```
/// use tutti_vst3::factory::{Cardinality, ClassInfo, InfoSource};
/// use tutti_vst3::id::inline_uid;
///
/// let class = ClassInfo::new(inline_uid(1, 2, 3, 4), "Synth", InfoSource::ClassInfo)
///     .with_cardinality(Cardinality::Limited(1))
///     .with_sub_categories("Instrument|Synth");
/// assert_eq!(class.name, "Synth");
/// assert_eq!(class.sub_categories().collect::<Vec<_>>(), ["Instrument", "Synth"]);
/// assert_eq!(class.source, InfoSource::ClassInfo);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ClassInfo {
    /// The class id.
    pub id: ClassId,
    /// How many instances may exist.
    pub cardinality: Cardinality,
    /// The category.
    pub category: Category,
    /// The class's name.
    pub name: String,
    /// The vendor; the factory's when the class gave none (and always the factory's at [`InfoSource::ClassInfo`], which
    /// carries none).
    pub vendor: String,
    /// The class's version; empty at [`InfoSource::ClassInfo`].
    pub version: String,
    /// The SDK version the class was built with (`PClassInfo2::sdkVersion`); empty at [`InfoSource::ClassInfo`].
    pub sdk_version: String,
    /// The class flags; empty at [`InfoSource::ClassInfo`].
    pub class_flags: ClassFlags,
    /// Where the class came from: which factory call answered, or the bundle's `moduleinfo.json`.
    pub source: InfoSource,
    sub_categories: String,
}

impl ClassInfo {
    /// Whether the class lists the sub-category `name` (`Fx`, `Instrument`, ...), compared exactly.
    #[must_use]
    pub fn has_sub_category(&self, name: &str) -> bool {
        self.sub_categories().any(|s| s == name)
    }

    /// Whether the class is an effect: it lists the sub-category `Fx`.
    #[must_use]
    pub fn is_effect(&self) -> bool {
        self.has_sub_category("Fx")
    }

    /// Whether the class is an instrument: it lists the sub-category `Instrument`.
    #[must_use]
    pub fn is_instrument(&self) -> bool {
        self.has_sub_category("Instrument")
    }

    /// A class of this `id` and `name`, as `source` reports it: every other field is empty and the cardinality
    /// is [`Cardinality::Unlimited`].
    #[must_use]
    pub fn new(id: ClassId, name: impl Into<String>, source: InfoSource) -> Self {
        Self {
            id,
            cardinality: Cardinality::Unlimited,
            category: Category::Other(String::new()),
            name: name.into(),
            vendor: String::new(),
            version: String::new(),
            sdk_version: String::new(),
            class_flags: ClassFlags::empty(),
            sub_categories: String::new(),
            source,
        }
    }

    /// With this cardinality.
    #[must_use]
    pub fn with_cardinality(mut self, cardinality: Cardinality) -> Self {
        self.cardinality = cardinality;
        self
    }

    /// With this category.
    #[must_use]
    pub fn with_category(mut self, category: Category) -> Self {
        self.category = category;
        self
    }

    /// With this vendor.
    #[must_use]
    pub fn with_vendor(mut self, vendor: impl Into<String>) -> Self {
        self.vendor = vendor.into();
        self
    }

    /// With this version.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// With this SDK version.
    #[must_use]
    pub fn with_sdk_version(mut self, sdk_version: impl Into<String>) -> Self {
        self.sdk_version = sdk_version.into();
        self
    }

    /// With these class flags.
    #[must_use]
    pub fn with_class_flags(mut self, class_flags: ClassFlags) -> Self {
        self.class_flags = class_flags;
        self
    }

    /// With these sub-categories, as the `'|'`-separated text of [`sub_categories_text`](Self::sub_categories_text).
    #[must_use]
    pub fn with_sub_categories(mut self, sub_categories: impl Into<String>) -> Self {
        self.sub_categories = sub_categories.into();
        self
    }

    /// The `'|'`-separated sub-categories (`Fx`, `Instrument|Synth`, ...) as one text; empty at [`InfoSource::ClassInfo`].
    #[must_use]
    pub fn sub_categories_text(&self) -> &str {
        &self.sub_categories
    }

    /// The sub-categories, split at `'|'`; an empty part is left out.
    pub fn sub_categories(&self) -> impl Iterator<Item = &str> {
        self.sub_categories.split('|').filter(|s| !s.is_empty())
    }
}

fn malformed(operation: Call, reason: &'static str) -> Error {
    Error::malformed(operation, reason)
}

/// A module's factory: what the module says of itself and the classes it can create.
///
/// It borrows the [`Module`] it came from ([`Module::factory`]) and is read on the main thread. See the
/// [module docs](self).
pub struct Factory<'m> {
    pub(crate) module: &'m Module,
    pub(crate) main: MainThreadMarker,
    pub(crate) factory: ComPtr<IPluginFactory>,
    factory2: Option<ComPtr<IPluginFactory2>>,
    factory3: Option<ComPtr<IPluginFactory3>>,
}

impl std::fmt::Debug for Factory<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Factory")
            .field("module", &self.module)
            .finish_non_exhaustive()
    }
}

impl<'m> Factory<'m> {
    pub(crate) fn new(module: &'m Module, main: MainThreadMarker) -> Self {
        let raw = module.data.factory_ptr();
        // SAFETY: the module's owned reference is valid while the module lives; the new `ComPtr` adds its own.
        let factory = unsafe { tutti_vst3_sys::ComRef::from_raw_unchecked(raw) }.to_com_ptr();
        let factory2 = factory.cast::<IPluginFactory2>();
        let factory3 = factory.cast::<IPluginFactory3>();
        if let Some(f3) = &factory3
            && let Some(context) = module.data.host_context_once()
            && let Some(ctx) = context.as_com_ref::<tutti_vst3_sys::Steinberg::FUnknown>()
        {
            // SAFETY: the context object lives as long as the module's slot.
            unsafe { f3.setHostContext(ctx.as_ptr()) };
        }
        Self {
            module,
            main,
            factory,
            factory2,
            factory3,
        }
    }

    /// What the factory says of itself (`getFactoryInfo`).
    ///
    /// # Errors
    ///
    /// "read the factory's information": [`ErrorKind::Refused`] (or the kind the plugin's answer names) when the factory
    /// does not answer `kResultOk`, [`ErrorKind::Malformed`] for text that is not UTF-8.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_vst3::module::Module;
    /// # let main = tutti_vst3::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// # let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// let info = module.factory(main).info()?;
    /// println!("{} <{}>", info.vendor, info.email);
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn info(&self) -> Result<FactoryInfo, Error> {
        // SAFETY: an all-zero `PFactoryInfo` is valid plain data.
        let mut raw: PFactoryInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe { self.factory.getFactoryInfo(&mut raw) };
        crate::tresult::only_ok(
            Call::FactoryInfo,
            r,
            "the factory declined to give its information",
        )?;
        let t = |bytes: &[std::ffi::c_char]| {
            text::utf8(bytes)
                .ok_or_else(|| malformed(Call::FactoryInfo, "the factory's text is not UTF-8"))
        };
        Ok(FactoryInfo {
            vendor: t(&raw.vendor)?,
            url: t(&raw.url)?,
            email: t(&raw.email)?,
            flags: FactoryFlags::from_bits_retain(raw.flags as u32),
        })
    }

    /// The classes, in the factory's order. `len` is `countClasses` read once; an item the factory
    /// refuses or finds malformed is that item's `Err` and the walk goes on. The iterator is exact-sized
    /// (`len` is what is left to read) and fused.
    ///
    /// An item is read with `getClassInfoUnicode` when the factory has `IPluginFactory3`, and where that does
    /// not answer `kResultOk` for the index, with `getClassInfo2` and then `getClassInfo`, as the SDK does.
    ///
    /// # Errors
    ///
    /// The call itself fails with "read a class" and [`ErrorKind::Malformed`] when the count is
    /// negative, and with "read the factory's information" as [`info`](Self::info) when the factory's own information
    /// (whose vendor a class without one takes) cannot be read.
    ///
    /// Each item fails with "read a class": [`ErrorKind::Refused`] (or the kind the plugin's answer
    /// names) when no call answers `kResultOk` for the index, [`ErrorKind::Malformed`] for text that is not
    /// UTF-8 (UTF-16 with an unpaired surrogate at the unicode tier) or a negative cardinality.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::factory::Category;
    /// # use tutti_vst3::module::Module;
    /// # let main = tutti_vst3::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// # let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// let factory = module.factory(main);
    /// for class in factory.class_infos()? {
    ///     let class = class?;
    ///     if class.category == Category::AudioEffect {
    ///         println!("{} by {}", class.name, class.vendor);
    ///     }
    /// }
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn class_infos(&self) -> Result<ClassInfos<'_, 'm>, Error> {
        // SAFETY: a plain query.
        let count = unsafe { self.factory.countClasses() };
        let Ok(len) = usize::try_from(count) else {
            return Err(malformed(
                Call::ClassInfo,
                "the factory counted a negative number of classes",
            ));
        };
        let vendor = self.info()?.vendor;
        Ok(ClassInfos::new(
            Call::ClassInfo,
            Ok(len),
            ClassSource {
                factory: self,
                vendor,
            },
        ))
    }

    /// The class named `id`, by a scan of the classes.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when the factory lists no such class. As [`class_infos`](Self::class_infos) and its items. The first item that fails ends the scan with its
    /// error, even if the class would come later.
    pub fn class_info(&self, id: &ClassId) -> Result<ClassInfo, Error> {
        for info in self.class_infos()? {
            let info = info?;
            if info.id == *id {
                return Ok(info);
            }
        }
        Err(Error::new(
            Call::ClassInfo,
            ErrorKind::NotFound,
            "the factory lists no class with this id",
        ))
    }

    /// Creates the plugin of class `class`: the component, its controller (a separate class or the component
    /// itself), the connection between them and the component handler.
    ///
    /// When `io_mode` is `Some`, `setIoMode` runs between `createInstance` and `initialize`; its
    /// `kNotImplemented` is success. A plugin without an edit controller is legal
    /// ([`Plugin::has_controller`](crate::plugin::Plugin::has_controller)).
    ///
    /// # Errors
    ///
    /// "create the plugin", except that a refused `connect` (either of the two
    /// connections of a two-component plugin) is "connect the components", and a controller whose parameters
    /// cannot be listed has "read a parameter":
    ///
    /// - [`ErrorKind::NotFound`] for an id the factory does not list or cannot create (also for the controller's class
    ///   of a two-component plugin). The class's [`ClassInfo`] is read first, as [`class_info`](Self::class_info)
    ///   reads it, and its errors are that call's.
    /// - [`ErrorKind::Unsupported`] when the class has no `IComponent`, or the component no `IAudioProcessor` or
    ///   `IPluginBase`.
    /// - [`ErrorKind::Refused`] when a call declines (`setIoMode` may answer `kNotImplemented`; `initialize` of
    ///   the component and of a separate controller, `setComponentHandler` and `connect` must answer
    ///   `kResultOk`), or the kind the plugin's answer names (`kNotImplemented` of a call that needs it is
    ///   [`ErrorKind::Unsupported`], `kNotInitialized` is [`ErrorKind::WrongState`], `kOutOfMemory` is
    ///   [`ErrorKind::OutOfMemory`]).
    /// - [`ErrorKind::Malformed`] for a reply that cannot be a legal answer, for a two-component plugin whose
    ///   parts lack `IConnectionPoint`, and for a controller whose parameter count is negative or above what
    ///   the binding supports.
    ///
    /// What was initialized is terminated before the error returns.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::host::Host;
    /// # use tutti_vst3::module::Module;
    /// # let main = tutti_vst3::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// # let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// let factory = module.factory(main);
    /// let class = factory.class_infos()?.next().expect("a class")?;
    /// let host = Host::new(main, "my host")?;
    /// let plugin = factory.create_plugin(&class.id, &host, None)?;
    /// plugin.close().map_err(tutti_vst3::Error::from)?;
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn create_plugin(
        &self,
        class: &ClassId,
        host: &Host,
        io_mode: Option<IoMode>,
    ) -> Result<Plugin<Inactive>, Error> {
        crate::plugin::create(self, class, host, io_mode)
    }

    /// One class, as the SDK reads it: `getClassInfoUnicode`, and where the factory does not answer
    /// `kResultOk` for that index, `getClassInfo2`, and then `getClassInfo`.
    fn read_class(&self, index: i32, vendor: &str) -> Result<ClassInfo, Error> {
        let op = Call::ClassInfo;
        let utf8 = |b: &[std::ffi::c_char]| {
            text::utf8(b).ok_or_else(|| malformed(op, "a class's text is not UTF-8"))
        };
        let utf16 = |u: &[u16]| {
            text::utf16(u).ok_or_else(|| malformed(op, "a class's text has an unpaired surrogate"))
        };
        let cardinality = |n: i32| match n {
            0x7FFF_FFFF => Ok(Cardinality::Unlimited),
            n => u32::try_from(n)
                .map(Cardinality::Limited)
                .map_err(|_| malformed(op, "a class's cardinality is negative")),
        };
        if let Some(f3) = &self.factory3 {
            // SAFETY: an all-zero `PClassInfoW` is valid plain data.
            let mut raw: PClassInfoW = unsafe { std::mem::zeroed() };
            // SAFETY: `raw` is the plugin's out-parameter.
            let r = unsafe { f3.getClassInfoUnicode(index, &mut raw) };
            if read(r) == Reading::Ok {
                return Ok(ClassInfo {
                    id: ClassId::from_tuid(raw.cid),
                    cardinality: cardinality(raw.cardinality)?,
                    category: Category::parse(utf8(&raw.category)?),
                    name: utf16(&raw.name)?,
                    vendor: non_empty(utf16(&raw.vendor)?, vendor),
                    version: utf16(&raw.version)?,
                    sdk_version: utf16(&raw.sdkVersion)?,
                    class_flags: ClassFlags::from_bits_retain(raw.classFlags),
                    sub_categories: utf8(&raw.subCategories)?,
                    source: InfoSource::ClassInfoUnicode,
                });
            }
        }
        if let Some(f2) = &self.factory2 {
            // SAFETY: an all-zero `PClassInfo2` is valid plain data.
            let mut raw: PClassInfo2 = unsafe { std::mem::zeroed() };
            // SAFETY: `raw` is the plugin's out-parameter.
            let r = unsafe { f2.getClassInfo2(index, &mut raw) };
            if read(r) == Reading::Ok {
                return Ok(ClassInfo {
                    id: ClassId::from_tuid(raw.cid),
                    cardinality: cardinality(raw.cardinality)?,
                    category: Category::parse(utf8(&raw.category)?),
                    name: utf8(&raw.name)?,
                    vendor: non_empty(utf8(&raw.vendor)?, vendor),
                    version: utf8(&raw.version)?,
                    sdk_version: utf8(&raw.sdkVersion)?,
                    class_flags: ClassFlags::from_bits_retain(raw.classFlags),
                    sub_categories: utf8(&raw.subCategories)?,
                    source: InfoSource::ClassInfo2,
                });
            }
        }
        // SAFETY: an all-zero `PClassInfo` is valid plain data.
        let mut raw: PClassInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe { self.factory.getClassInfo(index, &mut raw) };
        crate::tresult::only_ok(op, r, "the factory declined to describe a class it counted")?;
        Ok(ClassInfo {
            id: ClassId::from_tuid(raw.cid),
            cardinality: cardinality(raw.cardinality)?,
            category: Category::parse(utf8(&raw.category)?),
            name: utf8(&raw.name)?,
            vendor: vendor.to_owned(),
            version: String::new(),
            sdk_version: String::new(),
            class_flags: ClassFlags::empty(),
            sub_categories: String::new(),
            source: InfoSource::ClassInfo,
        })
    }

    /// `createInstance` of `class` asking for interface `I`.
    pub(crate) fn raw_create<I: tutti_vst3_sys::Interface>(
        &self,
        class: &ClassId,
    ) -> Result<ComPtr<I>, Error> {
        self.create_object(Call::CreatePlugin, class, I::IID.as_ptr().cast())
    }

    /// `createInstance` of `class` asking for the interface `iid` names, as an opaque ref-counted pointer
    /// with no safe method on it: the object is created on its own, with no host context, no `initialize` and
    /// no connection, so what it needs of the host before use is the caller's. The caller's value releases the
    /// reference (on the main thread, which this factory is on, as `Release` runs plugin code).
    ///
    /// The [`RawInterface`] borrows the factory and so the module: the object's code stays loaded while it
    /// lives. Using the pointer is the caller's `unsafe`: cast it to the C type `iid` names and call it under
    /// the header's thread rules.
    ///
    /// # Errors
    ///
    /// "create an instance": [`ErrorKind::NotFound`] when the factory has no such class (`kResultFalse`);
    /// [`ErrorKind::Unsupported`] when the class does not offer the interface (`kNoInterface`);
    /// [`ErrorKind::Refused`] (or the kind the plugin's answer names) for any other answer but `kResultOk`;
    /// [`ErrorKind::Malformed`] when it answers `kResultOk` with a null object.
    pub fn raw_create_instance(
        &self,
        class: &ClassId,
        iid: &InterfaceId,
    ) -> Result<RawInterface<'_>, Error> {
        let bytes: [std::ffi::c_char; 16] = iid.to_bytes().map(|b| b as std::ffi::c_char);
        let object = self.create_object::<FUnknown>(Call::CreateInstance, class, bytes.as_ptr())?;
        Ok(RawInterface::new(object))
    }

    /// `createInstance` of `class` for the 16-byte interface id at `iid`, named `call` in an error.
    fn create_object<I: tutti_vst3_sys::Interface>(
        &self,
        call: Call,
        class: &ClassId,
        iid: *const std::ffi::c_char,
    ) -> Result<ComPtr<I>, Error> {
        let mut cid = class.to_tuid();
        let mut obj: *mut std::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `cid` is a 16-byte TUID; `iid` points at 16 bytes; `obj` is the out-pointer.
        let r = unsafe { self.factory.createInstance(cid.as_mut_ptr(), iid, &mut obj) };
        match read(r) {
            Reading::Ok => {}
            Reading::False => {
                return Err(
                    Error::new(call, ErrorKind::NotFound, "the factory has no such class")
                        .with_tresult(r),
                );
            }
            Reading::NoInterface => {
                return Err(Error::new(
                    call,
                    ErrorKind::Unsupported,
                    "the class does not offer the interface asked for",
                )
                .with_tresult(r));
            }
            _ => {
                return Err(crate::tresult::refusal(
                    call,
                    r,
                    "the factory could not create the class",
                ));
            }
        }
        // SAFETY: `kResultOk` with a non-null pointer is an owned reference to the interface asked for.
        unsafe { ComPtr::from_raw(obj.cast()) }.ok_or_else(|| {
            Error::malformed(call, "createInstance answered kResultOk with a null object")
        })
    }
}

walk_type! {
    /// The classes of a factory: see [`Factory::class_infos`]. An item the factory refuses is that item's `Err`
    /// and the walk goes on.
    ClassInfos<'f, 'm> over ClassSource<'f, 'm> => ClassInfo
}

/// What [`ClassInfos`] reads an index with: the factory and the vendor its classes default to.
#[derive(Clone)]
pub(crate) struct ClassSource<'f, 'm> {
    factory: &'f Factory<'m>,
    vendor: String,
}

impl Source for ClassSource<'_, '_> {
    type Item = ClassInfo;

    fn read(&mut self, index: usize) -> Result<ClassInfo, Error> {
        let index = i32::try_from(index)
            .map_err(|_| malformed(Call::ClassInfo, "a class index does not fit an int32"))?;
        self.factory.read_class(index, &self.vendor)
    }
}

/// `text`, or `fallback` when `text` is empty.
fn non_empty(text: String, fallback: &str) -> String {
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text
    }
}

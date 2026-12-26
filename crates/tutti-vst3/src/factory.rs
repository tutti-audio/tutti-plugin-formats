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
use crate::ext::walk::{MAX_ITEMS, Source, checked_count, walk_type};
use crate::host::Host;
use crate::id::{ClassId, InterfaceId};
use crate::module::Module;
use crate::plugin::{Inactive, Plugin, RawInterface};
use crate::text;
use crate::tresult::{Reading, read};

bitflags! {
    /// What a module's factory says about itself (`PFactoryInfo::FactoryFlags`).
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
    /// What a plugin class says about itself (`PClassInfo2::classFlags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ClassFlags: u32 {
        /// The component can be distributed: separate controller (`kDistributable`).
        const DISTRIBUTABLE = 1;
        /// The component supports the simple io mode (`kSimpleModeSupported`).
        const SIMPLE_MODE_SUPPORTED = 1 << 1;
    }
}

/// Who made a module, and what its factory supports (`PFactoryInfo`).
///
/// [`Factory::info`] reads it.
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
    /// Creates a factory's information from its four parts.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{FactoryFlags, FactoryInfo};
    ///
    /// let info = FactoryInfo::new("Acme", "https://acme.example", "dev@acme.example", FactoryFlags::UNICODE);
    /// assert_eq!(info.vendor, "Acme");
    /// assert!(info.flags.contains(FactoryFlags::UNICODE));
    /// ```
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

/// How many instances of a plugin class can exist at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Cardinality {
    /// As many as memory allows (`kManyInstances`).
    Unlimited,
    /// At most this many. Any `PClassInfo::cardinality` but `kManyInstances` (`0x7FFFFFFF`) is
    /// this; a negative one is [`ErrorKind::Malformed`].
    Limited(u32),
}

/// What kind of thing a class is.
///
/// It is one of the strings the headers define, or else the factory's own text.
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

/// Where a [`ClassInfo`] came from: a call to the factory, or the bundle's `moduleinfo.json`.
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

/// What a module says about one plugin it can create: name, maker, category and id.
///
/// [`Factory::class_infos`] lists them. A record read from a bundle's `moduleinfo.json` (the
/// `moduleinfo` feature) has [`InfoSource::ModuleInfo`]. [`new`](Self::new) and the `with_` methods
/// build one from parts, and the fields are public for reading.
///
/// A class's *sub-categories* say what sort of plugin it is, as `Fx` for an effect or
/// `Instrument|Synth` for a synthesizer.
///
/// Classifying a class (an instrument, an effect) is your app's:
/// [`sub_categories`](Self::sub_categories) splits the `'|'`-separated field, and
/// [`plug_type`](crate::plug_type) names the strings the headers define. A
/// [`Category::AudioEffect`] class is a component; the others are its controller and compatibility
/// classes. A class read from `moduleinfo.json` needs no loaded module.
///
/// A record is an owned copy of what the module said.
///
/// # Examples
///
/// Describing a synthesizer:
///
/// ```
/// use tutti_vst3::{Cardinality, Category, ClassFlags, ClassInfo, InfoSource};
/// use tutti_vst3::inline_uid;
///
/// let class = ClassInfo::new(inline_uid(1, 2, 3, 4), "Synth", InfoSource::ClassInfo)
///     .with_cardinality(Cardinality::Limited(1))
///     .with_category(Category::AudioEffect)
///     .with_vendor("Acme")
///     .with_version("1.0.0")
///     .with_sdk_version("VST 3.8.0")
///     .with_class_flags(ClassFlags::DISTRIBUTABLE)
///     .with_sub_categories("Instrument|Synth");
///
/// assert_eq!(class.name, "Synth");
/// assert_eq!(class.sub_categories_text(), "Instrument|Synth");
/// assert_eq!(class.sub_categories().collect::<Vec<_>>(), ["Instrument", "Synth"]);
/// assert!(class.is_instrument() && !class.is_effect());
/// assert!(class.has_sub_category("Synth"));
/// assert_eq!(class.source, InfoSource::ClassInfo);
/// assert_eq!(class.to_string(), "Synth (Acme)");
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
    /// The vendor; the factory's when the class gave none (and always the factory's at
    /// [`InfoSource::ClassInfo`], which carries none).
    pub vendor: String,
    /// The class's version; empty at [`InfoSource::ClassInfo`].
    pub version: String,
    /// The SDK version the class was built with (`PClassInfo2::sdkVersion`); empty at
    /// [`InfoSource::ClassInfo`].
    pub sdk_version: String,
    /// The class flags; empty at [`InfoSource::ClassInfo`].
    pub class_flags: ClassFlags,
    /// Where the class came from: which factory call answered, or the bundle's `moduleinfo.json`.
    pub source: InfoSource,
    sub_categories: String,
}

impl ClassInfo {
    /// Returns `true` if the class lists the sub-category `name`, compared exactly.
    ///
    /// See [`ClassInfo`] for an example.
    #[must_use]
    pub fn has_sub_category(&self, name: &str) -> bool {
        self.sub_categories().any(|s| s == name)
    }

    /// Returns `true` if the class is an effect: it lists the sub-category `Fx`.
    #[must_use]
    pub fn is_effect(&self) -> bool {
        self.has_sub_category("Fx")
    }

    /// Returns `true` if the class is an instrument: it lists the sub-category `Instrument`.
    #[must_use]
    pub fn is_instrument(&self) -> bool {
        self.has_sub_category("Instrument")
    }

    /// Creates a record for the class `id`, named `name`, as `source` reports it.
    ///
    /// Every other field is empty, and the cardinality is [`Cardinality::Unlimited`]. See
    /// [`ClassInfo`] for an example.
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

    /// Sets how many instances may exist. See [`ClassInfo`] for an example.
    #[must_use]
    pub fn with_cardinality(mut self, cardinality: Cardinality) -> Self {
        self.cardinality = cardinality;
        self
    }

    /// Sets the category. See [`ClassInfo`] for an example.
    #[must_use]
    pub fn with_category(mut self, category: Category) -> Self {
        self.category = category;
        self
    }

    /// Sets the vendor. See [`ClassInfo`] for an example.
    #[must_use]
    pub fn with_vendor(mut self, vendor: impl Into<String>) -> Self {
        self.vendor = vendor.into();
        self
    }

    /// Sets the version. See [`ClassInfo`] for an example.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// Sets the SDK version. See [`ClassInfo`] for an example.
    #[must_use]
    pub fn with_sdk_version(mut self, sdk_version: impl Into<String>) -> Self {
        self.sdk_version = sdk_version.into();
        self
    }

    /// Sets the class flags. See [`ClassInfo`] for an example.
    #[must_use]
    pub fn with_class_flags(mut self, class_flags: ClassFlags) -> Self {
        self.class_flags = class_flags;
        self
    }

    /// Sets the sub-categories, as the `'|'`-separated text that
    /// [`sub_categories_text`](Self::sub_categories_text) returns.
    ///
    /// See [`ClassInfo`] for an example.
    #[must_use]
    pub fn with_sub_categories(mut self, sub_categories: impl Into<String>) -> Self {
        self.sub_categories = sub_categories.into();
        self
    }

    /// Returns the sub-categories as one `'|'`-separated text, such as `Instrument|Synth`.
    ///
    /// It is empty at [`InfoSource::ClassInfo`].
    #[must_use]
    pub fn sub_categories_text(&self) -> &str {
        &self.sub_categories
    }

    /// Returns the sub-categories one at a time, split at `'|'`. Empty parts are left out.
    pub fn sub_categories(&self) -> impl Iterator<Item = &str> {
        self.sub_categories.split('|').filter(|s| !s.is_empty())
    }
}

fn malformed(operation: Call, reason: &'static str) -> Error {
    Error::malformed(operation, reason)
}

/// A module's list of plugins, and the way to create them.
///
/// Every VST 3 module has one *factory*. A *class* is one kind of plugin it can create. The factory
/// borrows the [`Module`] it came from ([`Module::factory`]) and is used on the main thread.
///
/// The factory is described in `ipluginbase.h`.
///
/// # Examples
///
/// Listing the effects of a module and creating the first one:
///
/// ```
/// use tutti_vst3::{Host, Module};
/// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let module = Module::open(main, path)?;
/// let factory = module.factory(main);
///
/// let class = factory
///     .class_infos()?
///     .filter_map(Result::ok)
///     .find(|class| class.is_effect())
///     .ok_or("no effect")?;
/// // The same record can be looked up again by its id.
/// assert_eq!(factory.class_info(&class.id)?, class);
///
/// let host = Host::new(main, "my host")?;
/// let plugin = factory.create_plugin(&host, &class.id)?;
/// plugin.close().map_err(tutti_vst3::Error::from)?;
/// # Ok(())
/// # }
/// ```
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

    /// Returns who made the module and what its factory supports (`getFactoryInfo`).
    ///
    /// # Errors
    ///
    /// The reason starts "read the factory's information".
    ///
    /// - [`ErrorKind::Refused`] (or the kind the plugin's answer names) if the factory does not
    ///   answer `kResultOk`.
    /// - [`ErrorKind::Malformed`] for text that is not UTF-8.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_vst3::Module;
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

    /// Returns the classes of the module, in the factory's order.
    ///
    /// The count is read once, so the iterator knows its length. It is exact-sized (`len` is what
    /// is left to read) and fused. An item the factory refuses, or finds malformed, is that item's
    /// `Err` and the walk goes on. A count above 1,048,576 (2^20) is one `Err` item of
    /// [`ErrorKind::Malformed`] and the end of the walk.
    ///
    /// An item is read with `getClassInfoUnicode` when the factory has `IPluginFactory3`. Where
    /// that does not answer `kResultOk` for the index, `getClassInfo2` and then `getClassInfo` are
    /// tried, as the SDK does.
    ///
    /// # Errors
    ///
    /// The call itself fails with "read a class" and [`ErrorKind::Malformed`] if the count is
    /// negative. It fails as [`info`](Self::info) does if the factory's information cannot be read,
    /// because a class without a vendor takes the factory's.
    ///
    /// Each item fails with "read a class":
    ///
    /// - [`ErrorKind::Refused`] (or the kind the plugin's answer names) if no call answers
    ///   `kResultOk` for the index.
    /// - [`ErrorKind::Malformed`] for text that is not UTF-8 (UTF-16 with an unpaired surrogate for
    ///   the Unicode call) or a negative cardinality.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::Category;
    /// # use tutti_vst3::Module;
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
        if count < 0 {
            return Err(malformed(
                Call::ClassInfo,
                "the factory counted a negative number of classes",
            ));
        }
        let count = checked_count(
            count.into(),
            MAX_ITEMS,
            "the factory counted more classes than a host lists",
        );
        let vendor = self.info()?.vendor;
        Ok(ClassInfos::new(
            Call::ClassInfo,
            count,
            ClassSource {
                factory: self,
                vendor,
            },
        ))
    }

    /// Returns the class with the id `id`, found by a scan of the classes.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`] if the factory lists no such class.
    /// - Otherwise as [`class_infos`](Self::class_infos) and its items. The first item that fails
    ///   ends the scan with its error, even if the class would come later.
    ///
    /// See [`Factory`] for an example.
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

    /// Creates the plugin of class `class`, ready to set up.
    ///
    /// The new plugin is initialized and connected. It has two parts, the *component* (which
    /// processes audio) and the *edit controller* (which holds the parameters and the editor
    /// window). They are one object or two classes.
    ///
    /// # The order of the calls
    ///
    /// `createInstance` and `initialize` of the component come first, then of a separate
    /// controller, then `setComponentHandler`. For a two-part plugin, `connect` of both sides
    /// follows.
    ///
    /// A two-part plugin's creation ends with the component's state given to its controller
    /// (`IComponent::getState`, then `IEditController::setComponentState` with those bytes), as the
    /// SDK's `basewrapper.cpp` does. So the controller's parameters are the component's from the
    /// start. A component that refuses or writes nothing leaves the controller uncalled. Neither
    /// side's refusal is an error here.
    ///
    /// No `setIoMode` is sent ([`create_plugin_with_io_mode`](Self::create_plugin_with_io_mode)
    /// sends one). A plugin without an edit controller is legal
    /// ([`Plugin::has_controller`](Plugin::has_controller)).
    ///
    /// # Errors
    ///
    /// The reason starts "create the plugin". A refused `connect` (either of the two connections of
    /// a two-part plugin) is "connect the components", and a controller whose parameters cannot be
    /// listed is "read a parameter".
    ///
    /// - [`ErrorKind::NotFound`] for an id the factory does not list or cannot create (also for the
    ///   controller's class of a two-part plugin). The class's [`ClassInfo`] is read first, as
    ///   [`class_info`](Self::class_info) reads it, and its errors are that call's.
    /// - [`ErrorKind::Unsupported`] if the class has no `IComponent`, or the component no
    ///   `IAudioProcessor` or `IPluginBase`.
    /// - [`ErrorKind::Refused`] if a call declines (`setIoMode` may answer `kNotImplemented`;
    ///   `initialize` of the component and of a separate controller, `setComponentHandler` and
    ///   `connect` must answer `kResultOk`), or the kind the plugin's answer names
    ///   (`kNotImplemented` of a call that needs it is [`ErrorKind::Unsupported`],
    ///   `kNotInitialized` is [`ErrorKind::WrongState`], `kOutOfMemory` is
    ///   [`ErrorKind::OutOfMemory`]).
    /// - [`ErrorKind::Malformed`] for a reply that cannot be a legal answer, for a two-part plugin
    ///   whose parts lack `IConnectionPoint`, and for a controller whose parameter count is
    ///   negative or above what the binding supports.
    ///
    /// What was initialized is terminated before the error returns.
    ///
    /// Both parts are initialized with the host context. The component's `getControllerClassId`
    /// names the class of a separate controller. The two are connected through `IConnectionPoint`,
    /// by proxies that deliver on the main thread, and the controller is given the component
    /// handler.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::Host;
    /// # use tutti_vst3::Module;
    /// # let main = tutti_vst3::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// # let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// let factory = module.factory(main);
    /// let class = factory.class_infos()?.next().expect("a class")?;
    /// let host = Host::new(main, "my host")?;
    /// let plugin = factory.create_plugin(&host, &class.id)?;
    /// plugin.close().map_err(tutti_vst3::Error::from)?;
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn create_plugin(&self, host: &Host, class: &ClassId) -> Result<Plugin<Inactive>, Error> {
        crate::plugin::create(self, class, host, None)
    }

    /// Creates the plugin, and tells it how it is going to be used.
    ///
    /// It is [`create_plugin`](Self::create_plugin) with `setIoMode` between `createInstance` and
    /// `initialize`. A plugin that answers `kNotImplemented` to it is taken as success.
    ///
    /// # Errors
    ///
    /// Those of [`create_plugin`](Self::create_plugin). A `setIoMode` that declines is
    /// [`ErrorKind::Refused`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Host, IoMode};
    /// # use tutti_vst3::Module;
    /// # let main = tutti_vst3::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// # let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// let factory = module.factory(main);
    /// let class = factory.class_infos()?.next().expect("a class")?;
    /// let host = Host::new(main, "my host")?;
    /// let plugin = factory.create_plugin_with_io_mode(&host, &class.id, IoMode::OfflineProcessing)?;
    /// # let _ = plugin;
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn create_plugin_with_io_mode(
        &self,
        host: &Host,
        class: &ClassId,
        io_mode: IoMode,
    ) -> Result<Plugin<Inactive>, Error> {
        crate::plugin::create(self, class, host, Some(io_mode))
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

    /// Creates an object of `class` for the interface `iid`, as a bare pointer.
    ///
    /// Use it for an interface this crate has no safe wrapper for. The object is created on its
    /// own, with no host context, no `initialize` and no connection, so what it needs of the host
    /// before use is the caller's. The returned value releases the reference when it drops, on the
    /// main thread this factory is on, because `Release` runs plugin code.
    ///
    /// The [`RawInterface`] borrows the factory and so the module: the object's code stays loaded
    /// while it lives. It has no safe method. Using the pointer is the caller's `unsafe`: cast it
    /// to the C type `iid` names and call it under the header's thread rules.
    ///
    /// # Errors
    ///
    /// The reason starts "create an instance".
    ///
    /// - [`ErrorKind::NotFound`] if the factory has no such class (`kResultFalse`).
    /// - [`ErrorKind::Unsupported`] if the class does not offer the interface (`kNoInterface`).
    /// - [`ErrorKind::Refused`] (or the kind the plugin's answer names) for any other answer but
    ///   `kResultOk`.
    /// - [`ErrorKind::Malformed`] if it answers `kResultOk` with a null object.
    ///
    /// # Examples
    ///
    /// Asking the test plugin's effect for `IComponent`:
    ///
    /// ```
    /// use tutti_vst3::InterfaceId;
    /// # use tutti_vst3::Module;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.filter_map(Result::ok).find(|c| c.is_effect()).ok_or("none")?;
    ///
    /// let icomponent = InterfaceId::from_inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
    /// let object = factory.raw_create_instance(&class.id, &icomponent)?;
    /// drop(object); // releases the reference
    /// # Ok(())
    /// # }
    /// ```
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
    /// The classes of a factory: see [`Factory::class_infos`].
    ///
    /// An item the factory refuses is that item's `Err` and the walk goes on.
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

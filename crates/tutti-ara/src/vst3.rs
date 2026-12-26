//! ARA for VST 3 plug-ins: finding a plug-in's factory and binding instances of it.
//!
//! * [`factory`] gives the [`Factory`] of a loaded plug-in, read from its own module.
//! * [`factories`] lists a module's ARA main factory classes, each paired with the audio class of
//!   the same name ([`AraFactories::classes`]), and [`AraFactories::for_class`] gives the
//!   [`Factory`] of one.
//! * [`bind`] binds a not-yet-configured component to a [`DocumentController`] and gives its
//!   [`ExtensionInstance`].
//! * [`playback_renderer`] makes the playback renderer view over the borrow of the plug-in in its
//!   not-active type.
//! * [`entry_point`] says which entry point a bind went through.
//!
//! # Examples
//!
//! From a freshly loaded plug-in to one that plays a region:
//!
//! ```no_run
//! use tutti_ara::tutti_rt_main_thread::MainThreadMarker;
//! use tutti_ara::tutti_vst3::{Inactive, Plugin};
//! use tutti_ara::vst3;
//! use tutti_ara::*;
//!
//! fn open(
//!     plugin: &mut Plugin<Inactive>,
//!     main: MainThreadMarker,
//!     audio: impl AudioAccess,
//!     region: PlaybackRegionId,
//! ) -> Result<(DocumentController, ExtensionInstance), Box<dyn std::error::Error>> {
//!     let factory = vst3::factory(main, plugin)?.ok_or("this plug-in has no ARA")?;
//!     let init = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
//!     let services = HostServices::builder(audio).build();
//!     let controller = init.create_controller(main, services, &DocumentProperties::new())?;
//!
//!     // Bind before the component is activated or given any state.
//!     let mut bound = vst3::bind(plugin, &controller, Roles::all(), Roles::all())?;
//!
//!     // ... create the model, with `region` in it, in an edit cycle ...
//!
//!     vst3::playback_renderer(&mut bound, plugin)?.add_region(region)?;
//!     Ok((controller, bound))
//! }
//! ```
//!
//! # The module outlives what it made
//!
//! The `IMainFactory` object that gave `getFactory` must live "throughout the lifetime of the
//! object that provided it", longer than the `ARAFactory` is read. So the [`Factory`] made by
//! [`AraFactories::for_class`] keeps a clone of the [`Module`] **and** the object, and releases the
//! object (on the main thread, as COM `Release` runs plug-in code) before the module can unload.
//!
//! The module's own rule does the rest: a `Module` stays loaded while a clone lives, so the
//! [`Initialized`](crate::Initialized) and every controller made from the factory keep the library
//! loaded, and the exit hook runs when the last of them has gone. A factory dropped off the main
//! thread leaks the object (never released, never touched again) instead of running its `Release`
//! there.
//!
//! # Threads
//!
//! `tutti-vst3` enters a [`RealtimeScope`](tutti_rt_scope::RealtimeScope) around every audio-thread
//! call it makes into a plug-in not set up offline (`process`, `flush`, `setProcessing` and
//! `getTailSamples` on the audio thread). So this crate's [`HeadTailTimes`](crate::HeadTailTimes)
//! and other render-thread calls know they are on a render thread without your application doing
//! anything.
//!
//! A `tutti_rt_lock` lock taken inside a scope and the drop of a `ControlDrop` panic in a debug
//! build. An allocation is not caught by the scope, only by a checking global allocator that asks
//! `RealtimeScope::is_inside` (see the crate docs).
//!
//! A thread your application runs a plug-in's processing on outside `tutti-vst3`'s calls must mark
//! itself with a scope. The binding itself never takes a lock or allocates on those calls.
//!
//! # Latency
//!
//! "The latency must be read after the bind": read `getLatencySamples` after [`bind`] (and after
//! the first region is added to a playback renderer) and not before.

use std::ffi::c_void;
use std::marker::PhantomData;

use tutti_ara_sys as sys;
use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_vst3::{
    Category, ClassId, Inactive, InterfaceId, Main, Module, Plugin, PreActive, RawInterface,
};

use crate::controller::DocumentController;
use crate::error::{Error, ErrorKind};
use crate::factory::{Companion, Factory};
use crate::roles::{Bind, ExtensionInstance, PlaybackRenderer, Roles, check_factory};

/// `FUnknown`'s three methods, which every interface's table starts with.
#[repr(C)]
struct UnknownVtbl {
    query_interface: *const c_void,
    add_ref: *const c_void,
    release: *const c_void,
}

/// `ARA::IMainFactory` (`ARAVST3.h` line 106).
#[repr(C)]
struct MainVtbl {
    base: UnknownVtbl,
    get_factory: unsafe extern "system" fn(*mut c_void) -> *const sys::ARAFactory,
}

/// `ARA::IPlugInEntryPoint` (line 128): `getFactory`, then the deprecated
/// `bindToDocumentController`.
#[repr(C)]
struct EntryVtbl {
    base: UnknownVtbl,
    get_factory: unsafe extern "system" fn(*mut c_void) -> *const sys::ARAFactory,
    bind_to_document_controller:
        unsafe extern "system" fn(
            *mut c_void,
            sys::ARADocumentControllerRef,
        ) -> *const sys::ARAPlugInExtensionInstance,
}

/// `ARA::IPlugInEntryPoint2` (line 155).
#[repr(C)]
struct Entry2Vtbl {
    base: UnknownVtbl,
    bind_to_document_controller_with_roles:
        unsafe extern "system" fn(
            *mut c_void,
            sys::ARADocumentControllerRef,
            sys::ARAPlugInInstanceRoleFlags,
            sys::ARAPlugInInstanceRoleFlags,
        ) -> *const sys::ARAPlugInExtensionInstance,
}

fn iid(words: [u32; 4]) -> InterfaceId {
    InterfaceId::from_inline_uid(words[0], words[1], words[2], words[3])
}

/// The first word of a COM object: its table.
///
/// # Safety
///
/// `object` is a COM object whose interface has the table `V`.
unsafe fn vtable<'a, V>(object: *mut c_void) -> &'a V {
    // SAFETY: the caller guarantees the object's first word points to a `V`.
    unsafe { &**object.cast::<*const V>() }
}

/// An ARA main factory class of a module, paired with the audio class of the same name.
///
/// "The plug-in must use the same class name for the matching pair of `IMainFactory` and
/// `IAudioProcessor` classes", so a host pairs them without creating instances.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::vst3::AraClass;
///
/// fn describe(class: &AraClass) -> String {
///     let (main, audio) = (class.main_class(), class.audio_class());
///     format!("{}: factory {main:?}, processor {audio:?}", class.name())
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AraClass {
    name: String,
    main_class: ClassId,
    audio_class: ClassId,
}

impl AraClass {
    /// Returns the name both classes carry.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the id of the `IMainFactory` class.
    #[must_use]
    pub fn main_class(&self) -> ClassId {
        self.main_class
    }

    /// Returns the id of the audio class to create plug-in instances of.
    #[must_use]
    pub fn audio_class(&self) -> ClassId {
        self.audio_class
    }
}

/// The ARA classes of a VST 3 module: each main factory class (category `ARA Main Factory Class`)
/// that has an audio class of the same name, and the [`Factory`] of each.
///
/// It keeps the module loaded, and so does every [`Factory`] it gives. The CLAP side's equal is
/// [`AraFactories`], whose lookup is by plug-in id; a VST 3 plug-in is found by the
/// class pair, which [`classes`](Self::classes) lists.
#[derive(Clone, Debug)]
pub struct AraFactories {
    module: Module,
    classes: Vec<AraClass>,
}

/// The ARA classes of `module`: each main factory class (category `ARA Main Factory Class`) that
/// has an audio class of the same name.
///
/// # Errors
///
/// The module's own errors when its factory cannot be read.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::tutti_rt_main_thread::MainThreadMarker;
/// use tutti_ara::tutti_vst3::Module;
/// use tutti_ara::vst3;
///
/// fn names(main: MainThreadMarker, module: &Module) -> Result<(), tutti_ara::Error> {
///     let list = vst3::factories(main, module)?;
///     for class in list.classes() {
///         let factory = list.for_class(main, class)?;
///         println!("{}: {}", class.name(), factory.info().version());
///     }
///     Ok(())
/// }
/// ```
pub fn factories(main: MainThreadMarker, module: &Module) -> Result<AraFactories, Error> {
    const CALL: &str = "list the module's ARA classes";
    let factory = module.factory(main);
    let infos = factory
        .class_infos()
        .and_then(|infos| infos.collect::<Result<Vec<_>, _>>())
        .map_err(|source| {
            Error::with_source(
                ErrorKind::Malformed,
                CALL,
                "the factory cannot be read",
                source,
            )
        })?;
    let main_category = sys::kARAMainFactoryClass.to_str().unwrap_or_default();
    let classes = infos
        .iter()
        .filter(|class| matches!(&class.category, Category::Other(text) if text == main_category))
        .filter_map(|class| {
            infos
                .iter()
                .find(|audio| audio.category == Category::AudioEffect && audio.name == class.name)
                .map(|audio| AraClass {
                    name: class.name.clone(),
                    main_class: class.id,
                    audio_class: audio.id,
                })
        })
        .collect();
    Ok(AraFactories {
        module: module.clone(),
        classes,
    })
}

impl AraFactories {
    /// Returns the module's ARA classes, each main factory class with the audio class to create
    /// instances of.
    #[must_use]
    pub fn classes(&self) -> &[AraClass] {
        &self.classes
    }

    /// Returns how many ARA classes the module lists.
    #[must_use]
    pub fn len(&self) -> usize {
        self.classes.len()
    }

    /// Returns whether the module lists none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.classes.is_empty()
    }

    /// The ARA [`Factory`] of `class`, read from its `IMainFactory` object.
    ///
    /// The factory keeps the object and a clone of the module alive (see the module docs).
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) when `class` is not one of
    /// [`classes`](Self::classes); the module's own errors when the object cannot be created,
    /// [`Malformed`](ErrorKind::Malformed) for a null factory, for a factory whose `plugInName` is
    /// not the class's name (`ARAVST3.h` line 134) and for a factory the header does not allow (see
    /// [`Factory::from_raw`]).
    ///
    /// # Examples
    ///
    /// See [`factories`] for an example.
    pub fn for_class(&self, main: MainThreadMarker, class: &AraClass) -> Result<Factory, Error> {
        const CALL: &str = "read a VST 3 ARA factory";
        if !self.classes.contains(class) {
            return Err(Error::invalid(
                CALL,
                "the class is not one of this module's ARA classes",
            ));
        }
        let module_clone = self.module.clone();
        let factory = module_clone.factory(main);
        let object = factory
            .raw_create_instance(&class.main_class, &iid(sys::IMainFactory_iid))
            .map_err(|source| {
                Error::with_source(
                    ErrorKind::Unsupported,
                    CALL,
                    "the class gave no IMainFactory",
                    source,
                )
            })?;
        // SAFETY: the object is an `IMainFactory`, which the class and the interface id said; `getFactory` is its
        // first method and takes no argument.
        let raw = unsafe {
            let table = vtable::<MainVtbl>(object.as_ptr());
            (table.get_factory)(object.as_ptr())
        };
        // SAFETY: only the lifetime is lifted (the `RawInterface` borrows nothing but the factory's module): the keep
        // below holds the module clone and releases the object first.
        let object: RawInterface<'static> =
            unsafe { std::mem::transmute::<RawInterface<'_>, RawInterface<'static>>(object) };
        drop(factory);
        let keep = Keep {
            object: Some(object),
            _module: module_clone,
            thread: main.thread(),
        };
        // SAFETY: `raw` is the object's `ARAFactory`, valid "throughout the lifetime of the object that provided it",
        // which `keep` holds until the factory and everything made from it is gone.
        let made = unsafe { Factory::from_raw(raw, Box::new(keep), Companion::Vst3) }?;
        if made.info().plug_in_name() != class.name {
            return Err(Error::malformed(
                CALL,
                format_args!(
                    "the factory's plugInName {:?} is not the class's name {:?}",
                    made.info().plug_in_name(),
                    class.name
                ),
            ));
        }
        Ok(made)
    }
}

/// The ARA [`Factory`] of a loaded plug-in, read from its own module: the ARA class whose audio
/// class is the plug-in's class. `None` when the module has no such class.
///
/// The factory keeps the module loaded and may outlive the plug-in.
///
/// # Errors
///
/// As [`factories`] and [`AraFactories::for_class`].
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn factory<S: Main>(
    main: MainThreadMarker,
    plugin: &Plugin<S>,
) -> Result<Option<Factory>, Error> {
    let list = factories(main, plugin.module())?;
    list.classes()
        .iter()
        .find(|class| class.audio_class == *plugin.class_id())
        .map(|class| list.for_class(main, class))
        .transpose()
}

/// What keeps an `IMainFactory` object and its module alive, for as long as the [`Factory`] and
/// everything made from it.
struct Keep {
    /// The object whose `getFactory` gave the `ARAFactory`. Its borrow of the module is lifted:
    /// `module` below is dropped after it and keeps the library loaded.
    object: Option<RawInterface<'static>>,
    _module: Module,
    thread: MainThreadId,
}

// SAFETY: the object is touched only to release it, on the main thread (off it, it is leaked); the module is
// `Send + Sync` by its own type.
unsafe impl Send for Keep {}
// SAFETY: as for `Send`: nothing reads the object through a shared reference.
unsafe impl Sync for Keep {}

impl Drop for Keep {
    fn drop(&mut self) {
        if let Some(object) = self.object.take() {
            if self.thread.is_current() {
                drop(object);
            } else {
                // COM `Release` runs plug-in code, which belongs to the main thread: the object is leaked, never
                // released and never touched again.
                std::mem::forget(object);
            }
        }
    }
}

/// The entry point of the component an [`ExtensionInstance`] was bound through (see
/// [`entry_point`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryPoint {
    /// `IPlugInEntryPoint2`, which takes the roles.
    WithRoles,
    /// The deprecated `IPlugInEntryPoint`: the instance has all three roles.
    Deprecated,
}

/// Returns which entry point the bind that made `bound` went through, or `None` when it bound a
/// CLAP plug-in.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::vst3::{self, EntryPoint};
/// use tutti_ara::ExtensionInstance;
///
/// fn has_every_role(bound: &ExtensionInstance) -> bool {
///     vst3::entry_point(bound) == Some(EntryPoint::Deprecated)
/// }
/// ```
#[must_use]
pub fn entry_point(bound: &ExtensionInstance) -> Option<EntryPoint> {
    (bound.companion() == Companion::Vst3).then_some(if bound.deprecated_entry {
        EntryPoint::Deprecated
    } else {
        EntryPoint::WithRoles
    })
}

const BIND_CALL: &str = "bind a VST 3 plug-in to a document controller";

/// Binds `plugin` to `document` with the roles `assigned` among the `known` ones, and gives the
/// instance's [`ExtensionInstance`].
///
/// Call it on the main thread, on a plug-in that has not been configured or loaded state, before
/// anything else: the header allows the bind "only once during the lifetime of the IAudioProcessor
/// component, before the first call to setActive or setState or getProcessContextRequirements or
/// the creation of the GUI". The plug-in's own `Plugin::keep_until_destroyed` refuses a plug-in
/// that has been used before the plug-in's bind is called.
///
/// The component's `IPlugInEntryPoint2` is used; a plug-in with only the deprecated
/// `IPlugInEntryPoint` is bound with its `bindToDocumentController`, which "is equivalent to the
/// new call with no known roles set": it gets all three roles (`known` and `assigned` are not
/// sent). [`entry_point`] says which was used.
///
/// The plug-in counts as used for a bind as soon as the value is stored, which is before the
/// factory check and the plug-in's bind: a bind that fails after that (a factory that is not the
/// controller's, a null answer) leaves the plug-in holding a kept value that never bound, and the
/// plug-in cannot be bound again; drop it and load another. The instance's factory is matched by
/// its `factoryID`, which the header requires to equal the controller's; its `plugInName` is not
/// compared again here (it is part of the factory the controller was made from, whose name
/// `AraFactories::for_class` checks against the class).
///
/// The controller outlives the plug-in: the plug-in keeps a hold on it until it is destroyed, and
/// [`DocumentController::close`] answers `Busy` meanwhile. Read the plug-in's latency after this
/// call.
///
/// # Errors
///
/// [`InvalidInput`](ErrorKind::InvalidInput) when `assigned` is not inside `known`, when the
/// controller was made for CLAP or when the plug-in has been used (before the plug-in is reached),
/// [`Unsupported`](ErrorKind::Unsupported) when the component has no ARA entry point,
/// [`Malformed`](ErrorKind::Malformed) when its factory or its answer breaks a rule of the header
/// ([`Roles`] says which), [`Refused`](ErrorKind::Refused) when it answers null.
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn bind(
    plugin: &mut Plugin<Inactive>,
    document: &DocumentController,
    known: Roles,
    assigned: Roles,
) -> Result<ExtensionInstance, Error> {
    let entry2 = iid(sys::IPlugInEntryPoint2_iid);
    let entry1 = iid(sys::IPlugInEntryPoint_iid);
    let deprecated = plugin.raw_component_interface(&entry2).is_none();
    if deprecated && plugin.raw_component_interface(&entry1).is_none() {
        return Err(Error::in_call(
            ErrorKind::Unsupported,
            BIND_CALL,
            "the component has no IPlugInEntryPoint2 or IPlugInEntryPoint",
        ));
    }
    let (known, assigned) = if deprecated {
        (Roles::all(), Roles::all())
    } else {
        (known, assigned)
    };
    let bind = Bind::new(
        document,
        Companion::Vst3,
        plugin.id().get(),
        known,
        assigned,
    )?;
    let controller = bind.controller_ref()?;
    // The value is stored first: the plug-in refuses it once used, and then nothing was sent to it. From
    // here on a failure gives the hold on the controller back at once.
    plugin
        .keep_until_destroyed(bind.value())
        .map_err(|source| {
            Error::with_source(
                ErrorKind::InvalidInput,
                BIND_CALL,
                "the plug-in cannot take a value to keep (it has already been used, or keeps one)",
                source,
            )
        })?;
    let answered = if deprecated {
        bind_deprecated(plugin, document, &bind, controller, &entry1)
    } else {
        bind_with_roles(plugin, document, &bind, controller, known, assigned)
    };
    match answered {
        Ok(instance) => {
            let mut bound =
                bind.finish(if deprecated { Roles::empty() } else { known }, instance)?;
            bound.deprecated_entry = deprecated;
            Ok(bound)
        }
        Err(error) => {
            bind.abandon();
            Err(error)
        }
    }
}

/// Checks that the factory `IPlugInEntryPoint` names is the controller's.
///
/// # Safety
///
/// `this` is a live `IPlugInEntryPoint` of the plug-in, and `vt` its table.
unsafe fn check_entry_factory(
    document: &DocumentController,
    bind: &Bind,
    this: *mut c_void,
    vt: &EntryVtbl,
) -> Result<(), Error> {
    // SAFETY: the interface's `getFactory`.
    let factory = bind.call(|| unsafe { (vt.get_factory)(this) })?;
    // SAFETY: the plug-in's factory, valid for the call.
    unsafe { check_factory(document, factory, BIND_CALL) }
}

/// The bind of a component that has only the deprecated `IPlugInEntryPoint`: the plug-in's answer.
fn bind_deprecated(
    plugin: &mut Plugin<Inactive>,
    document: &DocumentController,
    bind: &Bind,
    controller: sys::ARADocumentControllerRef,
    entry1: &InterfaceId,
) -> Result<*const sys::ARAPlugInExtensionInstance, Error> {
    let interface = plugin
        .raw_component_interface(entry1)
        .ok_or_else(|| Error::malformed(BIND_CALL, "the component lost IPlugInEntryPoint"))?;
    let this = interface.as_ptr();
    // SAFETY: an `IPlugInEntryPoint`, whose table is `EntryVtbl`.
    let vt = unsafe { vtable::<EntryVtbl>(this) };
    // SAFETY: `this` and `vt` are the interface just queried.
    unsafe { check_entry_factory(document, bind, this, vt) }?;
    bind.call(|| {
        // SAFETY: the deprecated bind with the plug-in's own controller ref, once, on the main thread,
        // before the component's first activation.
        unsafe { (vt.bind_to_document_controller)(this, controller) }
    })
}

/// The bind through `IPlugInEntryPoint2`, with the roles: the plug-in's answer. The factory is
/// checked first where the component also has `IPlugInEntryPoint`.
fn bind_with_roles(
    plugin: &mut Plugin<Inactive>,
    document: &DocumentController,
    bind: &Bind,
    controller: sys::ARADocumentControllerRef,
    known: Roles,
    assigned: Roles,
) -> Result<*const sys::ARAPlugInExtensionInstance, Error> {
    if let Some(interface) = plugin.raw_component_interface(&iid(sys::IPlugInEntryPoint_iid)) {
        let this = interface.as_ptr();
        // SAFETY: an `IPlugInEntryPoint`, whose table is `EntryVtbl`.
        let vt = unsafe { vtable::<EntryVtbl>(this) };
        // SAFETY: `this` and `vt` are the interface just queried.
        unsafe { check_entry_factory(document, bind, this, vt) }?;
    }
    let interface = plugin
        .raw_component_interface(&iid(sys::IPlugInEntryPoint2_iid))
        .ok_or_else(|| Error::malformed(BIND_CALL, "the component lost IPlugInEntryPoint2"))?;
    let this = interface.as_ptr();
    // SAFETY: an `IPlugInEntryPoint2`, whose table is `Entry2Vtbl`.
    let vt = unsafe { vtable::<Entry2Vtbl>(this) };
    bind.call(|| {
        // SAFETY: the bind with the plug-in's own controller ref and the roles, once, on the main
        // thread, before the component's first activation; `this` is the interface just queried.
        unsafe {
            (vt.bind_to_document_controller_with_roles)(
                this,
                controller,
                known.bits(),
                assigned.bits(),
            )
        }
    })
}

/// The playback renderer view of `bound`, over the borrow of `plugin` (inactive or set up, not
/// active), the plug-in `bound` was made for.
///
/// The borrow of `plugin` lasts as long as the view, so the plug-in cannot be activated meanwhile:
/// the header allows the calls only "when the plug-in is not in render-state".
///
/// # Errors
///
/// [`InvalidInput`](ErrorKind::InvalidInput) when `plugin` is not the instance `bound` was made for
/// (a plug-in of the other companion API never is) or the role was not assigned,
/// [`Gone`](ErrorKind::Gone) when the instance was destroyed.
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn playback_renderer<'a, S: PreActive>(
    bound: &'a mut ExtensionInstance,
    plugin: &'a mut Plugin<S>,
) -> Result<PlaybackRenderer<'a>, Error> {
    PlaybackRenderer::new(bound, Companion::Vst3, plugin.id().get(), PhantomData)
}

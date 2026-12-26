//! ARA for version 2 Audio Units (macOS): finding a unit's factory and binding it.
//!
//! * [`factory`] gives the [`Factory`] of a loaded unit.
//! * [`bind`] binds a unit that has not been used to a [`DocumentController`] and gives its
//!   [`ExtensionInstance`].
//! * [`playback_renderer`] makes the playback renderer view over the borrow of the inactive unit.
//!
//! # Examples
//!
//! From a freshly loaded unit to one that plays a region:
//!
//! ```no_run
//! use tutti_ara::au;
//! use tutti_ara::tutti_au::{Inactive, Plugin};
//! use tutti_ara::tutti_rt_main_thread::MainThreadMarker;
//! use tutti_ara::*;
//!
//! fn open(
//!     unit: &mut Plugin<Inactive>,
//!     main: MainThreadMarker,
//!     audio: impl AudioAccess,
//!     region: PlaybackRegionId,
//! ) -> Result<(DocumentController, ExtensionInstance), Box<dyn std::error::Error>> {
//!     let factory = au::factory(unit)?.ok_or("this unit has no ARA")?;
//!     let init = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
//!     let services = HostServices::builder(audio).build();
//!     let controller = init.create_controller(main, services, &DocumentProperties::new())?;
//!
//!     // Bind before the unit is activated or given any state.
//!     let mut bound = au::bind(unit, &controller, Roles::all(), Roles::all())?;
//!
//!     // ... create the model, with `region` in it, in an edit cycle ...
//!
//!     au::playback_renderer(&mut bound, unit)?.add_region(region)?;
//!     Ok((controller, bound))
//! }
//! ```
//!
//! # Which units
//!
//! ARA reaches a **version 2** unit through private properties of the unit. A version 3 unit speaks
//! ARA over a message channel to its extension, which this crate does not have: here such a unit
//! has no factory. Neither has a unit that the system runs in a process of its own, as it does a
//! unit of another processor architecture.
//!
//! An ARA unit carries the tag `ARA` in the system's registry (`kARAAudioComponentTag`), so that a
//! host can tell before it loads the unit. [`factory`] asks the unit itself, tagged or not.
//!
//! # The library outlives what it made
//!
//! A factory's pointers are valid "as long as the binary is loaded" (`ARAInterface.h`). The system
//! loads and unloads a unit's library as it likes, so a [`Factory`] keeps the library its code is
//! in loaded, and may outlive the unit.
//!
//! # Latency
//!
//! Read the unit's latency after [`bind`], and again after the first region is added to a playback
//! renderer.

use std::ffi::{CStr, c_void};
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use tutti_ara_sys as sys;
use tutti_au::{Inactive, Plugin, State, Status};

use crate::controller::DocumentController;
use crate::error::{Error, ErrorKind};
use crate::factory::{Companion, Factory};
use crate::roles::{Bind, ExtensionInstance, Instance, PlaybackRenderer, Roles, check_factory};

/// `kAudioUnitErr_InvalidProperty`: the unit does not have the property.
const NO_SUCH_PROPERTY: Status = Status::new(-10879);

/// The part of `ARAAudioUnitPlugInExtensionBinding` that the deprecated property has, without the
/// roles.
#[repr(C)]
struct BindingWithoutRoles {
    magic: sys::OSType,
    controller: sys::ARADocumentControllerRef,
    extension: *const sys::ARAPlugInExtensionInstance,
}

const _: () = {
    use std::mem::offset_of;
    type WithRoles = sys::ARAAudioUnitPlugInExtensionBinding;
    assert!(size_of::<BindingWithoutRoles>() == offset_of!(WithRoles, knownRoles));
    assert!(
        offset_of!(BindingWithoutRoles, controller)
            == offset_of!(WithRoles, inDocumentControllerRef)
    );
    assert!(
        offset_of!(BindingWithoutRoles, extension) == offset_of!(WithRoles, outPlugInExtension)
    );
};

/// The unit's own factory; `None` for a unit that has none, or uses the property's number for
/// something else.
fn read_factory<S: State>(
    plugin: &Plugin<S>,
    call: &'static str,
) -> Result<Option<NonNull<sys::ARAFactory>>, Error> {
    let mut data = sys::ARAAudioUnitFactory {
        inOutMagicNumber: sys::kARAAudioUnitMagic,
        outFactory: ptr::null(),
    };
    // SAFETY: the property's value is an `ARAAudioUnitFactory`, with the magic number as its input.
    match unsafe { plugin.v2_property(sys::kAudioUnitProperty_ARAFactory, &mut data) } {
        Ok(()) if data.inOutMagicNumber == sys::kARAAudioUnitMagic => {}
        Ok(()) => return Ok(None),
        Err(source) => {
            return match source.kind() {
                tutti_au::ErrorKind::Unsupported | tutti_au::ErrorKind::Refused => Ok(None),
                _ => Err(Error::with_source(
                    ErrorKind::Gone,
                    call,
                    "the unit cannot be asked for its factory",
                    source,
                )),
            };
        }
    }
    NonNull::new(data.outFactory.cast_mut())
        .map(Some)
        .ok_or_else(|| Error::malformed(call, "the unit's ARA factory is null"))
}

/// The ARA [`Factory`] of a loaded unit; `None` for a unit without ARA, and for one that ARA does
/// not reach through this module (see the [module docs](self)).
///
/// The factory keeps the unit's library loaded and may outlive the unit. Reading it leaves the unit
/// able to be bound.
///
/// # Errors
///
/// [`Malformed`](ErrorKind::Malformed) for a factory the header does not allow (see
/// [`Factory::from_raw`]) and [`Gone`](ErrorKind::Gone) for a unit that has failed.
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn factory<S: State>(plugin: &Plugin<S>) -> Result<Option<Factory>, Error> {
    const CALL: &str = "read an Audio Unit's ARA factory";
    let Some(raw) = read_factory(plugin, CALL)? else {
        return Ok(None);
    };
    // SAFETY: the unit's own factory: "All pointers herein must remain valid as long as the binary is loaded"
    // (`ARAInterface.h`), and it is while `plugin` is alive.
    unsafe { keep_factory(raw, CALL) }.map(Some)
}

/// A [`Factory`] that keeps the library of `raw` loaded.
///
/// # Safety
///
/// `raw` is an ARA factory. The library of its `createDocumentControllerWithDocument` is loaded,
/// and `raw` and all it points to stay valid, and its address its own, while the [`Factory`] lives.
unsafe fn keep_factory(
    raw: NonNull<sys::ARAFactory>,
    call: &'static str,
) -> Result<Factory, Error> {
    // SAFETY: the unit's factory, whose first field is its size.
    let size = unsafe { raw.cast::<usize>().read_unaligned() };
    if size < sys::kARAFactoryMinSize {
        return Err(Error::malformed(
            call,
            format_args!("the factory's structSize {size} is below the first revision's"),
        ));
    }
    // SAFETY: the field is in the first revision, whose size the factory has.
    let create = unsafe {
        (&raw const (*raw.as_ptr()).createDocumentControllerWithDocument).read_unaligned()
    }
    .ok_or_else(|| {
        Error::malformed(
            call,
            "the factory has no createDocumentControllerWithDocument",
        )
    })?;
    let library = Library::of(create as *const c_void)
        .ok_or_else(|| Error::malformed(call, "the factory's code is in no loaded library"))?;
    // SAFETY: the caller's; `library` keeps the code loaded while the factory lives.
    unsafe { Factory::from_raw(raw.as_ptr(), Box::new(library), Companion::Au) }
}

/// A hold on a loaded library, which stays loaded until this is dropped.
struct Library(NonNull<c_void>);

// SAFETY: `dlclose` may be called on any thread, and nothing else is done with the handle.
unsafe impl Send for Library {}
// SAFETY: as for `Send`: a shared reference does nothing.
unsafe impl Sync for Library {}

impl Library {
    /// The library that `code` is in; `None` when it is in none.
    fn of(code: *const c_void) -> Option<Self> {
        let mut info = MaybeUninit::<libc::Dl_info>::uninit();
        // SAFETY: any address may be asked about, and `info` has room for the answer.
        if unsafe { libc::dladdr(code, info.as_mut_ptr()) } == 0 {
            return None;
        }
        // SAFETY: the answer is written when the call succeeds.
        let path = unsafe { info.assume_init() }.dli_fname;
        if path.is_null() {
            return None;
        }
        // SAFETY: the path is a string of the loader's, which lives while the library is loaded, as it is now.
        let path = unsafe { CStr::from_ptr(path) };
        // SAFETY: with `RTLD_NOLOAD` nothing is loaded and no code runs: the library's count goes up.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_NOLOAD) };
        NonNull::new(handle).map(Self)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the handle `dlopen` gave, closed once.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

/// What a bound unit keeps. It is dropped when the unit's last user is gone, a moment before the
/// system closes the unit.
struct BoundUnit(Arc<Instance>);

impl Drop for BoundUnit {
    fn drop(&mut self) {
        self.0.take_from_renderers();
    }
}

const BIND_CALL: &str = "bind an Audio Unit to a document controller";

/// Binds `plugin` to `document` with the roles `assigned` among the `known` ones, and gives the
/// unit's [`ExtensionInstance`].
///
/// Call it on a unit that has not been used: the header allows the bind "only once during the
/// lifetime of the Audio Unit", before the unit is activated, given a state or a preset, or asked
/// for its view. The unit's own `Plugin::keep_until_destroyed` refuses a unit that has been used,
/// before the bind is called.
///
/// A unit from before ARA 2 has only the bind without roles, which "is equivalent to the new call
/// with no known roles set": it gets all three roles, and [`ExtensionInstance::assigned`] says so.
///
/// A bind that fails after the unit was asked (a null answer, say) leaves the unit keeping a value
/// that never bound. It cannot be bound again: drop it and load another.
///
/// The controller outlives the use of the unit: [`DocumentController::close`] answers `Busy` until
/// the `Plugin` and every `Parameter`, `ViewRequest` and `View` of it are dropped. Its regions are
/// taken off the unit then, and the system closes it a little later, maybe after the controller: a
/// plug-in "must handle both potential destruction orders" (`ARAAudioUnit.h`).
///
/// The bind takes the plugin's one place for `Plugin::keep_until_destroyed`, so the app cannot keep
/// a value of its own with a bound unit.
///
/// # Errors
///
/// - [`InvalidInput`](ErrorKind::InvalidInput) when `assigned` is not inside `known`, when the
///   controller was made for another format, or when the unit has been used or keeps a value
///   already. The bind has not been called.
/// - [`Unsupported`](ErrorKind::Unsupported) when the unit has no ARA factory, as [`factory`] says.
/// - [`Malformed`](ErrorKind::Malformed) when its factory is not the controller's, or its answer
///   breaks a rule of the header ([`Roles`] says which).
/// - [`Refused`](ErrorKind::Refused) when it does not take the bind, or answers null.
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
    let given = read_factory(plugin, BIND_CALL)?.ok_or_else(|| {
        Error::in_call(
            ErrorKind::Unsupported,
            BIND_CALL,
            "the unit has no ARA factory",
        )
    })?;
    let mut bind = Bind::new(document, Companion::Au, plugin.id().get(), known, assigned)?;
    let asked = (|| {
        // SAFETY: the unit's own factory, valid for the call.
        unsafe { check_factory(document, given.as_ptr(), BIND_CALL) }?;
        let controller = bind.controller_ref()?;
        // Before the unit is asked: a unit that has been used refuses the value, and is not bound.
        plugin
            .keep_until_destroyed(Box::new(BoundUnit(bind.instance())))
            .map_err(|source| {
                Error::with_source(
                    ErrorKind::InvalidInput,
                    BIND_CALL,
                    "the unit cannot take a value to keep (it has already been used, or keeps one)",
                    source,
                )
            })?;
        bind_with_roles(plugin, &bind, controller, known, assigned)
    })();
    let answered = match asked {
        Ok(Some(extension)) => Ok((known, extension)),
        Ok(None) => {
            bind.assign_every_role();
            bind_without_roles(plugin, &bind).map(|extension| (Roles::empty(), extension))
        }
        Err(error) => Err(error),
    };
    match answered {
        Ok((known, extension)) => bind.finish(known, extension),
        Err(error) => {
            bind.abandon();
            Err(error)
        }
    }
}

/// The bind with roles; `None` for a unit that does not have it.
fn bind_with_roles(
    plugin: &Plugin<Inactive>,
    bind: &Bind,
    controller: sys::ARADocumentControllerRef,
    known: Roles,
    assigned: Roles,
) -> Result<Option<*const sys::ARAPlugInExtensionInstance>, Error> {
    let mut data = sys::ARAAudioUnitPlugInExtensionBinding {
        inOutMagicNumber: sys::kARAAudioUnitMagic,
        inDocumentControllerRef: controller,
        outPlugInExtension: ptr::null(),
        knownRoles: known.bits(),
        assignedRoles: assigned.bits(),
    };
    let property = sys::kAudioUnitProperty_ARAPlugInExtensionBindingWithRoles;
    // SAFETY: the property's value is this struct, with the unit's own controller ref; the unit has not been bound, as
    // it took the value to keep.
    match bind.call(|| unsafe { plugin.v2_property(property, &mut data) })? {
        Ok(()) => check_magic(data.inOutMagicNumber).map(|()| Some(data.outPlugInExtension)),
        Err(source) if source.status() == Some(NO_SUCH_PROPERTY) => Ok(None),
        Err(source) => Err(refused(source)),
    }
}

/// The deprecated bind, of a unit from before ARA 2.
fn bind_without_roles(
    plugin: &Plugin<Inactive>,
    bind: &Bind,
) -> Result<*const sys::ARAPlugInExtensionInstance, Error> {
    let mut data = BindingWithoutRoles {
        magic: sys::kARAAudioUnitMagic,
        controller: bind.controller_ref()?,
        extension: ptr::null(),
    };
    let property = sys::kAudioUnitProperty_ARAPlugInExtensionBinding;
    // SAFETY: as for the bind with roles; this property's value ends before the roles.
    bind.call(|| unsafe { plugin.v2_property(property, &mut data) })?
        .map_err(refused)?;
    check_magic(data.magic)?;
    Ok(data.extension)
}

fn refused(source: tutti_au::Error) -> Error {
    Error::with_source(
        ErrorKind::Refused,
        BIND_CALL,
        "the unit did not take the bind",
        source,
    )
}

fn check_magic(magic: sys::OSType) -> Result<(), Error> {
    if magic == sys::kARAAudioUnitMagic {
        Ok(())
    } else {
        Err(Error::malformed(
            BIND_CALL,
            "the unit's answer has not ARA's magic number",
        ))
    }
}

/// The playback renderer view of `bound`, over the borrow of `plugin`, the unit `bound` was made
/// for.
///
/// The borrow of `plugin` lasts as long as the view, so the unit cannot be activated meanwhile: the
/// header allows the calls only when the unit is "not initialized".
///
/// # Errors
///
/// [`InvalidInput`](ErrorKind::InvalidInput) when `plugin` is not the unit `bound` was made for or
/// the role was not assigned, [`Gone`](ErrorKind::Gone) when the unit was destroyed.
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn playback_renderer<'a>(
    bound: &'a mut ExtensionInstance,
    plugin: &'a mut Plugin<Inactive>,
) -> Result<PlaybackRenderer<'a>, Error> {
    PlaybackRenderer::new(bound, Companion::Au, plugin.id().get(), PhantomData)
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::process::Command;

    use super::*;

    type CreateDocumentController =
        unsafe extern "C" fn(
            *const sys::ARADocumentControllerHostInstance,
            *const sys::ARADocumentProperties,
        ) -> *const sys::ARADocumentControllerInstance;

    fn open(path: &CStr, flags: i32) -> *mut c_void {
        // SAFETY: the library is the test's own, and has no code that runs when it is loaded.
        unsafe { libc::dlopen(path.as_ptr(), flags) }
    }

    fn is_loaded(path: &CStr) -> bool {
        let handle = open(path, libc::RTLD_LAZY | libc::RTLD_NOLOAD);
        if !handle.is_null() {
            // SAFETY: the handle just given.
            unsafe { libc::dlclose(handle) };
        }
        !handle.is_null()
    }

    /// The library is in C: the system never unloads one with Rust's or Objective-C's runtime data.
    #[test]
    fn a_factory_keeps_its_library_loaded() {
        let dir = std::env::temp_dir().join(format!("tutti-ara-library-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let (source, library) = (dir.join("code.c"), dir.join("code.dylib"));
        std::fs::write(&source, "int answer(void) { return 1; }").expect("the source");
        let built = Command::new("cc")
            .arg("-dynamiclib")
            .arg("-o")
            .args([&library, &source])
            .status()
            .expect("the C compiler the test plug-in is built with");
        assert!(built.success());
        let path = CString::new(library.to_str().expect("a UTF-8 path")).expect("a path");

        let handle = open(&path, libc::RTLD_LAZY);
        assert!(!handle.is_null());
        // SAFETY: the library is loaded.
        let code = unsafe { libc::dlsym(handle, c"answer".as_ptr()) };
        // The test plug-in's factory, with its code in the library.
        // SAFETY: the test plug-in's factory lives as long as the process, and is whole.
        let mut raw = unsafe { ptr::read_unaligned(tutti_ara_test_plugin::ara_test_factory()) };
        // SAFETY: a function's address, and the type of the field; it is never called.
        raw.createDocumentControllerWithDocument =
            Some(unsafe { std::mem::transmute::<*mut c_void, CreateDocumentController>(code) });
        // SAFETY: `raw` is dropped after `factory`, and the library of its code is loaded.
        let factory = unsafe { keep_factory(NonNull::from(&mut raw), "keep the factory") }
            .expect("a whole factory");
        // SAFETY: the handle, closed once; the code is not called.
        unsafe { libc::dlclose(handle) };
        assert!(is_loaded(&path), "the factory keeps it");
        drop(factory);
        assert!(!is_loaded(&path), "nothing else does");
        std::fs::remove_dir_all(&dir).expect("the test's own directory");
    }

    #[test]
    fn data_outside_every_library_has_none() {
        let on_the_heap = Box::new(0_u8);
        assert!(Library::of(ptr::from_ref(&*on_the_heap).cast()).is_none());
    }
}

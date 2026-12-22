//! The VST 3 shell: a module whose audio class is one object (`IComponent`, `IAudioProcessor`, its own
//! `IEditController`, `IPlugInEntryPoint`, `IPlugInEntryPoint2`) around the C99 ARA test plug-in, and whose
//! second class is the `IMainFactory` of ARAVST3.h.
//!
//! Every object is written by hand: a `#[repr(C)]` struct of virtual-table pointers and a count, so the ARA
//! interfaces (C++ classes `tutti-vst3-sys` does not know) answer `queryInterface` like the rest. The
//! module exports the entry points of each OS (`ModuleEntry`/`ModuleExit` on Linux, `bundleEntry`/`bundleExit`
//! on macOS, `InitDll`/`ExitDll` on Windows) and `GetPluginFactory`.
#![allow(
    unsafe_code,
    reason = "a VST 3 module is COM objects behind raw pointers"
)]
#![allow(
    non_snake_case,
    reason = "the VST 3 interfaces' method and export names"
)]

use core::ffi::{c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use tutti_ara_sys::{
    ARADocumentControllerRef, ARAFactory, ARAPlugInExtensionInstance, ARAPlugInInstanceRoleFlags,
    IMainFactory_iid, IPlugInEntryPoint_iid, IPlugInEntryPoint2_iid, kARAMainFactoryClass,
};
use tutti_ara_test_plugin as c;
use tutti_vst3_sys::Steinberg::PClassInfo_::ClassCardinality_::kManyInstances;
use tutti_vst3_sys::Steinberg::PFactoryInfo_::FactoryFlags_::kUnicode;
use tutti_vst3_sys::Steinberg::Vst::{
    BusInfo, IAudioProcessor, IAudioProcessorVtbl, IComponent, IComponentVtbl, IEditController,
    IEditControllerVtbl, ParameterInfo, ProcessData, ProcessSetup,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, FUnknown, FUnknownVtbl, IBStream, IPluginBase, IPluginBaseVtbl, IPluginFactory,
    IPluginFactory2, IPluginFactory3, IPluginFactory3Vtbl, PClassInfo, PClassInfo2, PClassInfoW,
    PFactoryInfo, TUID, kInvalidArgument, kNoInterface, kNotImplemented, kResultFalse, kResultOk,
    tresult,
};
use tutti_vst3_sys::{Interface, kVstAudioEffectClass, uid};

use crate::doors::vst3_mode;

/// The audio class's id.
pub(crate) const AUDIO_CLASS: TUID = uid(0x4152_4154, 0x4553_5456, 0x3341_5544, 0x494F_0001);
/// The main factory class's id.
pub(crate) const MAIN_CLASS: TUID = uid(0x4152_4154, 0x4553_5456, 0x3341_5544, 0x494F_0002);
/// The id of the audio class with no main factory class.
pub(crate) const PLAIN_CLASS: TUID = uid(0x4152_4154, 0x4553_5456, 0x3341_5544, 0x494F_0003);

const PLUG_IN_NAME: &str = "Test Plug-In";
const OTHER_NAME: &str = "Other Name";
const PLAIN_NAME: &str = "Plain Plug-In";
const VENDOR: &str = "Tutti Test Vendor";

fn same(a: &TUID, b: &TUID) -> bool {
    a.iter().zip(b).all(|(a, b)| *a as u8 == *b as u8)
}

fn is<I: Interface>(iid: &TUID) -> bool {
    iid.iter().zip(I::IID).all(|(a, b)| *a as u8 == b)
}

/// An SDK enum constant as the `int32` a struct field holds: `c_uint` on unix and `c_int` on Windows.
fn sdk_i32(value: impl TryInto<i32>) -> i32 {
    value
        .try_into()
        .ok()
        .expect("an SDK constant fits an int32")
}

fn note(text: &core::ffi::CStr) {
    // SAFETY: the plug-in's log is single-threaded and the test calls from one thread at a time.
    unsafe { c::ara_test_note(text.as_ptr()) };
}

fn fill_c(dst: &mut [c_char], s: &str) {
    dst.fill(0);
    let room = dst.len() - 1;
    for (d, b) in dst.iter_mut().zip(s.bytes().take(room)) {
        *d = b as c_char;
    }
}

fn fill_w(dst: &mut [u16], s: &str) {
    dst.fill(0);
    let room = dst.len() - 1;
    for (d, u) in dst.iter_mut().zip(s.encode_utf16().take(room)) {
        *d = u;
    }
}

// ---- module entry points ----

fn module_entry() -> bool {
    true
}

fn module_exit() -> bool {
    note(c"vst3 module exit");
    true
}

/// `bool ModuleEntry(void*)`.
#[cfg(all(unix, not(target_os = "macos")))]
#[unsafe(no_mangle)]
pub(crate) extern "C" fn ModuleEntry(_library_handle: *mut c_void) -> bool {
    module_entry()
}

/// `bool ModuleExit()`.
#[cfg(all(unix, not(target_os = "macos")))]
#[unsafe(no_mangle)]
pub(crate) extern "C" fn ModuleExit() -> bool {
    module_exit()
}

/// `bool bundleEntry(CFBundleRef)`.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub(crate) extern "C" fn bundleEntry(_bundle: *mut c_void) -> bool {
    module_entry()
}

/// `bool bundleExit()`.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub(crate) extern "C" fn bundleExit() -> bool {
    module_exit()
}

/// `bool InitDll()`.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn InitDll() -> bool {
    module_entry()
}

/// `bool ExitDll()`.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn ExitDll() -> bool {
    module_exit()
}

/// The module's factory.
#[unsafe(no_mangle)]
pub(crate) extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ptr::addr_of!(FACTORY).cast_mut().cast()
}

// ---- the factory ----

#[repr(C)]
struct FactoryObj(*const IPluginFactory3Vtbl);

// SAFETY: the factory is immutable and holds a pointer to an immutable static table.
unsafe impl Sync for FactoryObj {}

static FACTORY: FactoryObj = FactoryObj(&FACTORY_VTBL);

static FACTORY_VTBL: IPluginFactory3Vtbl = IPluginFactory3Vtbl {
    base: tutti_vst3_sys::Steinberg::IPluginFactory2Vtbl {
        base: tutti_vst3_sys::Steinberg::IPluginFactoryVtbl {
            base: FUnknownVtbl {
                queryInterface: factory_qi,
                addRef: factory_ref,
                release: factory_ref,
            },
            getFactoryInfo,
            countClasses,
            getClassInfo,
            createInstance,
        },
        getClassInfo2,
    },
    getClassInfoUnicode,
    setHostContext,
};

unsafe extern "system" fn factory_qi(
    this: *mut FUnknown,
    iid: *const TUID,
    obj: *mut *mut c_void,
) -> tresult {
    // SAFETY: the host passes a TUID and a place for a pointer.
    let (iid, obj) = unsafe { (&*iid, &mut *obj) };
    if is::<FUnknown>(iid)
        || is::<IPluginFactory>(iid)
        || is::<IPluginFactory2>(iid)
        || is::<IPluginFactory3>(iid)
    {
        *obj = this.cast();
        kResultOk
    } else {
        *obj = ptr::null_mut();
        kNoInterface
    }
}

/// The factory is a static: counting is moot.
unsafe extern "system" fn factory_ref(_this: *mut FUnknown) -> u32 {
    1
}

unsafe extern "system" fn getFactoryInfo(
    _: *mut IPluginFactory,
    info: *mut PFactoryInfo,
) -> tresult {
    // SAFETY: the host's out-parameter.
    let info = unsafe { &mut *info };
    fill_c(&mut info.vendor, VENDOR);
    fill_c(&mut info.url, "https://example.invalid/tutti-ara-test");
    fill_c(&mut info.email, "test@example.invalid");
    info.flags = sdk_i32(kUnicode);
    kResultOk
}

unsafe extern "system" fn countClasses(_: *mut IPluginFactory) -> i32 {
    if vst3_mode() == 4 { 3 } else { 2 }
}

/// What the factory says of class `index`: id, category, name, sub categories.
fn class_def(index: i32) -> Option<(TUID, String, &'static str, &'static str)> {
    match index {
        0 => {
            let name = if vst3_mode() == 2 {
                OTHER_NAME
            } else {
                PLUG_IN_NAME
            };
            // SAFETY: the generated category is a NUL-terminated static string.
            let category = unsafe { core::ffi::CStr::from_ptr(kVstAudioEffectClass) };
            Some((
                AUDIO_CLASS,
                category.to_string_lossy().into_owned(),
                name,
                "Fx|OnlyARA",
            ))
        }
        1 => Some((
            MAIN_CLASS,
            kARAMainFactoryClass.to_string_lossy().into_owned(),
            PLUG_IN_NAME,
            "",
        )),
        2 if vst3_mode() == 4 => {
            // SAFETY: the generated category is a NUL-terminated static string.
            let category = unsafe { core::ffi::CStr::from_ptr(kVstAudioEffectClass) };
            Some((
                PLAIN_CLASS,
                category.to_string_lossy().into_owned(),
                PLAIN_NAME,
                "Fx",
            ))
        }
        _ => None,
    }
}

unsafe extern "system" fn getClassInfo(
    _: *mut IPluginFactory,
    index: i32,
    info: *mut PClassInfo,
) -> tresult {
    let Some((cid, category, name, _)) = class_def(index) else {
        return kInvalidArgument;
    };
    // SAFETY: the host's out-parameter.
    let info = unsafe { &mut *info };
    info.cid = cid;
    info.cardinality = sdk_i32(kManyInstances);
    fill_c(&mut info.category, &category);
    fill_c(&mut info.name, name);
    kResultOk
}

unsafe extern "system" fn getClassInfo2(
    _: *mut IPluginFactory2,
    index: i32,
    info: *mut PClassInfo2,
) -> tresult {
    let Some((cid, category, name, sub)) = class_def(index) else {
        return kInvalidArgument;
    };
    // SAFETY: the host's out-parameter.
    let info = unsafe { &mut *info };
    info.cid = cid;
    info.cardinality = sdk_i32(kManyInstances);
    fill_c(&mut info.category, &category);
    fill_c(&mut info.name, name);
    info.classFlags = 0;
    fill_c(&mut info.subCategories, sub);
    fill_c(&mut info.vendor, VENDOR);
    fill_c(&mut info.version, "1.0.0");
    fill_c(&mut info.sdkVersion, "VST 3.8.0");
    kResultOk
}

unsafe extern "system" fn getClassInfoUnicode(
    _: *mut IPluginFactory3,
    index: i32,
    info: *mut PClassInfoW,
) -> tresult {
    let Some((cid, category, name, sub)) = class_def(index) else {
        return kInvalidArgument;
    };
    // SAFETY: the host's out-parameter.
    let info = unsafe { &mut *info };
    info.cid = cid;
    info.cardinality = sdk_i32(kManyInstances);
    fill_c(&mut info.category, &category);
    fill_w(&mut info.name, name);
    info.classFlags = 0;
    fill_c(&mut info.subCategories, sub);
    fill_w(&mut info.vendor, VENDOR);
    fill_w(&mut info.version, "1.0.0");
    fill_w(&mut info.sdkVersion, "VST 3.8.0");
    kResultOk
}

unsafe extern "system" fn setHostContext(_: *mut IPluginFactory3, _: *mut FUnknown) -> tresult {
    kResultOk
}

unsafe extern "system" fn createInstance(
    _: *mut IPluginFactory,
    cid: FIDString,
    iid: FIDString,
    obj: *mut *mut c_void,
) -> tresult {
    // SAFETY: the host passes two TUIDs and a place for a pointer.
    let (cid, iid, obj) = unsafe { (&*cid.cast::<TUID>(), &*iid.cast::<TUID>(), &mut *obj) };
    *obj = ptr::null_mut();
    let identity: *mut FUnknown = if same(cid, &AUDIO_CLASS) || same(cid, &PLAIN_CLASS) {
        Box::into_raw(Box::new(Comp {
            faces: [
                &COMPONENT_VTBL as *const _ as *const c_void,
                &PROCESSOR_VTBL as *const _ as *const c_void,
                &CONTROLLER_VTBL as *const _ as *const c_void,
                &ENTRY_VTBL as *const _ as *const c_void,
                &ENTRY2_VTBL as *const _ as *const c_void,
            ],
            rc: AtomicU32::new(1),
        }))
        .cast()
    } else if same(cid, &MAIN_CLASS) {
        Box::into_raw(Box::new(Main {
            vtbl: &MAIN_VTBL,
            rc: AtomicU32::new(1),
        }))
        .cast()
    } else {
        return kResultFalse;
    };
    // Ask the new object for the interface, then give up the creation reference.
    // SAFETY: `identity` is a live object whose first field is its `FUnknown` table.
    unsafe {
        let r = ((*(*identity).vtbl).queryInterface)(identity, iid, obj);
        ((*(*identity).vtbl).release)(identity);
        r
    }
}

// ---- the component ----

/// The audio class's object: one face per interface, in the order of `COMPONENT`, `PROCESSOR`, `CONTROLLER`,
/// `ENTRY`, `ENTRY2`, and one count for all.
#[repr(C)]
struct Comp {
    faces: [*const c_void; 5],
    rc: AtomicU32,
}

const COMPONENT: usize = 0;
const PROCESSOR: usize = 1;
const CONTROLLER: usize = 2;
const ENTRY: usize = 3;
const ENTRY2: usize = 4;

/// The object a face pointer belongs to.
unsafe fn comp_of<const FACE: usize>(this: *mut c_void) -> *mut Comp {
    // SAFETY: face `FACE` of a `Comp` is the `FACE`th pointer of its first field.
    unsafe { this.cast::<*const c_void>().sub(FACE).cast() }
}

const fn unknown<const FACE: usize>() -> FUnknownVtbl {
    FUnknownVtbl {
        queryInterface: comp_qi::<FACE>,
        addRef: comp_add_ref::<FACE>,
        release: comp_release::<FACE>,
    }
}

unsafe extern "system" fn comp_qi<const FACE: usize>(
    this: *mut FUnknown,
    iid: *const TUID,
    obj: *mut *mut c_void,
) -> tresult {
    // SAFETY: the host passes a TUID and a place for a pointer; `this` is a face of a live `Comp`.
    let (iid, obj, comp) = unsafe { (&*iid, &mut *obj, comp_of::<FACE>(this.cast())) };
    let mode = vst3_mode();
    let ara1 = uid(
        IPlugInEntryPoint_iid[0],
        IPlugInEntryPoint_iid[1],
        IPlugInEntryPoint_iid[2],
        IPlugInEntryPoint_iid[3],
    );
    let ara2 = uid(
        IPlugInEntryPoint2_iid[0],
        IPlugInEntryPoint2_iid[1],
        IPlugInEntryPoint2_iid[2],
        IPlugInEntryPoint2_iid[3],
    );
    let face = if is::<FUnknown>(iid) || is::<IPluginBase>(iid) || is::<IComponent>(iid) {
        COMPONENT
    } else if is::<IAudioProcessor>(iid) {
        PROCESSOR
    } else if is::<IEditController>(iid) {
        CONTROLLER
    } else if same(iid, &ara1) && mode != 3 {
        ENTRY
    } else if same(iid, &ara2) && mode != 1 && mode != 3 {
        ENTRY2
    } else {
        *obj = ptr::null_mut();
        return kNoInterface;
    };
    // SAFETY: `comp` is live; the new face is a reference of the caller's.
    unsafe {
        (*comp).rc.fetch_add(1, Ordering::AcqRel);
        *obj = ptr::addr_of_mut!((*comp).faces[face]).cast();
    }
    kResultOk
}

unsafe extern "system" fn comp_add_ref<const FACE: usize>(this: *mut FUnknown) -> u32 {
    // SAFETY: `this` is a face of a live `Comp`.
    unsafe {
        (*comp_of::<FACE>(this.cast()))
            .rc
            .fetch_add(1, Ordering::AcqRel)
            + 1
    }
}

unsafe extern "system" fn comp_release<const FACE: usize>(this: *mut FUnknown) -> u32 {
    // SAFETY: `this` is a face of a live `Comp`; the allocation was made by `Box` and is freed once, at the
    // last reference.
    unsafe {
        let comp = comp_of::<FACE>(this.cast());
        let left = (*comp).rc.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(comp));
            note(c"vst3 plugin destroyed");
        }
        left
    }
}

unsafe extern "system" fn initialize(_: *mut IPluginBase, _: *mut FUnknown) -> tresult {
    kResultOk
}

unsafe extern "system" fn terminate(_: *mut IPluginBase) -> tresult {
    kResultOk
}

const BASE: IPluginBaseVtbl = IPluginBaseVtbl {
    base: unknown::<COMPONENT>(),
    initialize,
    terminate,
};

static COMPONENT_VTBL: IComponentVtbl = IComponentVtbl {
    base: BASE,
    getControllerClassId,
    setIoMode,
    getBusCount,
    getBusInfo,
    getRoutingInfo,
    activateBus,
    setActive,
    setState: component_state,
    getState: component_state,
};

/// A single object that is its own controller names no other class.
unsafe extern "system" fn getControllerClassId(_: *mut IComponent, _: *mut TUID) -> tresult {
    kResultFalse
}

unsafe extern "system" fn setIoMode(_: *mut IComponent, _: i32) -> tresult {
    kResultOk
}

unsafe extern "system" fn getBusCount(_: *mut IComponent, media: i32, _dir: i32) -> i32 {
    i32::from(media == 0)
}

unsafe extern "system" fn getBusInfo(
    _: *mut IComponent,
    media: i32,
    dir: i32,
    index: i32,
    bus: *mut BusInfo,
) -> tresult {
    if media != 0 || index != 0 || !(0..=1).contains(&dir) {
        return kInvalidArgument;
    }
    // SAFETY: the host's out-parameter.
    let bus = unsafe { &mut *bus };
    bus.mediaType = media;
    bus.direction = dir;
    bus.channelCount = 2;
    fill_w(&mut bus.name, if dir == 0 { "Input" } else { "Output" });
    bus.busType = 0;
    bus.flags = 1;
    kResultOk
}

unsafe extern "system" fn getRoutingInfo(
    _: *mut IComponent,
    _: *mut tutti_vst3_sys::Steinberg::Vst::RoutingInfo,
    _: *mut tutti_vst3_sys::Steinberg::Vst::RoutingInfo,
) -> tresult {
    kNotImplemented
}

unsafe extern "system" fn activateBus(
    _: *mut IComponent,
    _: i32,
    _: i32,
    _: i32,
    _: u8,
) -> tresult {
    kResultOk
}

unsafe extern "system" fn setActive(_: *mut IComponent, _: u8) -> tresult {
    kResultOk
}

/// The plug-in has no state.
unsafe extern "system" fn component_state(_: *mut IComponent, _: *mut IBStream) -> tresult {
    kResultOk
}

static PROCESSOR_VTBL: IAudioProcessorVtbl = IAudioProcessorVtbl {
    base: unknown::<PROCESSOR>(),
    setBusArrangements,
    getBusArrangement,
    canProcessSampleSize,
    getLatencySamples,
    setupProcessing,
    setProcessing,
    process,
    getTailSamples,
};

const STEREO: u64 = 3;

unsafe extern "system" fn setBusArrangements(
    _: *mut IAudioProcessor,
    inputs: *mut u64,
    num_ins: i32,
    outputs: *mut u64,
    num_outs: i32,
) -> tresult {
    // SAFETY: the host's arrays hold the counts it names.
    let stereo =
        unsafe { (num_ins == 1 && *inputs == STEREO) && (num_outs == 1 && *outputs == STEREO) };
    if stereo { kResultOk } else { kResultFalse }
}

unsafe extern "system" fn getBusArrangement(
    _: *mut IAudioProcessor,
    _: i32,
    index: i32,
    arr: *mut u64,
) -> tresult {
    if index != 0 {
        return kInvalidArgument;
    }
    // SAFETY: the host's out-parameter.
    unsafe { *arr = STEREO };
    kResultOk
}

unsafe extern "system" fn canProcessSampleSize(_: *mut IAudioProcessor, size: i32) -> tresult {
    if size == 0 || size == 1 {
        kResultOk
    } else {
        kResultFalse
    }
}

unsafe extern "system" fn getLatencySamples(_: *mut IAudioProcessor) -> u32 {
    0
}

unsafe extern "system" fn setupProcessing(
    _: *mut IAudioProcessor,
    _: *mut ProcessSetup,
) -> tresult {
    kResultOk
}

unsafe extern "system" fn setProcessing(_: *mut IAudioProcessor, _: u8) -> tresult {
    kResultOk
}

unsafe extern "system" fn process(_: *mut IAudioProcessor, _: *mut ProcessData) -> tresult {
    crate::doors::process_hook();
    kResultOk
}

unsafe extern "system" fn getTailSamples(_: *mut IAudioProcessor) -> u32 {
    0
}

static CONTROLLER_VTBL: IEditControllerVtbl = IEditControllerVtbl {
    base: IPluginBaseVtbl {
        base: unknown::<CONTROLLER>(),
        initialize,
        terminate,
    },
    setComponentState: controller_state,
    setState: controller_state,
    getState: controller_state,
    getParameterCount,
    getParameterInfo,
    getParamStringByValue,
    getParamValueByString,
    normalizedParamToPlain,
    plainParamToNormalized,
    getParamNormalized,
    setParamNormalized,
    setComponentHandler,
    createView,
};

unsafe extern "system" fn controller_state(_: *mut IEditController, _: *mut IBStream) -> tresult {
    kResultOk
}

unsafe extern "system" fn getParameterCount(_: *mut IEditController) -> i32 {
    0
}

unsafe extern "system" fn getParameterInfo(
    _: *mut IEditController,
    _: i32,
    _: *mut ParameterInfo,
) -> tresult {
    kInvalidArgument
}

unsafe extern "system" fn getParamStringByValue(
    _: *mut IEditController,
    _: u32,
    _: f64,
    _: *mut [u16; 128],
) -> tresult {
    kInvalidArgument
}

unsafe extern "system" fn getParamValueByString(
    _: *mut IEditController,
    _: u32,
    _: *mut u16,
    _: *mut f64,
) -> tresult {
    kInvalidArgument
}

unsafe extern "system" fn normalizedParamToPlain(
    _: *mut IEditController,
    _: u32,
    value: f64,
) -> f64 {
    value
}

unsafe extern "system" fn plainParamToNormalized(
    _: *mut IEditController,
    _: u32,
    value: f64,
) -> f64 {
    value
}

unsafe extern "system" fn getParamNormalized(_: *mut IEditController, _: u32) -> f64 {
    0.0
}

unsafe extern "system" fn setParamNormalized(_: *mut IEditController, _: u32, _: f64) -> tresult {
    kInvalidArgument
}

unsafe extern "system" fn setComponentHandler(
    _: *mut IEditController,
    _: *mut tutti_vst3_sys::Steinberg::Vst::IComponentHandler,
) -> tresult {
    kResultOk
}

unsafe extern "system" fn createView(
    _: *mut IEditController,
    _: FIDString,
) -> *mut tutti_vst3_sys::Steinberg::IPlugView {
    ptr::null_mut()
}

// ---- the ARA interfaces: C++ classes of ARAVST3.h, laid out by hand ----

/// `ARA::IPlugInEntryPoint`: `getFactory`, then the deprecated `bindToDocumentController`.
#[repr(C)]
struct EntryVtbl {
    base: FUnknownVtbl,
    getFactory: unsafe extern "system" fn(*mut c_void) -> *const ARAFactory,
    bindToDocumentController: unsafe extern "system" fn(
        *mut c_void,
        ARADocumentControllerRef,
    ) -> *const ARAPlugInExtensionInstance,
}

/// `ARA::IPlugInEntryPoint2`: `bindToDocumentControllerWithRoles`.
#[repr(C)]
struct Entry2Vtbl {
    base: FUnknownVtbl,
    bindToDocumentControllerWithRoles:
        unsafe extern "system" fn(
            *mut c_void,
            ARADocumentControllerRef,
            ARAPlugInInstanceRoleFlags,
            ARAPlugInInstanceRoleFlags,
        ) -> *const ARAPlugInExtensionInstance,
}

/// `ARA::IMainFactory`: `getFactory`.
#[repr(C)]
struct MainVtbl {
    base: FUnknownVtbl,
    getFactory: unsafe extern "system" fn(*mut c_void) -> *const ARAFactory,
}

unsafe extern "system" fn get_factory(_: *mut c_void) -> *const ARAFactory {
    // SAFETY: the plug-in's factory is a static.
    unsafe { c::ara_test_factory() }
}

unsafe extern "system" fn bind(
    _: *mut c_void,
    controller: ARADocumentControllerRef,
) -> *const ARAPlugInExtensionInstance {
    // SAFETY: the plug-in's global state is single-threaded, as the doors say.
    unsafe { c::ara_test_bind(controller, 0, 0) }
}

unsafe extern "system" fn bind_with_roles(
    _: *mut c_void,
    controller: ARADocumentControllerRef,
    known: ARAPlugInInstanceRoleFlags,
    assigned: ARAPlugInInstanceRoleFlags,
) -> *const ARAPlugInExtensionInstance {
    // SAFETY: as above.
    unsafe { c::ara_test_bind(controller, known, assigned) }
}

static ENTRY_VTBL: EntryVtbl = EntryVtbl {
    base: unknown::<ENTRY>(),
    getFactory: get_factory,
    bindToDocumentController: bind,
};

static ENTRY2_VTBL: Entry2Vtbl = Entry2Vtbl {
    base: unknown::<ENTRY2>(),
    bindToDocumentControllerWithRoles: bind_with_roles,
};

/// The main factory class's object.
#[repr(C)]
struct Main {
    vtbl: *const MainVtbl,
    rc: AtomicU32,
}

static MAIN_VTBL: MainVtbl = MainVtbl {
    base: FUnknownVtbl {
        queryInterface: main_qi,
        addRef: main_add_ref,
        release: main_release,
    },
    getFactory: get_factory,
};

unsafe extern "system" fn main_qi(
    this: *mut FUnknown,
    iid: *const TUID,
    obj: *mut *mut c_void,
) -> tresult {
    // SAFETY: the host passes a TUID and a place for a pointer.
    let (iid, obj) = unsafe { (&*iid, &mut *obj) };
    let ours = uid(
        IMainFactory_iid[0],
        IMainFactory_iid[1],
        IMainFactory_iid[2],
        IMainFactory_iid[3],
    );
    if is::<FUnknown>(iid) || same(iid, &ours) {
        // SAFETY: `this` is a live `Main`.
        unsafe { (*this.cast::<Main>()).rc.fetch_add(1, Ordering::AcqRel) };
        *obj = this.cast();
        kResultOk
    } else {
        *obj = ptr::null_mut();
        kNoInterface
    }
}

unsafe extern "system" fn main_add_ref(this: *mut FUnknown) -> u32 {
    // SAFETY: `this` is a live `Main`.
    unsafe { (*this.cast::<Main>()).rc.fetch_add(1, Ordering::AcqRel) + 1 }
}

unsafe extern "system" fn main_release(this: *mut FUnknown) -> u32 {
    // SAFETY: `this` is a live `Main` made by `Box`, freed once at its last reference.
    unsafe {
        let left = (*this.cast::<Main>()).rc.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            note(c"vst3 main factory released");
            drop(Box::from_raw(this.cast::<Main>()));
        }
        left
    }
}

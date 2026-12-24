//! The plugin factory: four classes, `IPluginFactory3`, and the compatibility class's object.

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use tutti_vst3_sys::Steinberg::PClassInfo_::ClassCardinality_::kManyInstances;
use tutti_vst3_sys::Steinberg::PFactoryInfo_::FactoryFlags_::kUnicode;
use tutti_vst3_sys::Steinberg::{
    FIDString, FUnknown, IBStream, IBStreamTrait, IPluginCompatibility, IPluginCompatibilityTrait,
    IPluginFactory2Trait, IPluginFactory3, IPluginFactory3Trait, IPluginFactoryTrait, PClassInfo,
    PClassInfo2, PClassInfoW, PFactoryInfo, TUID, kInvalidArgument, kNoInterface, kNotImplemented,
    kResultFalse, kResultOk, tresult,
};
use tutti_vst3_sys::{Class, ComRef};
use tutti_vst3_sys::{
    kPluginCompatibilityClass, kVstAudioEffectClass, kVstComponentControllerClass,
};

use crate::com::{Obj, create, raw_query, raw_release, tuid_bytes};
use crate::component::Comp;
use crate::controller::Ctrl;
use crate::ids::{
    COMPAT_CLASS, GAIN_CLASS, GAIN_CONTROLLER_CLASS, INSTRUMENT_CLASS, class_index, iid_index, tuid,
};
use crate::object::{Info, factory_host_set};
use crate::record::{kind, push, role};
use crate::state::{FACTORIES_ALIVE, fault, next_seq};
use crate::text::{fill_c, fill_w, utf16};

/// What `countClasses` answers instead of 4 when not 0.
static CLASS_COUNT: AtomicI32 = AtomicI32::new(0);

/// Makes `countClasses` answer `count`; 0 gives the factory's own again.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_class_count(count: i32) {
    CLASS_COUNT.store(count, Ordering::SeqCst);
}

/// Whether the compatibility class writes `BROKEN_COMPAT_JSON`.
static BREAK_COMPAT_JSON: AtomicBool = AtomicBool::new(false);

/// Makes the compatibility class write JSON that is no list of compatibility entries.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_break_compat_json(broken: bool) {
    BREAK_COMPAT_JSON.store(broken, Ordering::SeqCst);
}

/// An entry without its ids.
const BROKEN_COMPAT_JSON: &str = "[{}]";

const VENDOR: &str = "Tutti Test Vendor";
const URL: &str = "https://example.invalid/tutti-test";
const EMAIL: &str = "test@example.invalid";

struct ClassDef {
    cid: [u8; 16],
    category: &'static CStr,
    name: &'static str,
    sub: &'static str,
}

fn cstr(p: *const c_char) -> &'static CStr {
    // SAFETY: the generated category constants are NUL-terminated static strings.
    unsafe { CStr::from_ptr(p) }
}

fn classes() -> [ClassDef; 4] {
    [
        ClassDef {
            cid: GAIN_CLASS,
            category: cstr(kVstAudioEffectClass),
            name: "Tutti Test Gain",
            sub: "Fx",
        },
        ClassDef {
            cid: GAIN_CONTROLLER_CLASS,
            category: cstr(kVstComponentControllerClass),
            name: "Tutti Test Gain Controller",
            sub: "",
        },
        ClassDef {
            cid: INSTRUMENT_CLASS,
            category: cstr(kVstAudioEffectClass),
            name: "Tutti Test Instrument",
            sub: "Instrument|Synth",
        },
        ClassDef {
            cid: COMPAT_CLASS,
            category: cstr(kPluginCompatibilityClass),
            name: "Tutti Test Compatibility",
            sub: "",
        },
    ]
}

/// The cardinality of class `index`: negative (never legal) for the third class when the library's path
/// holds `bad-class`.
fn cardinality(index: i32) -> i32 {
    if index == 2 && crate::where_loaded::path_holds("bad-class") {
        -1
    } else {
        kManyInstances as i32
    }
}

fn fill_category(dst: &mut [c_char], c: &CStr) {
    fill_c(dst, c.to_str().unwrap_or(""));
}

/// The factory.
pub(crate) struct Factory;

impl Factory {
    pub(crate) fn new() -> Factory {
        FACTORIES_ALIVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Factory
    }
}

impl Drop for Factory {
    fn drop(&mut self) {
        FACTORIES_ALIVE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        factory_host_set(None);
    }
}

impl Class for Factory {
    type Interfaces = (IPluginFactory3,);
}
impl Obj for Factory {}

fn tier_fails(bit: u64, index: i32) -> bool {
    fault(bit) && index == 1
}

fn last_false(index: i32) -> bool {
    fault(crate::state::fault::LAST_CLASS_FALSE) && index == 3
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        if info.is_null() {
            return kInvalidArgument;
        }
        let i = &mut *info;
        fill_c(&mut i.vendor, VENDOR);
        fill_c(&mut i.url, URL);
        fill_c(&mut i.email, EMAIL);
        i.flags = kUnicode as i32;
        push(
            kind::FACTORY_GET_INFO,
            i64::from(kResultOk),
            0,
            0,
            next_seq(),
            0.0,
        );
        kResultOk
    }

    unsafe fn countClasses(&self) -> i32 {
        let n = if fault(crate::state::fault::NEGATIVE_COUNT) {
            -1
        } else {
            match CLASS_COUNT.load(Ordering::SeqCst) {
                0 => 4,
                count => count,
            }
        };
        push(kind::FACTORY_COUNT, i64::from(n), 0, 0, next_seq(), 0.0);
        n
    }

    unsafe fn getClassInfo(&self, index: i32, info: *mut PClassInfo) -> tresult {
        let r = if info.is_null() || !(0..4).contains(&index) {
            kInvalidArgument
        } else if last_false(index) {
            kResultFalse
        } else {
            let c = &classes()[index as usize];
            let i = &mut *info;
            i.cid = tuid(c.cid);
            i.cardinality = cardinality(index);
            fill_category(&mut i.category, c.category);
            fill_c(&mut i.name, c.name);
            kResultOk
        };
        push(
            kind::FACTORY_CLASS_INFO,
            1,
            i64::from(index),
            i64::from(r),
            next_seq(),
            0.0,
        );
        r
    }

    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        obj: *mut *mut c_void,
    ) -> tresult {
        if obj.is_null() {
            return kInvalidArgument;
        }
        *obj = std::ptr::null_mut();
        if cid.is_null() || iid.is_null() {
            return kInvalidArgument;
        }
        let cid = tuid_bytes(&*(cid as *const TUID));
        let iid_t = &*(iid as *const TUID);
        let index = class_index(&cid);
        let (identity, serial) = match index {
            0 => {
                let c = Comp::new(role::GAIN);
                let s = i64::from(c.info.id >> 8);
                (create(c), s)
            }
            1 if crate::exchange::controller_receives() => {
                let c = crate::exchange::RecvCtrl::new();
                let s = i64::from(c.info.id >> 8);
                (create(c), s)
            }
            1 => {
                let c = Ctrl::new();
                let s = i64::from(c.info.id >> 8);
                (create(c), s)
            }
            2 => {
                let c = Comp::new(role::INSTRUMENT);
                let s = i64::from(c.info.id >> 8);
                (create(c), s)
            }
            3 => {
                let c = Compat {
                    info: Info::new(role::COMPAT),
                };
                let s = i64::from(c.info.id >> 8);
                (create(c), s)
            }
            _ => {
                push(
                    kind::CREATE_INSTANCE,
                    -1,
                    i64::from(kResultFalse),
                    0,
                    iid_index(&tuid_bytes(iid_t)) as f64,
                    0.0,
                );
                return kResultFalse;
            }
        };
        // Ask the new object for the interface, then give up the creation reference.
        let q = raw_query(identity as *mut FUnknown, iid_t);
        raw_release(identity);
        let r = if q.result == kResultOk && !q.ptr.is_null() {
            *obj = q.ptr;
            kResultOk
        } else if q.result == kResultOk {
            kNoInterface
        } else {
            q.result
        };
        push(
            kind::CREATE_INSTANCE,
            index,
            i64::from(r),
            serial,
            iid_index(&tuid_bytes(iid_t)) as f64,
            0.0,
        );
        r
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: i32, info: *mut PClassInfo2) -> tresult {
        let r = if info.is_null() || !(0..4).contains(&index) {
            kInvalidArgument
        } else if tier_fails(crate::state::fault::INFO2_FAILS_AT_1, index) {
            kNotImplemented
        } else if last_false(index) {
            kResultFalse
        } else {
            let c = &classes()[index as usize];
            let i = &mut *info;
            i.cid = tuid(c.cid);
            i.cardinality = cardinality(index);
            fill_category(&mut i.category, c.category);
            fill_c(&mut i.name, c.name);
            i.classFlags = 0;
            fill_c(&mut i.subCategories, c.sub);
            fill_c(&mut i.vendor, VENDOR);
            fill_c(&mut i.version, "1.0.0");
            fill_c(&mut i.sdkVersion, "VST 3.8.0");
            kResultOk
        };
        push(
            kind::FACTORY_CLASS_INFO,
            2,
            i64::from(index),
            i64::from(r),
            next_seq(),
            0.0,
        );
        r
    }
}

impl IPluginFactory3Trait for Factory {
    unsafe fn getClassInfoUnicode(&self, index: i32, info: *mut PClassInfoW) -> tresult {
        let r = if info.is_null() || !(0..4).contains(&index) {
            kInvalidArgument
        } else if tier_fails(crate::state::fault::INFO3_FAILS_AT_1, index) {
            kNotImplemented
        } else if last_false(index) {
            kResultFalse
        } else {
            let c = &classes()[index as usize];
            let i = &mut *info;
            i.cid = tuid(c.cid);
            i.cardinality = cardinality(index);
            fill_category(&mut i.category, c.category);
            let mut name = utf16(c.name);
            if index == 0 && fault(crate::state::fault::CLASS_NAME_SURROGATE) {
                name = utf16("Tutti");
                name.push(0xD800);
                name.extend(utf16("Gain"));
            }
            fill_w(&mut i.name, &name);
            i.classFlags = 0;
            fill_c(&mut i.subCategories, c.sub);
            fill_w(&mut i.vendor, &utf16(VENDOR));
            fill_w(&mut i.version, &utf16("1.0.0"));
            fill_w(&mut i.sdkVersion, &utf16("VST 3.8.0"));
            kResultOk
        };
        push(
            kind::FACTORY_CLASS_INFO,
            3,
            i64::from(index),
            i64::from(r),
            next_seq(),
            0.0,
        );
        r
    }

    unsafe fn setHostContext(&self, context: *mut FUnknown) -> tresult {
        push(
            kind::SET_HOST_CONTEXT,
            i64::from(!context.is_null()),
            i64::from(kResultOk),
            0,
            next_seq(),
            0.0,
        );
        match ComRef::from_raw(context) {
            Some(ctx) => {
                crate::host_calls::inspect_host(0, context);
                factory_host_set(Some(ctx.to_com_ptr()));
            }
            None => factory_host_set(None),
        }
        kResultOk
    }
}

/// The object of the compatibility class.
pub(crate) struct Compat {
    pub(crate) info: Info,
}

impl Class for Compat {
    type Interfaces = (IPluginCompatibility,);
}
impl Obj for Compat {}

impl Drop for Compat {
    fn drop(&mut self) {
        self.info.destroyed();
    }
}

/// The JSON the compatibility class writes: "Tutti Test Gain" replaces the class 1.
pub const COMPAT_JSON: &str = "[{\"New\":\"5455545449565433544553544741494E\",\"Old\":[\"00000000000000000000000000000001\"]}]";

impl IPluginCompatibilityTrait for Compat {
    unsafe fn getCompatibilityJSON(&self, stream: *mut IBStream) -> tresult {
        let Some(s) = ComRef::from_raw(stream) else {
            return kInvalidArgument;
        };
        let json = if BREAK_COMPAT_JSON.load(Ordering::SeqCst) {
            BROKEN_COMPAT_JSON
        } else {
            COMPAT_JSON
        };
        let mut bytes = json.as_bytes().to_vec();
        let mut written = 0;
        if fault(fault::COMPAT_FROM_THREAD) {
            let kept = SendPtr(s.to_com_ptr());
            let answer = std::thread::spawn(move || {
                let kept = kept;
                let mut written = 0;
                let mut bytes = COMPAT_JSON.as_bytes().to_vec();
                kept.0.as_com_ref().write(
                    bytes.as_mut_ptr() as *mut c_void,
                    bytes.len() as i32,
                    &mut written,
                )
            })
            .join()
            .unwrap_or(kInvalidArgument);
            push(
                kind::COMPAT_THREAD_WRITE,
                i64::from(answer),
                0,
                0,
                next_seq(),
                0.0,
            );
            return kResultOk;
        }
        let r = s.write(
            bytes.as_mut_ptr() as *mut c_void,
            bytes.len() as i32,
            &mut written,
        );
        if r == kResultOk { kResultOk } else { r }
    }
}

/// A stream reference handed to a thread of the plugin's own.
struct SendPtr(tutti_vst3_sys::ComPtr<IBStream>);

// SAFETY: the test plugin deliberately uses the host's stream from another thread: that is the case under test.
unsafe impl Send for SendPtr {}

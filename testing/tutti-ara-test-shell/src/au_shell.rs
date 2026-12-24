//! The Audio Unit shell: `tutti-au-test-plugin`'s version 2 unit with ARA's properties, in front of the C99 plug-in.

use core::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::ptr;
use std::sync::atomic::Ordering;

use tutti_ara_sys::{
    ARAAudioUnitFactory, ARAAudioUnitPlugInExtensionBinding, kARAAudioUnitMagic,
    kAudioUnitProperty_ARAFactory, kAudioUnitProperty_ARAPlugInExtensionBinding,
    kAudioUnitProperty_ARAPlugInExtensionBindingWithRoles,
};
use tutti_ara_test_plugin as c;
use tutti_au_test_plugin::{Extension, register_extended};

use crate::{clap_shell, doors};

/// `kAudioUnitErr_InvalidPropertyValue`.
const INVALID_VALUE: i32 = -10851;
/// `kAudioUnitErr_CannotDoInCurrentContext`.
const REFUSED: i32 = -10863;

pub(crate) fn register() {
    register_extended(Extension {
        codes: (*b"aumf", *b"araT"),
        property_size,
        property,
        render: doors::process_hook,
        // SAFETY: the C plug-in's door, with a string.
        close: || unsafe { c::ara_test_note(c"au unit closed".as_ptr()) },
    });
}

#[allow(non_upper_case_globals, reason = "ARA's names")]
fn property_size(property: u32) -> Option<usize> {
    let mode = doors::AU_MODE.load(Ordering::SeqCst);
    match property {
        _ if mode == 2 => None,
        kAudioUnitProperty_ARAFactory => Some(size_of::<ARAAudioUnitFactory>()),
        kAudioUnitProperty_ARAPlugInExtensionBinding => {
            Some(offset_of!(ARAAudioUnitPlugInExtensionBinding, knownRoles))
        }
        kAudioUnitProperty_ARAPlugInExtensionBindingWithRoles if mode != 1 => {
            Some(size_of::<ARAAudioUnitPlugInExtensionBinding>())
        }
        _ => None,
    }
}

#[allow(non_upper_case_globals, reason = "ARA's names")]
fn property(property: u32, value: *mut c_void) -> i32 {
    let mode = doors::AU_MODE.load(Ordering::SeqCst);
    // SAFETY: every ARA property's value starts with the magic number, which the plug-in checks before all else.
    if unsafe { value.cast::<u32>().read() } != kARAAudioUnitMagic {
        return INVALID_VALUE;
    }
    if property == kAudioUnitProperty_ARAFactory {
        let factory = match mode {
            4 => ptr::null(),
            _ if doors::factory_mismatch() => clap_shell::mismatched_factory(),
            // SAFETY: the C plug-in's door.
            _ => unsafe { c::ara_test_factory() },
        };
        // SAFETY: the property's value is this struct.
        unsafe {
            value
                .cast::<ARAAudioUnitFactory>()
                .write(ARAAudioUnitFactory {
                    inOutMagicNumber: if mode == 3 { 0 } else { kARAAudioUnitMagic },
                    outFactory: factory,
                });
        }
        return 0;
    }
    if mode == 5 {
        return REFUSED;
    }
    let data = value.cast::<ARAAudioUnitPlugInExtensionBinding>();
    // SAFETY: the property's value is this struct, without the roles for the deprecated property.
    unsafe {
        let controller = (*data).inDocumentControllerRef;
        let (known, assigned) = if property == kAudioUnitProperty_ARAPlugInExtensionBindingWithRoles
        {
            ((*data).knownRoles, (*data).assignedRoles)
        } else {
            (0, 0)
        };
        (*data).outPlugInExtension = c::ara_test_bind(controller, known, assigned);
        if mode == 6 {
            (*data).inOutMagicNumber = 0;
        }
    }
    0
}

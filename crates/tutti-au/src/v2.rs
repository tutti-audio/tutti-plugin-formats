//! What a version 2 unit can only be asked directly. Everywhere else the system's bridge makes it look like a
//! version 3 unit.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{self, NonNull};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_audio_toolbox::{
    AUAudioUnit, AUAudioUnitV2Bridge, AUParameterListenerNotify, AUPreset, AudioUnit,
    AudioUnitGetParameter, AudioUnitGetProperty, AudioUnitParameter, AudioUnitSetProperty,
    kAUParameterListener_AnyParameter, kAudioUnitProperty_ClassInfo,
    kAudioUnitProperty_ClassInfoFromDocument, kAudioUnitProperty_PresentPreset,
    kAudioUnitScope_Global,
};
use objc2_core_foundation::CFString;
use objc2_foundation::{NSDictionary, NSString};

use crate::error::Error;
use crate::events::ParameterAddress;
use crate::preset::Preset;

/// The version 2 unit under the system's bridge.
pub(crate) struct V2 {
    handle: AudioUnit,
    /// Keeps the handle valid.
    _bridge: Retained<AUAudioUnitV2Bridge>,
}

/// The scope, the element and the number of a parameter, as the bridge puts them in an address: three bits, 29 bits and
/// 32 bits. No header of Apple's says so.
fn parameter_of(address: ParameterAddress) -> (u32, u32, u32) {
    let address = address.get();
    let high = (address >> 32) as u32;
    (high >> 29, high & 0x1fff_ffff, address as u32)
}

impl V2 {
    /// `None` for a version 3 unit.
    pub(crate) fn new(unit: &Retained<AUAudioUnit>) -> Option<Self> {
        let bridge = Retained::clone(unit)
            .downcast::<AUAudioUnitV2Bridge>()
            .ok()?;
        // SAFETY: a property read on the main thread.
        let handle = unsafe { bridge.audioUnit() };
        (!handle.is_null()).then_some(Self {
            handle,
            _bridge: bridge,
        })
    }

    /// The value the unit has for a parameter; `None` when it answers with an error.
    ///
    /// The bridge keeps a copy, which a change made in a render does not reach.
    pub(crate) fn value(&self, address: ParameterAddress) -> Option<f32> {
        let (scope, element, id) = parameter_of(address);
        let mut value = 0.0;
        // SAFETY: the unit is live, and the value is written during the call.
        let status = unsafe {
            AudioUnitGetParameter(self.handle, id, scope, element, NonNull::from(&mut value))
        };
        (status == 0).then_some(value)
    }

    /// Sets the state. The bridge's `fullState` drops the unit's answer, and this gives it.
    pub(crate) fn set_state(
        &self,
        state: &NSDictionary<NSString, AnyObject>,
        for_document: bool,
    ) -> Result<(), Error> {
        let reason = "set the state: the unit did not take it";
        let state = ptr::from_ref(state);
        if for_document {
            // SAFETY: the property's value is a dictionary, which the unit retains if it keeps it.
            let taken =
                unsafe { self.set(kAudioUnitProperty_ClassInfoFromDocument, &state, reason) };
            // The header has the host set the plain state when the unit answers this one with any error.
            if taken.is_ok() {
                self.notify_every_parameter();
                return Ok(());
            }
        }
        // SAFETY: as above.
        unsafe { self.set(kAudioUnitProperty_ClassInfo, &state, reason)? };
        self.notify_every_parameter();
        Ok(())
    }

    /// Sets the current preset; as with the state, the bridge drops the unit's answer.
    pub(crate) fn set_preset(&self, preset: &Preset) -> Result<(), Error> {
        let name = CFString::from_str(&preset.name);
        let value = AUPreset {
            presetNumber: i32::try_from(preset.number).unwrap_or(i32::MIN),
            presetName: ptr::from_ref(&*name),
        };
        let reason = "set the preset: the unit did not take it";
        // SAFETY: the property's value is an `AUPreset`, whose name the unit retains if it keeps it.
        unsafe { self.set(kAudioUnitProperty_PresentPreset, &value, reason)? };
        self.notify_every_parameter();
        Ok(())
    }

    /// Tells the system that any parameter may have changed, which the host does after it sets a state or a preset.
    /// The system passes it on from a thread of its own, after this returns.
    fn notify_every_parameter(&self) {
        let any = AudioUnitParameter {
            mAudioUnit: self.handle,
            mParameterID: kAUParameterListener_AnyParameter,
            mScope: kAudioUnitScope_Global,
            mElement: 0,
        };
        // SAFETY: no listener is named, so all are told; the unit is live. A failure means that nobody listens.
        unsafe { AUParameterListenerNotify(ptr::null_mut(), ptr::null_mut(), (&any).into()) };
    }

    /// Asks for a property, with `value` as what the unit reads first and writes to.
    ///
    /// # Safety
    ///
    /// `T` is the type of the property's value, and `value` is one the unit may read.
    pub(crate) unsafe fn get<T>(
        &self,
        property: u32,
        value: &mut T,
        reason: &'static str,
    ) -> Result<(), Error> {
        let mut size = size_of::<T>() as u32;
        // SAFETY: the unit is live, and `value` has room for the size given.
        let status = unsafe {
            AudioUnitGetProperty(
                self.handle,
                property,
                kAudioUnitScope_Global,
                0,
                NonNull::from(value).cast::<c_void>(),
                NonNull::from(&mut size),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(Error::from_code(reason, status))
        }
    }

    /// # Safety
    ///
    /// `T` is the type of the property's value.
    unsafe fn set<T>(&self, property: u32, value: &T, reason: &'static str) -> Result<(), Error> {
        // SAFETY: the unit is live, and the value is one `T` for the length of the call.
        let status = unsafe {
            AudioUnitSetProperty(
                self.handle,
                property,
                kAudioUnitScope_Global,
                0,
                ptr::from_ref(value).cast::<c_void>(),
                size_of::<T>() as u32,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(Error::from_code(reason, status))
        }
    }
}

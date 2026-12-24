//! A version 2 music effect, on Apple's C interface: one input and one output, two parameters, presets and MIDI.

use std::ffi::{c_uint, c_void};
use std::mem::{size_of, transmute};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

use objc2::ClassType;
use objc2::rc::Retained;
use objc2_audio_toolbox::*;
use objc2_core_audio_types::{
    AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFArray, CFRetained, CFString};
use objc2_foundation::{NSBundle, NSData, NSDictionary, NSNumber, NSString, ns_string};

use crate::seen::{Seen, reserve, see};
use crate::v3::{MANUFACTURER, NAME, VERSION};
use crate::view::{FACTORY, ViewFactory};

/// The type and subtype codes of the unit. It has the parameters 11 and, in its input scope, 22, both from 0 to 1.
/// It does not take a state without data, or a preset with a number above 1; the values of 0 and 1 for
/// parameter 11 are 0.1 and 0.9.
pub const V2_EFFECT: ([u8; 4], [u8; 4]) = (*b"aumf", *b"two2");

/// What another crate's unit does beside this one's: a unit of [`V2_EFFECT`]'s kind with properties of its own.
#[derive(Clone, Copy, Debug)]
pub struct Extension {
    /// The type and subtype codes it is registered under.
    pub codes: ([u8; 4], [u8; 4]),
    /// The size of a property of its own; `None` for one it does not have.
    pub property_size: fn(property: u32) -> Option<usize>,
    /// Answers for a property of its own, with a status; the pointer is to the caller's value.
    pub property: fn(property: u32, value: *mut c_void) -> i32,
    /// Called at the start of each render.
    pub render: fn(),
    /// Called when a unit is closed.
    pub close: fn(),
}

static EXTENSION: OnceLock<Extension> = OnceLock::new();

/// Registers the unit with an extension, once in the process.
pub fn register_extended(extension: Extension) {
    if EXTENSION.set(extension).is_ok() {
        register_as(extension.codes);
    }
}

/// `kMusicDeviceMIDIEventSelect`.
const MIDI_EVENT_SELECT: c_uint = 0x0101;

#[repr(C)]
struct Unit {
    interface: AudioComponentPlugInInterface,
    values: [f32; 2],
    preset: i32,
    /// The names of the two factory presets, which outlive every list of them.
    names: [CFRetained<CFString>; 2],
    presets: [AUPreset; 2],
    format: AudioStreamBasicDescription,
    max_frames: u32,
    extension: Option<Extension>,
}

pub(crate) fn register() {
    register_as(V2_EFFECT);
}

fn register_as(codes: ([u8; 4], [u8; 4])) {
    let mut description = AudioComponentDescription {
        componentType: u32::from_be_bytes(codes.0),
        componentSubType: u32::from_be_bytes(codes.1),
        componentManufacturer: u32::from_be_bytes(MANUFACTURER),
        componentFlags: 0,
        componentFlagsMask: 0,
    };
    // SAFETY: the factory makes a unit of the interface below.
    unsafe {
        AudioComponentRegister(
            NonNull::from(&mut description),
            &CFString::from_str(NAME),
            VERSION,
            Some(make),
        )
    };
}

unsafe extern "C-unwind" fn make(
    description: NonNull<AudioComponentDescription>,
) -> *mut AudioComponentPlugInInterface {
    reserve();
    // SAFETY: the system describes the unit it wants.
    let subtype = unsafe { description.as_ref() }.componentSubType;
    let extension = EXTENSION
        .get()
        .copied()
        .filter(|extension| u32::from_be_bytes(extension.codes.1) == subtype);
    let names = ["Quiet", "Loud"].map(CFString::from_str);
    let presets = [0, 1].map(|index: usize| AUPreset {
        presetNumber: index as i32,
        presetName: ptr::from_ref(&*names[index]),
    });
    Box::into_raw(Box::new(Unit {
        interface: AudioComponentPlugInInterface {
            Open: open,
            Close: close,
            Lookup: lookup,
            reserved: ptr::null_mut(),
        },
        values: [0.25, 0.5],
        preset: -1,
        names,
        presets,
        format: AudioStreamBasicDescription {
            mSampleRate: 44_100.0,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        },
        max_frames: 1156,
        extension,
    }))
    .cast()
}

unsafe extern "C-unwind" fn open(_: NonNull<c_void>, _: AudioComponentInstance) -> i32 {
    0
}

unsafe extern "C-unwind" fn close(this: NonNull<c_void>) -> i32 {
    // SAFETY: the box `make` gave, closed once.
    let unit = unsafe { Box::from_raw(this.cast::<Unit>().as_ptr()) };
    if let Some(extension) = unit.extension {
        (extension.close)();
    }
    0
}

unsafe extern "C-unwind" fn lookup(selector: i16) -> AudioComponentMethod {
    #[expect(non_upper_case_globals, reason = "Apple's names")]
    let method: *const () = match selector as c_uint {
        kAudioUnitInitializeSelect | kAudioUnitUninitializeSelect => nothing as *const (),
        kAudioUnitResetSelect
        | kAudioUnitAddPropertyListenerSelect
        | kAudioUnitRemovePropertyListenerSelect
        | kAudioUnitRemovePropertyListenerWithUserDataSelect
        | kAudioUnitAddRenderNotifySelect
        | kAudioUnitRemoveRenderNotifySelect => nothing as *const (),
        kAudioUnitGetPropertyInfoSelect => property_info as *const (),
        kAudioUnitGetPropertySelect => get_property as *const (),
        kAudioUnitSetPropertySelect => set_property as *const (),
        kAudioUnitGetParameterSelect => get_parameter as *const (),
        kAudioUnitSetParameterSelect => set_parameter as *const (),
        kAudioUnitScheduleParametersSelect => schedule as *const (),
        kAudioUnitRenderSelect => render as *const (),
        MIDI_EVENT_SELECT => midi_event as *const (),
        _ => return None,
    };
    // SAFETY: the system calls each method with the arguments of its selector, which are those it has here.
    Some(unsafe {
        transmute::<*const (), unsafe extern "C-unwind" fn(NonNull<c_void>, ...) -> i32>(method)
    })
}

/// Answers a call whose arguments it does not read.
unsafe extern "C-unwind" fn nothing(_: NonNull<Unit>) -> i32 {
    0
}

#[expect(non_upper_case_globals, reason = "Apple's names")]
unsafe extern "C-unwind" fn property_info(
    this: NonNull<Unit>,
    property: u32,
    scope: u32,
    _element: u32,
    size: *mut u32,
    writable: *mut u8,
) -> i32 {
    let (bytes, can_write) = match property {
        kAudioUnitProperty_StreamFormat => (size_of::<AudioStreamBasicDescription>(), true),
        kAudioUnitProperty_ElementCount => (4, false),
        kAudioUnitProperty_MaximumFramesPerSlice => (4, true),
        kAudioUnitProperty_ParameterList => (
            if scope == kAudioUnitScope_Global || scope == kAudioUnitScope_Input {
                4
            } else {
                0
            },
            false,
        ),
        kAudioUnitProperty_ParameterInfo => (size_of::<AudioUnitParameterInfo>(), false),
        kAudioUnitProperty_SetRenderCallback => (size_of::<AURenderCallbackStruct>(), true),
        kAudioUnitProperty_ClassInfo => (size_of::<*const c_void>(), true),
        kAudioUnitProperty_FactoryPresets => (size_of::<*const c_void>(), false),
        kAudioUnitProperty_PresentPreset => (size_of::<AUPreset>(), true),
        kAudioUnitProperty_CocoaUI => (size_of::<AudioUnitCocoaViewInfo>(), false),
        // SAFETY: the unit is live.
        _ => match unsafe { this.as_ref() }
            .extension
            .and_then(|extension| (extension.property_size)(property))
        {
            Some(size) => (size, false),
            None => return kAudioUnitErr_InvalidProperty,
        },
    };
    // SAFETY: null, or the caller's places.
    unsafe {
        if !size.is_null() {
            *size = bytes as u32;
        }
        if !writable.is_null() {
            *writable = can_write.into();
        }
    }
    0
}

#[expect(non_upper_case_globals, reason = "Apple's names")]
unsafe extern "C-unwind" fn get_property(
    this: NonNull<Unit>,
    property: u32,
    scope: u32,
    element: u32,
    data: *mut c_void,
    size: *mut u32,
) -> i32 {
    // SAFETY: the caller has room for the size `property_info` gives, or passes no data to ask for it.
    unsafe {
        let status = property_info(this, property, scope, element, size, ptr::null_mut());
        if status != 0 || data.is_null() {
            return status;
        }
        let unit = this.as_ref();
        match property {
            kAudioUnitProperty_StreamFormat => data
                .cast::<AudioStreamBasicDescription>()
                .write(unit.format),
            kAudioUnitProperty_ElementCount => data.cast::<u32>().write(1),
            kAudioUnitProperty_MaximumFramesPerSlice => data.cast::<u32>().write(unit.max_frames),
            kAudioUnitProperty_ParameterList if *size > 0 => {
                data.cast::<u32>()
                    .write(if scope == kAudioUnitScope_Global {
                        11
                    } else {
                        22
                    });
            }
            kAudioUnitProperty_ParameterInfo => {
                let name = if element == 11 {
                    "Eleven"
                } else {
                    "Twenty-two"
                };
                let mut info = std::mem::zeroed::<AudioUnitParameterInfo>();
                info.cfNameString = CFRetained::into_raw(CFString::from_str(name)).as_ptr();
                info.flags = AudioUnitParameterOptions::Flag_HasCFNameString
                    | AudioUnitParameterOptions::Flag_CFNameRelease
                    | AudioUnitParameterOptions::Flag_IsReadable
                    | AudioUnitParameterOptions::Flag_IsWritable
                    | AudioUnitParameterOptions::Flag_CanRamp;
                info.maxValue = 1.0;
                data.cast::<AudioUnitParameterInfo>().write(info);
            }
            kAudioUnitProperty_ClassInfo => data.cast::<*const c_void>().write(unit.state()),
            kAudioUnitProperty_FactoryPresets => {
                let mut presets = [&raw const unit.presets[0], &raw const unit.presets[1]];
                let array = CFArray::new(None, presets.as_mut_ptr().cast(), 2, ptr::null());
                let array = array.expect("an array of two");
                data.cast::<*const CFArray>()
                    .write(CFRetained::into_raw(array).as_ptr());
            }
            kAudioUnitProperty_PresentPreset => {
                let name = unit.names.get(unit.preset as usize).cloned();
                data.cast::<AUPreset>().write(AUPreset {
                    presetNumber: unit.preset,
                    presetName: CFRetained::into_raw(
                        name.unwrap_or_else(|| CFString::from_str("Untitled")),
                    )
                    .as_ptr(),
                });
            }
            kAudioUnitProperty_CocoaUI => {
                // The class is in the test's own program.
                let _ = ViewFactory::class();
                let url = Retained::into_raw(NSBundle::mainBundle().bundleURL());
                let class = CFRetained::into_raw(CFString::from_str(FACTORY));
                data.cast::<AudioUnitCocoaViewInfo>()
                    .write(AudioUnitCocoaViewInfo {
                        mCocoaAUViewBundleLocation: NonNull::new_unchecked(url).cast(),
                        mCocoaAUViewClass: [class],
                    });
            }
            _ => {
                if let Some(extension) = unit.extension
                    && (extension.property_size)(property).is_some()
                {
                    return (extension.property)(property, data);
                }
            }
        }
    }
    0
}

impl Unit {
    fn value(&mut self, id: u32) -> Option<&mut f32> {
        match id {
            11 => Some(&mut self.values[0]),
            22 => Some(&mut self.values[1]),
            _ => None,
        }
    }

    /// A new dictionary the caller owns.
    fn state(&self) -> *const c_void {
        let code = |code| NSNumber::new_u32(u32::from_be_bytes(code));
        let bytes: Vec<u8> = self
            .values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect();
        let values: [&objc2::runtime::AnyObject; 6] = [
            &NSNumber::new_i32(0),
            &code(V2_EFFECT.0),
            &code(V2_EFFECT.1),
            &code(MANUFACTURER),
            ns_string!("Untitled"),
            &NSData::with_bytes(&bytes),
        ];
        let keys =
            ["version", "type", "subtype", "manufacturer", "name", "data"].map(NSString::from_str);
        let state = NSDictionary::from_slices(&keys.each_ref().map(|key| &**key), &values);
        Retained::into_raw(state).cast()
    }
}

#[expect(non_upper_case_globals, reason = "Apple's names")]
unsafe extern "C-unwind" fn set_property(
    mut this: NonNull<Unit>,
    property: u32,
    _scope: u32,
    _element: u32,
    data: *const c_void,
    _size: u32,
) -> i32 {
    // SAFETY: the unit is live, and the caller's data is of the property's type.
    unsafe {
        let unit = this.as_mut();
        match property {
            kAudioUnitProperty_StreamFormat => {
                unit.format = data.cast::<AudioStreamBasicDescription>().read()
            }
            kAudioUnitProperty_MaximumFramesPerSlice => unit.max_frames = data.cast::<u32>().read(),
            kAudioUnitProperty_SetRenderCallback => {}
            // It knows the property, and takes no document's state.
            kAudioUnitProperty_ClassInfoFromDocument => {
                return kAudioUnitErr_InvalidPropertyValue;
            }
            kAudioUnitProperty_ClassInfo => {
                let state = &*data.cast::<*const NSDictionary<NSString>>().read();
                let bytes = state
                    .objectForKey(ns_string!("data"))
                    .and_then(|d| d.downcast::<NSData>().ok());
                let Some(bytes) = bytes
                    .map(|bytes| bytes.to_vec())
                    .filter(|bytes| bytes.len() == 8)
                else {
                    return kAudioUnitErr_InvalidPropertyValue;
                };
                for (value, bytes) in unit.values.iter_mut().zip(bytes.as_chunks::<4>().0) {
                    *value = f32::from_ne_bytes(*bytes);
                }
                unit.preset = -1;
            }
            kAudioUnitProperty_PresentPreset => {
                let preset = data.cast::<AUPreset>().read();
                unit.values[0] = match preset.presetNumber {
                    0 => 0.1,
                    1 => 0.9,
                    // As Apple's own base class, it notes a user's preset and keeps its values.
                    ..0 => unit.values[0],
                    _ => return kAudioUnitErr_InvalidPropertyValue,
                };
                unit.preset = preset.presetNumber;
            }
            _ => return kAudioUnitErr_InvalidProperty,
        }
    }
    0
}

unsafe extern "C-unwind" fn get_parameter(
    mut this: NonNull<Unit>,
    id: u32,
    _scope: u32,
    _element: u32,
    value: NonNull<f32>,
) -> i32 {
    // SAFETY: the unit is live, and the caller has a place for the value.
    unsafe {
        match this.as_mut().value(id) {
            Some(current) => value.write(*current),
            None => return kAudioUnitErr_InvalidParameter,
        }
    }
    0
}

unsafe extern "C-unwind" fn set_parameter(
    mut this: NonNull<Unit>,
    id: u32,
    _scope: u32,
    _element: u32,
    value: f32,
    offset: u32,
) -> i32 {
    // SAFETY: the unit is live.
    let Some(current) = (unsafe { this.as_mut() }).value(id) else {
        return kAudioUnitErr_InvalidParameter;
    };
    *current = value;
    see(Seen::Parameter {
        address: id.into(),
        offset: offset.into(),
        ramp: 0,
        value,
    });
    0
}

/// `AudioUnitParameterEvent`, which the toolbox crate leaves out.
#[repr(C)]
struct ParameterEvent {
    scope: u32,
    element: u32,
    parameter: u32,
    kind: AUParameterEventType,
    values: EventValues,
}

#[repr(C)]
union EventValues {
    ramp: Ramp,
    immediate: Immediate,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Ramp {
    start_offset: i32,
    frames: u32,
    start_value: f32,
    end_value: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Immediate {
    offset: u32,
    value: f32,
}

unsafe extern "C-unwind" fn schedule(
    mut this: NonNull<Unit>,
    events: NonNull<ParameterEvent>,
    count: u32,
) -> i32 {
    // SAFETY: the unit is live, and the caller has `count` events, each of the type it says.
    unsafe {
        for event in std::slice::from_raw_parts(events.as_ptr(), count as usize) {
            let (offset, ramp, value) = if event.kind == AUParameterEventType::ParameterEvent_Ramped
            {
                let ramp = event.values.ramp;
                (ramp.start_offset.into(), ramp.frames, ramp.end_value)
            } else {
                let immediate = event.values.immediate;
                (immediate.offset.into(), 0, immediate.value)
            };
            if let Some(current) = this.as_mut().value(event.parameter) {
                *current = value;
            }
            see(Seen::Parameter {
                address: event.parameter.into(),
                offset,
                ramp,
                value,
            });
        }
    }
    0
}

unsafe extern "C-unwind" fn midi_event(
    _: NonNull<Unit>,
    status: u32,
    data1: u32,
    data2: u32,
    offset: u32,
) -> i32 {
    see(Seen::Midi {
        offset: offset.into(),
        cable: 0,
        words: [status, data1, data2, 0],
    });
    0
}

unsafe extern "C-unwind" fn render(
    this: NonNull<Unit>,
    _flags: *mut AudioUnitRenderActionFlags,
    _time: NonNull<AudioTimeStamp>,
    _bus: u32,
    _frames: u32,
    output: NonNull<AudioBufferList>,
) -> i32 {
    // SAFETY: the unit is live, and the caller's list counts its buffers.
    unsafe {
        if let Some(extension) = this.as_ref().extension {
            (extension.render)();
        }
        let first =
            (&raw const (*output.as_ptr()).mBuffers).cast::<objc2_core_audio_types::AudioBuffer>();
        for index in 0..(*output.as_ptr()).mNumberBuffers as usize {
            let buffer = first.add(index).read();
            if !buffer.mData.is_null() {
                ptr::write_bytes(buffer.mData.cast::<u8>(), 0, buffer.mDataByteSize as usize);
            }
        }
    }
    0
}

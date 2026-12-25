use std::cell::{Cell, OnceCell};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Once;

use block2::{DynBlock, RcBlock};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::Bool;
use objc2::{AllocAnyThread, ClassType, DefinedClass, define_class, msg_send};
use objc2_audio_toolbox::{
    AUAudioUnit, AUAudioUnitBus, AUAudioUnitBusArray, AUAudioUnitBusType, AUAudioUnitPreset,
    AUAudioUnitStatus, AUParameterNode, AUParameterTree, AudioComponentDescription,
    AudioComponentInstantiationOptions, AudioUnitParameterOptions, AudioUnitParameterUnit,
    AudioUnitRenderActionFlags, kAudioComponentErr_InstanceInvalidated,
    kAudioUnitErr_CannotDoInCurrentContext, kAudioUnitErr_FailedInitialization,
};
use objc2_avf_audio::AVAudioFormat;
use objc2_core_audio_kit::AUAudioUnitViewConfiguration;
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp};
use objc2_foundation::{
    NSArray, NSError, NSIndexSet, NSInteger, NSNumber, NSString, NSTimeInterval, ns_string,
};

/// The manufacturer code of every test unit.
pub const MANUFACTURER: [u8; 4] = *b"tuTT";
/// The name every variant is registered under.
pub const NAME: &str = "Tutti: Test";
/// The version every variant is registered with: 1.2.3.
pub const VERSION: u32 = 0x0001_0203;

/// What a test unit does. Every variant is an effect with two stereo inputs and two stereo outputs. Output 0 is
/// twice input 0 plus input 1, and output 1 is input 0, pulled again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Nothing else.
    Plain,
    /// Pulls its inputs with no buffers of its own, and overwrites what it is given.
    PullsInPlace,
    /// Pulls each input in two parts, each at its own time.
    PullsInParts,
    /// Answers with memory of its own in place of the host's output buffers.
    OwnMemory,
    /// Like [`OwnMemory`](Self::OwnMemory), but it says each buffer is one sample shorter than the block.
    ShortMemory,
    /// Fills its outputs with ones and says they are silent.
    Silent,
    /// Does not render.
    RenderFails,
    /// Renders as a unit whose own process ended.
    Invalidated,
    /// Does not allocate its render resources.
    AllocateFails,
    /// Writes the block's time: channel 0 of output 0 starts with the sample time, then the host time or -1.
    Time,
    /// Says it has more MIDI cables each way than a cable number can name.
    ManyCables,
    /// Answers nil where Apple's headers allow none: for its input buses, user presets, MIDI output names, parameters
    /// for an overview, supported view configurations, and its parameter's short name. Its one factory preset has no
    /// name.
    NilAnswers,
}

impl Variant {
    /// Every variant.
    pub const ALL: [Self; 12] = [
        Self::Plain,
        Self::PullsInPlace,
        Self::PullsInParts,
        Self::OwnMemory,
        Self::ShortMemory,
        Self::Silent,
        Self::RenderFails,
        Self::Invalidated,
        Self::AllocateFails,
        Self::Time,
        Self::ManyCables,
        Self::NilAnswers,
    ];

    /// The variant's subtype code.
    #[must_use]
    pub const fn subtype(self) -> [u8; 4] {
        match self {
            Self::Plain => *b"plan",
            Self::PullsInPlace => *b"inpl",
            Self::PullsInParts => *b"part",
            Self::OwnMemory => *b"ownm",
            Self::ShortMemory => *b"shrt",
            Self::Silent => *b"sile",
            Self::RenderFails => *b"rend",
            Self::Invalidated => *b"invl",
            Self::AllocateFails => *b"allo",
            Self::Time => *b"time",
            Self::ManyCables => *b"cabl",
            Self::NilAnswers => *b"nilA",
        }
    }
}

/// Registers every test unit in this process, once.
pub fn register() {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        crate::music::register();
        crate::v2::register();
        for variant in Variant::ALL {
            // SAFETY: the class is a subclass of `AUAudioUnit`.
            unsafe {
                AUAudioUnit::registerSubclass_asComponentDescription_name_version(
                    TestUnit::class(),
                    AudioComponentDescription {
                        componentType: u32::from_be_bytes(*b"aufx"),
                        componentSubType: u32::from_be_bytes(variant.subtype()),
                        componentManufacturer: u32::from_be_bytes(MANUFACTURER),
                        componentFlags: 0,
                        componentFlagsMask: 0,
                    },
                    &NSString::from_str(NAME),
                    VERSION,
                );
            }
        }
    });
}

pub(crate) type Pull = dyn Fn(
    NonNull<AudioUnitRenderActionFlags>,
    NonNull<AudioTimeStamp>,
    u32,
    isize,
    NonNull<AudioBufferList>,
) -> AUAudioUnitStatus;

pub(crate) type InternalRender = dyn Fn(
    NonNull<AudioUnitRenderActionFlags>,
    NonNull<AudioTimeStamp>,
    u32,
    isize,
    NonNull<AudioBufferList>,
    *const c_void,
    *mut DynBlock<Pull>,
) -> AUAudioUnitStatus;

struct Ivars {
    variant: Cell<Variant>,
    inputs: OnceCell<Retained<AUAudioUnitBusArray>>,
    outputs: OnceCell<Retained<AUAudioUnitBusArray>>,
    render: OnceCell<RcBlock<InternalRender>>,
    tree: OnceCell<Retained<AUParameterTree>>,
}

define_class!(
    // SAFETY: `AUAudioUnit` is made to be subclassed, and `TestUnit` has no `Drop`.
    #[unsafe(super(AUAudioUnit))]
    #[name = "TuttiAuTestUnit"]
    #[ivars = Ivars]
    struct TestUnit;

    impl TestUnit {
        #[unsafe(method_id(initWithComponentDescription:options:error:))]
        fn init(
            this: Allocated<Self>,
            description: AudioComponentDescription,
            options: AudioComponentInstantiationOptions,
            error: *mut *mut NSError,
        ) -> Option<Retained<Self>> {
            Self::new(this, description, options, error)
        }

        #[unsafe(method_id(inputBusses))]
        fn input_buses(&self) -> Option<Retained<AUAudioUnitBusArray>> {
            self.ivars().inputs.get().cloned()
        }

        #[unsafe(method_id(outputBusses))]
        fn output_buses(&self) -> Option<Retained<AUAudioUnitBusArray>> {
            self.ivars().outputs.get().cloned()
        }

        #[unsafe(method(internalRenderBlock))]
        fn internal_render_block(&self) -> *mut DynBlock<InternalRender> {
            self.ivars().render.get().map_or(ptr::null_mut(), RcBlock::as_ptr)
        }

        #[unsafe(method(latency))]
        fn latency(&self) -> NSTimeInterval {
            0.25
        }

        #[unsafe(method(tailTime))]
        fn tail_time(&self) -> NSTimeInterval {
            f64::INFINITY
        }

        #[unsafe(method(virtualMIDICableCount))]
        fn cable_count(&self) -> NSInteger {
            match self.ivars().variant.get() {
                Variant::ManyCables => NSInteger::MAX,
                _ => 0,
            }
        }

        #[unsafe(method_id(MIDIOutputNames))]
        fn midi_output_names(&self) -> Option<Retained<NSArray<NSString>>> {
            let count = match self.ivars().variant.get() {
                Variant::NilAnswers => None,
                Variant::ManyCables => Some(300),
                _ => Some(0),
            };
            count.map(|count| NSArray::from_retained_slice(&vec![NSString::from_str("out"); count]))
        }

        #[unsafe(method_id(parameterTree))]
        fn parameter_tree(&self) -> Option<Retained<AUParameterTree>> {
            self.ivars().tree.get().cloned()
        }

        #[unsafe(method_id(parametersForOverviewWithCount:))]
        fn overview(&self, _count: NSInteger) -> Option<Retained<NSArray<NSNumber>>> {
            (self.ivars().variant.get() != Variant::NilAnswers).then(NSArray::new)
        }

        #[unsafe(method_id(supportedViewConfigurations:))]
        fn supported_view_configurations(
            &self,
            _available: &NSArray<AUAudioUnitViewConfiguration>,
        ) -> Option<Retained<NSIndexSet>> {
            (self.ivars().variant.get() != Variant::NilAnswers).then(NSIndexSet::new)
        }

        #[unsafe(method_id(userPresets))]
        fn user_presets(&self) -> Option<Retained<NSArray<AUAudioUnitPreset>>> {
            (self.ivars().variant.get() != Variant::NilAnswers).then(NSArray::new)
        }

        #[unsafe(method_id(factoryPresets))]
        fn factory_presets(&self) -> Option<Retained<NSArray<AUAudioUnitPreset>>> {
            // SAFETY: a plain object.
            (self.ivars().variant.get() == Variant::NilAnswers)
                .then(|| NSArray::from_retained_slice(&[unsafe { AUAudioUnitPreset::new() }]))
        }

        #[unsafe(method(allocateRenderResourcesAndReturnError:))]
        fn allocate(&self, error: *mut *mut NSError) -> Bool {
            if self.ivars().variant.get() == Variant::AllocateFails {
                refuse(error, kAudioUnitErr_FailedInitialization);
                return Bool::NO;
            }
            // SAFETY: the superclass's own method, with the caller's error.
            unsafe { msg_send![super(self), allocateRenderResourcesAndReturnError: error] }
        }
    }
);

impl TestUnit {
    fn new(
        this: Allocated<Self>,
        description: AudioComponentDescription,
        options: AudioComponentInstantiationOptions,
        error: *mut *mut NSError,
    ) -> Option<Retained<Self>> {
        let variant = Variant::ALL
            .into_iter()
            .find(|v| u32::from_be_bytes(v.subtype()) == description.componentSubType)?;
        let this = this.set_ivars(Ivars {
            variant: Cell::new(variant),
            inputs: OnceCell::new(),
            outputs: OnceCell::new(),
            render: OnceCell::new(),
            tree: OnceCell::new(),
        });
        // SAFETY: the designated initialiser of the superclass.
        let this: Option<Retained<Self>> = unsafe {
            msg_send![super(this), initWithComponentDescription: description, options: options, error: error]
        };
        let this = this?;
        if variant == Variant::NilAnswers {
            let _ = this.ivars().tree.set(tree_without_short_names());
        } else {
            let _ =
                this.ivars()
                    .inputs
                    .set(buses(&this, AUAudioUnitBusType::Input, &["Main", "Side"]));
        }
        let _ =
            this.ivars()
                .outputs
                .set(buses(&this, AUAudioUnitBusType::Output, &["Mix", "Copy"]));
        let _ = this.ivars().render.set(render_block(variant));
        Some(this)
    }
}

/// A tree of one parameter, `Level`, which has no shorter name to give.
fn tree_without_short_names() -> Retained<AUParameterTree> {
    let short_name = RcBlock::new(|_node: NonNull<AUParameterNode>, _len: NSInteger| {
        ptr::null_mut::<NSString>()
    });
    // SAFETY: a new parameter in a new tree, and a block of the type the property states, but for its nil.
    unsafe {
        let level = AUParameterTree::createParameterWithIdentifier_name_address_min_max_unit_unitName_flags_valueStrings_dependentParameters(
            ns_string!("level"),
            ns_string!("Level"),
            0,
            0.0,
            1.0,
            AudioUnitParameterUnit::Generic,
            None,
            AudioUnitParameterOptions::Flag_IsReadable | AudioUnitParameterOptions::Flag_IsWritable,
            None,
            None,
        );
        let tree = AUParameterTree::createTreeWithChildren(&NSArray::from_retained_slice(&[
            Retained::into_super(level),
        ]));
        let _: () = msg_send![&*tree, setImplementorDisplayNameWithLengthCallback: &*short_name];
        tree
    }
}

/// Answers a call with an error of `code`.
pub(crate) fn refuse(error: *mut *mut NSError, code: i32) {
    if !error.is_null() {
        // SAFETY: a new error with the code of the failure.
        let refused = unsafe {
            NSError::errorWithDomain_code_userInfo(
                ns_string!("NSOSStatusErrorDomain"),
                code as isize,
                None,
            )
        };
        // SAFETY: the caller's place for an autoreleased error.
        unsafe { *error = Retained::autorelease_ptr(refused) };
    }
}

/// Stereo buses with these names.
pub(crate) fn buses(
    unit: &AUAudioUnit,
    kind: AUAudioUnitBusType,
    names: &[&str],
) -> Retained<AUAudioUnitBusArray> {
    let buses: Vec<_> = names
        .iter()
        .map(|name| {
            // SAFETY: a standard format of two channels exists, and a bus takes it.
            unsafe {
                let format = AVAudioFormat::initStandardFormatWithSampleRate_channels(
                    AVAudioFormat::alloc(),
                    44_100.0,
                    2,
                )
                .expect("a stereo format");
                let bus: Result<Retained<AUAudioUnitBus>, Retained<NSError>> =
                    msg_send![AUAudioUnitBus::alloc(), initWithFormat: &*format, error: _];
                let bus = bus.expect("a bus");
                bus.setName(Some(&NSString::from_str(name)));
                bus
            }
        })
        .collect();
    // SAFETY: the unit owns the array, which refers back to it without retaining it.
    unsafe {
        AUAudioUnitBusArray::initWithAudioUnit_busType_busses(
            AUAudioUnitBusArray::alloc(),
            unit,
            kind,
            &NSArray::from_retained_slice(&buses),
        )
    }
}

const MAX_FRAMES: usize = 4096;

/// A buffer list of two channels.
#[repr(C)]
struct Stereo {
    count: u32,
    buffers: [AudioBuffer; 2],
}

fn render_block(variant: Variant) -> RcBlock<InternalRender> {
    let memory: Vec<Cell<f32>> = vec![Cell::new(0.0); 6 * MAX_FRAMES];
    RcBlock::new(
        move |flags: NonNull<AudioUnitRenderActionFlags>,
              time: NonNull<AudioTimeStamp>,
              frames: u32,
              bus: isize,
              output: NonNull<AudioBufferList>,
              _events: *const c_void,
              pull: *mut DynBlock<Pull>| {
            if variant == Variant::RenderFails {
                return kAudioUnitErr_CannotDoInCurrentContext;
            }
            if variant == Variant::Invalidated {
                return kAudioComponentErr_InstanceInvalidated;
            }
            // SAFETY: the host renders at most `MAX_FRAMES` stereo frames, and its pointers live for the call.
            unsafe {
                render(
                    variant,
                    &memory,
                    flags,
                    time,
                    frames,
                    bus,
                    output.cast(),
                    pull,
                )
            }
        },
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of Apple's render block"
)]
unsafe fn render(
    variant: Variant,
    memory: &[Cell<f32>],
    flags: NonNull<AudioUnitRenderActionFlags>,
    time: NonNull<AudioTimeStamp>,
    frames: u32,
    bus: isize,
    output: NonNull<Stereo>,
    pull: *mut DynBlock<Pull>,
) -> AUAudioUnitStatus {
    let count = frames as usize;
    let plane = |index: usize| memory[index * MAX_FRAMES].as_ptr();
    // SAFETY: the caller's.
    let output = unsafe { &mut *output.as_ptr() };
    let mut inputs = [[ptr::null_mut::<f32>(); 2]; 2];
    let pulled = if bus == 0 { 2 } else { 1 };
    for (index, input) in inputs.iter_mut().enumerate().take(pulled) {
        let parts = if variant == Variant::PullsInParts {
            [frames / 3, frames - frames / 3]
        } else {
            [0, frames]
        };
        let mut start = 0;
        for part in parts.into_iter().filter(|&part| part > 0) {
            let mut list = Stereo {
                count: 2,
                buffers: [0, 1].map(|channel| AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: part * 4,
                    mData: if variant == Variant::PullsInPlace {
                        ptr::null_mut()
                    } else {
                        // SAFETY: the plane holds the whole block.
                        unsafe { plane(index * 2 + channel).add(start as usize) }.cast()
                    },
                }),
            };
            let mut pull_flags = AudioUnitRenderActionFlags(0);
            // SAFETY: the host's block, called inside the render call with a list of two planes.
            let status = unsafe {
                let mut time = *time.as_ptr();
                time.mSampleTime += f64::from(start);
                (*pull).call((
                    NonNull::from(&mut pull_flags),
                    NonNull::from(&mut time),
                    part,
                    index as isize,
                    NonNull::from(&mut list).cast(),
                ))
            };
            if status != 0 {
                return status;
            }
            if start == 0 {
                *input = list.buffers.map(|buffer| buffer.mData.cast());
            }
            start += part;
        }
    }
    for channel in 0..2 {
        if matches!(variant, Variant::OwnMemory | Variant::ShortMemory)
            || output.buffers[channel].mData.is_null()
        {
            output.buffers[channel].mData = plane(4 + channel).cast();
        }
        if variant == Variant::ShortMemory {
            output.buffers[channel].mDataByteSize -= 4;
        }
        let out = output.buffers[channel].mData.cast::<f32>();
        for frame in 0..count {
            // SAFETY: every plane holds `count` samples.
            unsafe {
                let main = inputs[0][channel].add(frame);
                let sample = if variant == Variant::Silent {
                    1.0
                } else if bus == 0 {
                    2.0 * *main + *inputs[1][channel].add(frame)
                } else {
                    *main
                };
                if variant == Variant::PullsInPlace {
                    *main = 99.0;
                }
                *out.add(frame) = sample;
            }
        }
    }
    if variant == Variant::Silent {
        // SAFETY: the host's flags, live for the call.
        unsafe {
            (*flags.as_ptr()).0 |= AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence.0
        };
    }
    if variant == Variant::Time && bus == 0 {
        // SAFETY: the host's time stamp, live for the call; the block has at least two frames.
        unsafe {
            let time = time.as_ref();
            let out = output.buffers[0].mData.cast::<f32>();
            *out = time.mSampleTime as f32;
            *out.add(1) = if time.mFlags.0 & 2 != 0 {
                time.mHostTime as f32
            } else {
                -1.0
            };
        }
    }
    0
}

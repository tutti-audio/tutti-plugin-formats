//! A version 3 unit with parameters, presets and MIDI. As a music effect it has one stereo input and output; as a
//! MIDI processor it has no audio.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::{c_double, c_void};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use block2::{DynBlock, RcBlock};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Bool};
use objc2::{AllocAnyThread, ClassType, DefinedClass, define_class, msg_send};
use objc2_audio_toolbox::{
    AUAudioUnit, AUAudioUnitBusArray, AUAudioUnitBusType, AUAudioUnitPreset,
    AUEventSampleTimeImmediate, AUHostTransportStateFlags, AUParameter, AUParameterNode,
    AUParameterTree, AUValue, AudioComponentDescription, AudioComponentInstantiationOptions,
    AudioUnitParameterOptions, AudioUnitParameterUnit, AudioUnitRenderActionFlags,
    kAudioUnitErr_NoConnection,
};
use objc2_core_audio_types::{AudioBufferList, AudioTimeStamp};
use objc2_core_midi::{MIDIEventList, MIDIProtocolID};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSInteger, NSNumber, NSString, ns_string};

use crate::seen::{Seen, reserve, see};
use crate::v3::{InternalRender, MANUFACTURER, NAME, Pull, VERSION, buses, refuse};

/// The type and subtype codes of the unit with audio.
pub const MUSIC_EFFECT: ([u8; 4], [u8; 4]) = (*b"aumf", *b"musi");
/// The type and subtype codes of the unit without.
pub const MIDI_PROCESSOR: ([u8; 4], [u8; 4]) = (*b"aumi", *b"midi");

/// The address of `filter.cutoff`, 20 to 20,000 Hz: too large for 32 bits.
pub const CUTOFF: u64 = 0x1_0000_0001;
/// The address of `filter.mode`, one of two names.
pub const MODE: u64 = 2;
/// The address of `gain`, from 0 to 1.
pub const GAIN: u64 = 3;

type Dictionary = NSDictionary<NSString, AnyObject>;
type EventListBlock = dyn Fn(i64, u8, NonNull<MIDIEventList>) -> i32;
type ContextBlock = dyn Fn(
    *mut c_double,
    *mut c_double,
    *mut isize,
    *mut c_double,
    *mut isize,
    *mut c_double,
) -> Bool;
type TransportBlock =
    dyn Fn(*mut AUHostTransportStateFlags, *mut c_double, *mut c_double, *mut c_double) -> Bool;

pub(crate) fn register() {
    for (kind, subtype) in [MUSIC_EFFECT, MIDI_PROCESSOR] {
        // SAFETY: the class is a subclass of `AUAudioUnit`.
        unsafe {
            AUAudioUnit::registerSubclass_asComponentDescription_name_version(
                MusicUnit::class(),
                AudioComponentDescription {
                    componentType: u32::from_be_bytes(kind),
                    componentSubType: u32::from_be_bytes(subtype),
                    componentManufacturer: u32::from_be_bytes(MANUFACTURER),
                    componentFlags: 0,
                    componentFlagsMask: 0,
                },
                &NSString::from_str(NAME),
                VERSION,
            );
        }
    }
}

/// The values of the parameters.
struct Values([(u64, AtomicU32); 3]);

impl Values {
    fn new() -> Self {
        Self(
            [(CUTOFF, 1000.0), (MODE, 0.0), (GAIN, 0.5)]
                .map(|(a, v): (_, f32)| (a, v.to_bits().into())),
        )
    }

    fn cell(&self, address: u64) -> &AtomicU32 {
        &self
            .0
            .iter()
            .find(|(a, _)| *a == address)
            .expect("an address of the unit")
            .1
    }

    fn get(&self, address: u64) -> f32 {
        f32::from_bits(self.cell(address).load(Ordering::Relaxed))
    }

    fn set(&self, address: u64, value: f32) {
        self.cell(address).store(value.to_bits(), Ordering::Relaxed);
    }
}

/// The host's blocks, as they were when the resources were allocated.
#[derive(Default)]
struct HostBlocks {
    midi: Option<RcBlock<EventListBlock>>,
    context: Option<RcBlock<ContextBlock>>,
    transport: Option<RcBlock<TransportBlock>>,
}

struct Ivars {
    subtype: Cell<u32>,
    values: Arc<Values>,
    host: std::rc::Rc<RefCell<HostBlocks>>,
    inputs: OnceCell<Retained<AUAudioUnitBusArray>>,
    outputs: OnceCell<Retained<AUAudioUnitBusArray>>,
    render: OnceCell<RcBlock<InternalRender>>,
    preset: RefCell<Option<Retained<AUAudioUnitPreset>>>,
    user_presets: RefCell<Vec<(Retained<AUAudioUnitPreset>, Retained<Dictionary>)>>,
}

define_class!(
    // SAFETY: `AUAudioUnit` is made to be subclassed, and `MusicUnit` has no `Drop`.
    #[unsafe(super(AUAudioUnit))]
    #[name = "TuttiAuMusicUnit"]
    #[ivars = Ivars]
    struct MusicUnit;

    impl MusicUnit {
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

        #[unsafe(method_id(MIDIOutputNames))]
        fn midi_output_names(&self) -> Retained<NSArray<NSString>> {
            NSArray::from_slice(&[ns_string!("Out")])
        }

        #[unsafe(method(AudioUnitMIDIProtocol))]
        fn midi_protocol(&self) -> MIDIProtocolID {
            MIDIProtocolID::Protocol_2_0
        }

        #[unsafe(method_id(parametersForOverviewWithCount:))]
        fn overview(&self, count: NSInteger) -> Retained<NSArray<NSNumber>> {
            let all = [NSNumber::new_u64(CUTOFF), NSNumber::new_u64(GAIN)];
            NSArray::from_retained_slice(&all[..(count as usize).min(2)])
        }

        #[unsafe(method_id(factoryPresets))]
        fn factory_presets(&self) -> Option<Retained<NSArray<AUAudioUnitPreset>>> {
            Some(NSArray::from_retained_slice(&[preset(0, "Dark"), preset(1, "Bright")]))
        }

        #[unsafe(method_id(currentPreset))]
        fn current_preset(&self) -> Option<Retained<AUAudioUnitPreset>> {
            self.ivars().preset.borrow().clone()
        }

        #[unsafe(method(setCurrentPreset:))]
        fn set_current_preset(&self, preset: Option<&AUAudioUnitPreset>) {
            self.select(preset);
        }

        #[unsafe(method(supportsUserPresets))]
        fn supports_user_presets(&self) -> bool {
            true
        }

        #[unsafe(method_id(userPresets))]
        fn user_presets(&self) -> Retained<NSArray<AUAudioUnitPreset>> {
            let presets = self.ivars().user_presets.borrow();
            NSArray::from_retained_slice(&presets.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>())
        }

        #[unsafe(method(saveUserPreset:error:))]
        fn save_user_preset(&self, preset: &AUAudioUnitPreset, _error: *mut *mut NSError) -> Bool {
            self.save(preset);
            Bool::YES
        }

        #[unsafe(method(deleteUserPreset:error:))]
        fn delete_user_preset(&self, preset: &AUAudioUnitPreset, error: *mut *mut NSError) -> Bool {
            let mut presets = self.ivars().user_presets.borrow_mut();
            // SAFETY: property reads.
            let index = presets.iter().position(|(p, _)| unsafe { p.number() == preset.number() });
            match index {
                Some(index) => {
                    presets.remove(index);
                    Bool::YES
                }
                None => {
                    refuse(error, kAudioUnitErr_NoConnection);
                    Bool::NO
                }
            }
        }

        #[unsafe(method_id(presetStateFor:error:))]
        fn preset_state(&self, preset: &AUAudioUnitPreset, error: *mut *mut NSError) -> Option<Retained<Dictionary>> {
            let state = self.state_of(preset);
            if state.is_none() {
                refuse(error, kAudioUnitErr_NoConnection);
            }
            state
        }

        /// Asks for the transport, which the host has only while it renders.
        #[unsafe(method(reset))]
        fn reset(&self) {
            see_transport(&self.ivars().host.borrow());
        }

        #[unsafe(method(allocateRenderResourcesAndReturnError:))]
        fn allocate(&self, error: *mut *mut NSError) -> Bool {
            self.take_host_blocks();
            // SAFETY: the superclass's own method, with the caller's error.
            unsafe { msg_send![super(self), allocateRenderResourcesAndReturnError: error] }
        }
    }
);

fn preset(number: isize, name: &str) -> Retained<AUAudioUnitPreset> {
    // SAFETY: a plain object and its two properties.
    unsafe {
        let preset: Retained<AUAudioUnitPreset> = msg_send![AUAudioUnitPreset::alloc(), init];
        preset.setNumber(number);
        preset.setName(&NSString::from_str(name));
        preset
    }
}

impl MusicUnit {
    fn new(
        this: Allocated<Self>,
        description: AudioComponentDescription,
        options: AudioComponentInstantiationOptions,
        error: *mut *mut NSError,
    ) -> Option<Retained<Self>> {
        reserve();
        let values = Arc::new(Values::new());
        let host = std::rc::Rc::default();
        let render = render_block(Arc::clone(&values), std::rc::Rc::clone(&host));
        let this = this.set_ivars(Ivars {
            subtype: Cell::new(description.componentSubType),
            values,
            host,
            inputs: OnceCell::new(),
            outputs: OnceCell::new(),
            render: OnceCell::from(render),
            preset: RefCell::new(None),
            user_presets: RefCell::new(Vec::new()),
        });
        // SAFETY: the designated initialiser of the superclass.
        let this: Option<Retained<Self>> = unsafe {
            msg_send![super(this), initWithComponentDescription: description, options: options, error: error]
        };
        let this = this?;
        let ivars = this.ivars();
        let has_audio = ivars.subtype.get() == u32::from_be_bytes(MUSIC_EFFECT.1);
        let names: &[&str] = if has_audio { &["Main"] } else { &[] };
        let _ = ivars
            .inputs
            .set(buses(&this, AUAudioUnitBusType::Input, names));
        let _ = ivars
            .outputs
            .set(buses(&this, AUAudioUnitBusType::Output, names));
        let tree = tree(&ivars.values);
        // SAFETY: the unit's own tree, made on the thread that makes the unit.
        unsafe { this.setParameterTree(Some(&tree)) };
        Some(this)
    }

    fn take_host_blocks(&self) {
        // SAFETY: the host's blocks, which are null or of these types.
        unsafe {
            let midi: *mut DynBlock<EventListBlock> = msg_send![self, MIDIOutputEventListBlock];
            *self.ivars().host.borrow_mut() = HostBlocks {
                midi: RcBlock::copy(midi),
                context: RcBlock::copy(self.musicalContextBlock()),
                transport: RcBlock::copy(self.transportStateBlock()),
            };
        }
    }

    fn select(&self, preset: Option<&AUAudioUnitPreset>) {
        let Some(preset) = preset else { return };
        // SAFETY: property reads and writes on the main thread.
        unsafe {
            match preset.number() {
                0 => self.set_cutoff(100.0),
                1 => self.set_cutoff(10_000.0),
                _ => match self.state_of(preset) {
                    Some(state) => self.setFullState(Some(&state)),
                    None => return,
                },
            }
            *self.ivars().preset.borrow_mut() = Some(crate::music::preset(
                preset.number(),
                &preset.name().to_string(),
            ));
        }
    }

    /// Through the tree, so that the host's view of the parameter changes too.
    fn set_cutoff(&self, value: f32) {
        // SAFETY: calls on the unit's own tree, on the main thread.
        unsafe {
            let tree = self.parameterTree().expect("a tree");
            let cutoff = tree.parameterWithAddress(CUTOFF).expect("a cutoff");
            cutoff.setValue(value);
        }
    }

    fn state_of(&self, preset: &AUAudioUnitPreset) -> Option<Retained<Dictionary>> {
        let presets = self.ivars().user_presets.borrow();
        // SAFETY: property reads.
        let found = presets
            .iter()
            .find(|(p, _)| unsafe { p.number() == preset.number() });
        found.map(|(_, state)| state.clone())
    }

    /// Numbers the preset itself, as a unit may.
    fn save(&self, preset: &AUAudioUnitPreset) {
        // SAFETY: property reads, and a write to the caller's preset, as the header says.
        unsafe {
            let state = self.fullState().expect("a state");
            let mut presets = self.ivars().user_presets.borrow_mut();
            preset.setNumber(-10 - presets.len() as isize);
            presets.push((
                crate::music::preset(preset.number(), &preset.name().to_string()),
                state,
            ));
        }
    }
}

fn tree(values: &Arc<Values>) -> Retained<AUParameterTree> {
    let flags =
        AudioUnitParameterOptions::Flag_IsReadable | AudioUnitParameterOptions::Flag_IsWritable;
    let node = |id,
                name,
                address,
                (min, max),
                unit,
                flags,
                strings: Option<&NSArray<NSString>>,
                dependents: Option<&NSArray<NSNumber>>| {
        // SAFETY: a new parameter with a value of each property's type.
        let parameter = unsafe {
            AUParameterTree::createParameterWithIdentifier_name_address_min_max_unit_unitName_flags_valueStrings_dependentParameters(
                id, name, address, min, max, unit, None, flags, strings, dependents,
            )
        };
        // SAFETY: a write before anything uses the parameter.
        unsafe { parameter.setValue(values.get(address)) };
        Retained::into_super(parameter)
    };
    let cutoff = node(
        ns_string!("cutoff"),
        ns_string!("Cutoff"),
        CUTOFF,
        (20.0, 20_000.0),
        AudioUnitParameterUnit::Hertz,
        flags
            | AudioUnitParameterOptions::Flag_CanRamp
            | AudioUnitParameterOptions::Flag_DisplayLogarithmic
            | AudioUnitParameterOptions::Flag_ValuesHaveStrings,
        None,
        None,
    );
    let mode = node(
        ns_string!("mode"),
        ns_string!("Mode"),
        MODE,
        (0.0, 1.0),
        AudioUnitParameterUnit::Indexed,
        flags,
        Some(&NSArray::from_slice(&[
            ns_string!("Low"),
            ns_string!("High"),
        ])),
        Some(&NSArray::from_retained_slice(&[NSNumber::new_u64(CUTOFF)])),
    );
    let gain = node(
        ns_string!("gain"),
        ns_string!("Gain"),
        GAIN,
        (0.0, 1.0),
        AudioUnitParameterUnit::LinearGain,
        flags,
        None,
        None,
    );
    let (observed, provided) = (Arc::clone(values), Arc::clone(values));
    let observe = RcBlock::new(move |parameter: NonNull<AUParameter>, value: AUValue| {
        // SAFETY: a live parameter of this tree.
        observed.set(unsafe { parameter.as_ref().address() }, value);
    });
    let provide = RcBlock::new(move |parameter: NonNull<AUParameter>| {
        // SAFETY: as above.
        provided.get(unsafe { parameter.as_ref().address() })
    });
    let to_text = RcBlock::new(|parameter: NonNull<AUParameter>, value: *const AUValue| {
        // SAFETY: a live parameter, and a value or null for the current one.
        let value = unsafe {
            value
                .as_ref()
                .map_or_else(|| parameter.as_ref().value(), |v| *v)
        };
        let text = Retained::autorelease_ptr(NSString::from_str(&format!("{value} units")));
        NonNull::new(text).expect("a string")
    });
    let from_text = RcBlock::new(
        |_: NonNull<AUParameter>, text: NonNull<NSString>| -> AUValue {
            // SAFETY: a live string.
            let text = unsafe { text.as_ref() }.to_string();
            text.trim_end_matches(" units").parse().unwrap_or(-1.0)
        },
    );
    // SAFETY: new nodes, each put in one place, and blocks of the types the properties state.
    unsafe {
        let filter = AUParameterTree::createGroupWithIdentifier_name_children(
            ns_string!("filter"),
            ns_string!("Filter"),
            &NSArray::from_retained_slice(&[cutoff, mode]),
        );
        let nodes: [Retained<AUParameterNode>; 2] = [Retained::into_super(filter), gain];
        let tree = AUParameterTree::createTreeWithChildren(&NSArray::from_retained_slice(&nodes));
        tree.setImplementorValueObserver(RcBlock::as_ptr(&observe));
        tree.setImplementorValueProvider(RcBlock::as_ptr(&provide));
        tree.setImplementorStringFromValueCallback(RcBlock::as_ptr(&to_text));
        tree.setImplementorValueFromStringCallback(RcBlock::as_ptr(&from_text));
        tree
    }
}

/// The start of every `AURenderEvent`. The toolbox crate leaves these types out.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct EventHeader {
    next: *const EventHeader,
    time: i64,
    kind: u8,
}

const PARAMETER: u8 = 1;
const PARAMETER_RAMP: u8 = 2;
const MIDI_EVENT_LIST: u8 = 10;

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct ParameterEvent {
    next: *const EventHeader,
    time: i64,
    kind: u8,
    reserved: [u8; 3],
    ramp: u32,
    address: u64,
    value: f32,
}

#[repr(C, packed(4))]
struct MidiEventListEvent {
    next: *const EventHeader,
    time: i64,
    kind: u8,
    reserved: u8,
    cable: u8,
    list: MIDIEventList,
}

fn render_block(
    values: Arc<Values>,
    host: std::rc::Rc<RefCell<HostBlocks>>,
) -> RcBlock<InternalRender> {
    RcBlock::new(
        move |_flags: NonNull<AudioUnitRenderActionFlags>,
              time: NonNull<AudioTimeStamp>,
              frames: u32,
              _bus: isize,
              output: NonNull<AudioBufferList>,
              events: *const c_void,
              _pull: *mut DynBlock<Pull>| {
            // SAFETY: the system's pointers, which live for the call.
            unsafe {
                let start = time.as_ref().mSampleTime;
                see_transport(&host.borrow());
                let mut event = events.cast::<EventHeader>();
                while !event.is_null() {
                    let header = event.read_unaligned();
                    take_event(event, header, start as i64, &values, &host.borrow());
                    event = header.next;
                }
                let buffers = (&raw const (*output.as_ptr()).mBuffers)
                    .cast::<objc2_core_audio_types::AudioBuffer>();
                let count = (*output.as_ptr()).mNumberBuffers as usize;
                if count == 0 {
                    see(Seen::Block {
                        sample_time: start,
                        frames,
                    });
                }
                for index in 0..count {
                    let data = (*buffers.add(index)).mData.cast::<f32>();
                    if !data.is_null() {
                        ptr::write_bytes(data, 0, frames as usize);
                    }
                }
            }
            0
        },
    )
}

/// # Safety
///
/// `event` is an event of the kind its header says.
unsafe fn take_event(
    event: *const EventHeader,
    header: EventHeader,
    start: i64,
    values: &Values,
    host: &HostBlocks,
) {
    let time = header.time;
    match header.kind {
        PARAMETER | PARAMETER_RAMP => {
            // SAFETY: the caller's.
            let change = unsafe { event.cast::<ParameterEvent>().read_unaligned() };
            values.set(change.address, change.value);
            see(Seen::Parameter {
                address: change.address,
                offset: time - start,
                ramp: change.ramp,
                value: change.value,
            });
        }
        MIDI_EVENT_LIST => {
            // SAFETY: the caller's; the list has one packet, of at most four words, as the test's host sends it.
            unsafe {
                let event = event.cast::<MidiEventListEvent>();
                let cable = (*event).cable;
                let list = &raw const (*event).list;
                let packet = (&raw const (*list).packet).cast::<objc2_core_midi::MIDIEventPacket>();
                let len = (&raw const (*packet).wordCount).read_unaligned() as usize;
                let mut words = [0; 4];
                for (index, word) in words.iter_mut().enumerate().take(len) {
                    *word = (&raw const (*packet).words)
                        .cast::<u32>()
                        .add(index)
                        .read_unaligned();
                }
                see(Seen::Midi {
                    offset: time - start,
                    cable,
                    words,
                });
                if let Some(send) = &host.midi {
                    let list = NonNull::new(list.cast_mut()).expect("a list");
                    // Back at its own time, then once more, early in the block and relative to it.
                    send.call((time, cable, list));
                    send.call((AUEventSampleTimeImmediate + 1, cable + 1, list));
                }
            }
        }
        _ => {}
    }
}

fn see_transport(host: &HostBlocks) {
    let mut n = [0.0; 7];
    let (mut denominator, mut to_next) = (0, 0);
    let mut flags = AUHostTransportStateFlags(0);
    if let Some(context) = &host.context {
        let [tempo, numerator, beat, downbeat, ..] = &mut n;
        if context
            .call((
                tempo,
                numerator,
                &mut denominator,
                beat,
                &mut to_next,
                downbeat,
            ))
            .as_bool()
        {
            see(Seen::Context(n[0], n[1], denominator, n[2], to_next, n[3]));
        }
    }
    if let Some(transport) = &host.transport {
        let [.., position, start, end] = &mut n;
        if transport.call((&mut flags, position, start, end)).as_bool() {
            see(Seen::Transport(flags.0, n[4], n[5], n[6]));
        }
    }
}

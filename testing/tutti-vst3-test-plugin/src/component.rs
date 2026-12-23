//! The two audio components: the gain effect (two-component: its controller is a separate class) and the
//! instrument (single component: it is its own edit controller).

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};

use tutti_vst3_sys::Steinberg::Vst::BusDirections_::{kInput, kOutput};
use tutti_vst3_sys::Steinberg::Vst::BusInfo_::BusFlags_::kDefaultActive;
use tutti_vst3_sys::Steinberg::Vst::BusTypes_::{kAux, kMain};
use tutti_vst3_sys::Steinberg::Vst::IProcessContextRequirements_::Flags_::{
    kNeedSystemTime, kNeedTempo, kNeedTransportState,
};
use tutti_vst3_sys::Steinberg::Vst::MediaTypes_::{kAudio, kEvent};
use tutti_vst3_sys::Steinberg::Vst::SpeakerArr::{kEmpty, kMono, kStereo};
use tutti_vst3_sys::Steinberg::Vst::{
    BusInfo, IAudioPresentationLatency, IAudioPresentationLatencyTrait, IAudioProcessor,
    IAudioProcessorTrait, IComponent, IComponentTrait, IConnectionPoint, IConnectionPointTrait,
    IEditController, IEditController2, IEditControllerHostEditing, IMessage,
    IProcessContextRequirements, IProcessContextRequirementsTrait, ProcessData, ProcessSetup,
    RoutingInfo, SpeakerArrangement,
};
use tutti_vst3_sys::Steinberg::{
    FUnknown, IBStream, IPluginBaseTrait, TUID, kInvalidArgument, kNotImplemented, kResultFalse,
    kResultOk, tresult,
};
use tutti_vst3_sys::{Class, Guid, Interface};

use crate::blob::{blob_or, read_blob, which, write_blob};
use crate::com::{Gate, Obj, bytes_tuid};
use crate::controller::{edit_controller, on_initialize, on_terminate};
use crate::ids::GAIN_CONTROLLER_CLASS;
use crate::object::Info;
use crate::record::{kind, lifecycle, role};
use crate::state::{LATENCY, TAIL, call, ext, ext_on, fault, res};
use crate::text::{fill_w, utf16};

/// The gain a restored state or the parameter sets, in plain units (default 1.0 = normalized 0.5).
pub(crate) const DEFAULT_GAIN: f32 = 1.0;

/// The slots of the bus tables: audio in 0 and 1, audio out 0, event in 0, event out 0.
const SLOT_AUDIO_IN0: usize = 0;
const SLOT_AUDIO_IN1: usize = 1;
const SLOT_AUDIO_OUT0: usize = 2;
const SLOT_EVENT_IN0: usize = 3;
const SLOT_EVENT_OUT0: usize = 4;

/// A voice of the instrument.
#[derive(Debug, Default)]
pub(crate) struct Voice {
    pub(crate) on: AtomicBool,
    pub(crate) pitch: AtomicI32,
    pub(crate) note_id: AtomicI32,
    pub(crate) freq: AtomicU64,
    pub(crate) phase: AtomicU64,
    pub(crate) amp: AtomicU32,
}

/// The gain component and the instrument.
#[derive(Debug)]
pub(crate) struct Comp {
    pub(crate) info: Info,
    /// The arrangements: audio in 0, audio in 1, audio out 0.
    pub(crate) arr: [AtomicU64; 3],
    /// The bus activations by slot.
    pub(crate) active: [AtomicBool; 5],
    pub(crate) gain: AtomicU32,
    pub(crate) rate: AtomicU64,
    pub(crate) voice: Voice,
}

impl Comp {
    pub(crate) fn new(role: u32) -> Comp {
        let gain = role == crate::record::role::GAIN;
        Comp {
            info: Info::new(role),
            arr: [
                AtomicU64::new(if gain { kStereo } else { 0 }),
                AtomicU64::new(if gain { kMono } else { 0 }),
                AtomicU64::new(kStereo),
            ],
            active: [
                AtomicBool::new(gain),
                AtomicBool::new(false),
                AtomicBool::new(true),
                AtomicBool::new(!gain),
                AtomicBool::new(false),
            ],
            gain: AtomicU32::new(DEFAULT_GAIN.to_bits()),
            rate: AtomicU64::new(44100.0f64.to_bits()),
            voice: Voice::default(),
        }
    }

    fn is_gain(&self) -> bool {
        self.info.role == role::GAIN
    }

    /// The slot of a bus, if it exists.
    pub(crate) fn slot(&self, media: i32, dir: i32, index: i32) -> Option<usize> {
        let media = media as u32;
        let dir = dir as u32;
        let gain = self.is_gain();
        match (media, dir, index) {
            (m, d, 0) if m == kAudio as u32 && d == kInput as u32 && gain => Some(SLOT_AUDIO_IN0),
            (m, d, 1) if m == kAudio as u32 && d == kInput as u32 && gain => Some(SLOT_AUDIO_IN1),
            (m, d, 0) if m == kAudio as u32 && d == kOutput as u32 => Some(SLOT_AUDIO_OUT0),
            (m, d, 0) if m == kEvent as u32 && d == kInput as u32 && !gain => Some(SLOT_EVENT_IN0),
            (m, d, 0) if m == kEvent as u32 && d == kOutput as u32 && !gain => {
                Some(SLOT_EVENT_OUT0)
            }
            _ => None,
        }
    }

    pub(crate) fn channels(&self, arr_slot: usize) -> i32 {
        self.arr[arr_slot].load(Ordering::SeqCst).count_ones() as i32
    }

    pub(crate) fn gain_plain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::SeqCst))
    }
}

impl Drop for Comp {
    fn drop(&mut self) {
        // SAFETY: the payload is still whole while it drops.
        crate::exchange::forget_processor(unsafe {
            crate::com::face::<Comp, IAudioProcessor>(self)
        });
        #[cfg(target_os = "linux")]
        crate::view_loop::register_on_release();
        crate::retain::release_all();
        self.info.destroyed();
    }
}

impl Class for Comp {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IProcessContextRequirements,
        IAudioPresentationLatency,
        IConnectionPoint,
        IEditController,
        IEditController2,
        IEditControllerHostEditing,
        tutti_vst3_sys::Steinberg::Vst::IProgramListData,
        tutti_vst3_sys::Steinberg::Vst::IUnitData,
        tutti_vst3_sys::Steinberg::Vst::IMidiMapping,
        tutti_vst3_sys::Steinberg::Vst::IMidiMapping2,
        tutti_vst3_sys::Steinberg::Vst::IMidiLearn2,
        tutti_vst3_sys::Steinberg::Vst::IPrefetchableSupport,
        tutti_vst3_sys::Steinberg::Vst::IDataExchangeReceiver,
    );
}

impl Obj for Comp {
    fn gate(&self, iid: &Guid) -> Gate {
        let gain = self.is_gain();
        if (*iid == IProcessContextRequirements::IID && !ext_on(ext::PROCESS_CONTEXT_REQUIREMENTS))
            || (*iid == IAudioPresentationLatency::IID && !ext_on(ext::PRESENTATION_LATENCY))
            || (*iid == IConnectionPoint::IID && !ext_on(ext::CONNECTION_POINT))
            || (*iid == IEditController2::IID && (gain || !ext_on(ext::EDIT_CONTROLLER2)))
            || (*iid == IEditControllerHostEditing::IID && (gain || !ext_on(ext::HOST_EDITING)))
            || (*iid == IEditController::IID && gain)
            || crate::extras::denied(iid)
            || crate::exchange::receiver_denied(gain, iid)
            || (gain && crate::extras::is_controller_only_of_component(iid))
        {
            return Gate::Deny;
        }
        if *iid == IEditController::IID && fault(fault::QUERY_NULL_OK) {
            return Gate::NullOk;
        }
        Gate::Normal
    }
}

crate::extras::extras_component!(Comp);

impl IPluginBaseTrait for Comp {
    unsafe fn initialize(&self, context: *mut FUnknown) -> tresult {
        crate::exchange::remember_processor(
            crate::com::face::<Comp, IAudioProcessor>(self),
            crate::com::face::<Comp, tutti_vst3_sys::Steinberg::Vst::IComponent>(self).cast(),
        );
        on_initialize(&self.info, context, 1)
    }
    unsafe fn terminate(&self) -> tresult {
        on_terminate(&self.info)
    }
}

fn bus_name(gain: bool, media: u32, dir: u32, index: i32) -> Vec<u16> {
    let name = match (gain, media == kAudio as u32, dir == kInput as u32, index) {
        (true, true, true, 0) => "Main In",
        (true, true, true, _) => "Aux In",
        (_, true, false, _) => "Main Out",
        (_, false, true, _) => "Notes",
        _ => "Notes Out",
    };
    let mut u = utf16(name);
    if name == "Main Out" && fault(fault::BUS_NAME_SURROGATE) {
        u = utf16("Main");
        u.push(0xD800);
    }
    u
}

impl IComponentTrait for Comp {
    unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
        let late = fault(fault::CONTROLLER_CLASS_AFTER_INIT);
        self.info.check(
            call::GET_CONTROLLER_CLASS_ID,
            if late {
                &[lifecycle::CREATED, lifecycle::INITIALIZED]
            } else {
                &[lifecycle::CREATED]
            },
        );
        let early = late && self.info.state() == lifecycle::CREATED;
        let default = if self.is_gain() && !class_id.is_null() && !early {
            *class_id = bytes_tuid(GAIN_CONTROLLER_CLASS);
            kResultOk
        } else {
            kNotImplemented
        };
        let r = res(call::GET_CONTROLLER_CLASS_ID, default);
        self.info
            .rec(kind::GET_CONTROLLER_CLASS_ID, 0, i64::from(r), 0.0);
        r
    }

    unsafe fn setIoMode(&self, mode: i32) -> tresult {
        self.info.check(call::SET_IO_MODE, &[lifecycle::CREATED]);
        let r = res(call::SET_IO_MODE, kResultOk);
        self.info
            .rec(kind::SET_IO_MODE, i64::from(mode), i64::from(r), 0.0);
        r
    }

    unsafe fn getBusCount(&self, media: i32, dir: i32) -> i32 {
        self.info.check(call::GET_BUS_COUNT, &Info::LIVE);
        let n = if fault(fault::BUS_COUNT_NEGATIVE) {
            -1
        } else {
            (0..2)
                .take_while(|&i| self.slot(media, dir, i).is_some())
                .count() as i32
        };
        self.info.rec(
            kind::GET_BUS_COUNT,
            i64::from(media),
            i64::from(dir),
            f64::from(n),
        );
        n
    }

    unsafe fn getBusInfo(&self, media: i32, dir: i32, index: i32, bus: *mut BusInfo) -> tresult {
        self.info.check(call::GET_BUS_INFO, &Info::LIVE);
        let packed = i64::from(media) | i64::from(dir) << 8 | i64::from(index) << 16;
        let (r, channels) = match (self.slot(media, dir, index), bus.is_null()) {
            (Some(slot), false) => {
                let audio = media as u32 == kAudio as u32;
                let events = if ext_on(ext::HUGE_EVENT_CHANNELS) {
                    1 << 16
                } else {
                    16
                };
                let mut channels = if audio { self.channels(slot) } else { events };
                if audio && slot == SLOT_AUDIO_OUT0 && fault(fault::BUS_CHANNEL_DISAGREES) {
                    channels += 1;
                }
                let b = &mut *bus;
                b.mediaType = media;
                b.direction = dir;
                b.channelCount = channels;
                fill_w(
                    &mut b.name,
                    &bus_name(self.is_gain(), media as u32, dir as u32, index),
                );
                let aux = slot == SLOT_AUDIO_IN1;
                b.busType = if aux { kAux as i32 } else { kMain as i32 };
                let default_active = !(aux || slot == SLOT_EVENT_OUT0);
                b.flags = if default_active {
                    kDefaultActive as u32
                } else {
                    0
                };
                (kResultOk, channels)
            }
            _ => (kInvalidArgument, 0),
        };
        self.info.rec(
            kind::GET_BUS_INFO,
            packed,
            i64::from(r),
            f64::from(channels),
        );
        r
    }

    unsafe fn getRoutingInfo(&self, _in: *mut RoutingInfo, _out: *mut RoutingInfo) -> tresult {
        self.info.check(call::GET_ROUTING_INFO, &Info::LIVE);
        let r = res(call::GET_ROUTING_INFO, kNotImplemented);
        self.info.rec(kind::GET_ROUTING_INFO, 0, i64::from(r), 0.0);
        r
    }

    unsafe fn activateBus(&self, media: i32, dir: i32, index: i32, state: u8) -> tresult {
        self.info.check(
            call::ACTIVATE_BUS,
            &[lifecycle::INITIALIZED, lifecycle::SETUP_DONE],
        );
        let packed = i64::from(media) | i64::from(dir) << 8 | i64::from(index) << 16;
        let r = match self.slot(media, dir, index) {
            Some(slot) => {
                self.active[slot].store(state != 0, Ordering::SeqCst);
                res(call::ACTIVATE_BUS, kResultOk)
            }
            None => kInvalidArgument,
        };
        self.info
            .rec(kind::ACTIVATE_BUS, packed, i64::from(state), f64::from(r));
        r
    }

    unsafe fn setActive(&self, state: u8) -> tresult {
        let on = state != 0;
        self.info.check(
            call::SET_ACTIVE,
            &[if on {
                lifecycle::SETUP_DONE
            } else {
                lifecycle::ACTIVE
            }],
        );
        let r = res(call::SET_ACTIVE, kResultOk);
        self.info
            .rec(kind::SET_ACTIVE, i64::from(state), i64::from(r), 0.0);
        if on && crate::state::fault(crate::state::fault::RESTART_IN_SET_ACTIVE) {
            let mut rec = crate::record::Record::default();
            crate::host_calls::host_call(
                crate::host_calls::host_call::HANDLER_RESTART,
                1 << 3,
                0.0,
                &mut rec,
            );
        }
        if r == kResultOk {
            self.info.set_state(if on {
                lifecycle::ACTIVE
            } else {
                lifecycle::SETUP_DONE
            });
            if on && crate::exchange::wants(crate::exchange::dx_ext::OPEN_IN_SET_ACTIVE) {
                crate::exchange::open_inside();
            }
            if !on && crate::exchange::wants(crate::exchange::dx_ext::CLOSE_IN_SET_ACTIVE_OFF) {
                crate::exchange::close_inside();
            }
        }
        r
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        self.info.check(call::COMP_SET_STATE, &Info::LIVE);
        let mut bytes = [0u8; 4];
        let (n, first) = read_blob(&self.info, which::COMPONENT, state);
        bytes.copy_from_slice(&first.to_le_bytes()[..4]);
        let mut r = res(call::COMP_SET_STATE, kResultOk);
        if n >= 4 {
            self.gain
                .store(f32::from_le_bytes(bytes).to_bits(), Ordering::SeqCst);
        } else if r == kResultOk {
            r = kResultFalse;
        }
        self.info
            .rec(kind::COMP_SET_STATE, n as i64, first, f64::from(r));
        r
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        self.info.check(call::COMP_GET_STATE, &Info::LIVE);
        let bytes = blob_or(0, &self.gain_plain().to_le_bytes());
        let n = write_blob(&self.info, state, &bytes);
        let r = res(call::COMP_GET_STATE, kResultOk);
        self.info
            .rec(kind::COMP_GET_STATE, n as i64, 0, f64::from(r));
        r
    }
}

fn is_supported(arr: SpeakerArrangement) -> bool {
    arr == kMono || arr == kStereo || (arr == kEmpty && ext_on(ext::EMPTY_ARRANGEMENTS))
}

impl IAudioProcessorTrait for Comp {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        num_ins: i32,
        outputs: *mut SpeakerArrangement,
        num_outs: i32,
    ) -> tresult {
        self.info.check(
            call::SET_BUS_ARRANGEMENTS,
            &[lifecycle::INITIALIZED, lifecycle::SETUP_DONE],
        );
        let ins: &[SpeakerArrangement] = if inputs.is_null() || num_ins <= 0 {
            &[]
        } else {
            std::slice::from_raw_parts(inputs, num_ins as usize)
        };
        let outs: &[SpeakerArrangement] = if outputs.is_null() || num_outs <= 0 {
            &[]
        } else {
            std::slice::from_raw_parts(outputs, num_outs as usize)
        };
        self.info.rec(
            kind::SET_BUS_ARRANGEMENTS,
            i64::from(num_ins) | i64::from(num_outs) << 16,
            ins.first().map_or(-1, |&a| a as i64),
            outs.first().map_or(-1.0, |&a| a as f64),
        );
        let want_in = if self.is_gain() { 2 } else { 0 };
        if ins.len() != want_in
            || outs.len() != 1
            || !ins.iter().chain(outs).all(|&a| is_supported(a))
        {
            return kResultFalse;
        }
        for (i, &a) in ins.iter().enumerate() {
            self.arr[i].store(a, Ordering::SeqCst);
        }
        self.arr[SLOT_AUDIO_OUT0].store(outs[0], Ordering::SeqCst);
        res(call::SET_BUS_ARRANGEMENTS, kResultOk)
    }

    unsafe fn getBusArrangement(
        &self,
        dir: i32,
        index: i32,
        arr: *mut SpeakerArrangement,
    ) -> tresult {
        self.info.check(call::GET_BUS_ARRANGEMENT, &Info::LIVE);
        let (r, v) = match (self.slot(kAudio as i32, dir, index), arr.is_null()) {
            (Some(_), false) if ext_on(ext::REFUSE_ARRANGEMENTS) => (kResultFalse, 0),
            (Some(slot), false) => {
                let v = self.arr[slot].load(Ordering::SeqCst);
                *arr = v;
                (kResultOk, v)
            }
            _ => (kInvalidArgument, 0),
        };
        self.info.rec(
            kind::GET_BUS_ARRANGEMENT,
            i64::from(dir) | i64::from(index) << 8,
            i64::from(r),
            v as f64,
        );
        r
    }

    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        self.info
            .check(call::CAN_PROCESS_SAMPLE_SIZE, &[lifecycle::INITIALIZED]);
        let default = match size {
            0 if !fault(fault::NO_32_BIT) => kResultOk,
            1 if !fault(fault::NO_64_BIT) => kResultOk,
            _ => kResultFalse,
        };
        let r = res(call::CAN_PROCESS_SAMPLE_SIZE, default);
        self.info.rec(
            kind::CAN_PROCESS_SAMPLE_SIZE,
            i64::from(size),
            i64::from(r),
            0.0,
        );
        r
    }

    unsafe fn getLatencySamples(&self) -> u32 {
        self.info.check(
            call::GET_LATENCY,
            &[
                lifecycle::SETUP_DONE,
                lifecycle::ACTIVE,
                lifecycle::PROCESSING,
            ],
        );
        let v = LATENCY.load(Ordering::SeqCst);
        self.info.rec(kind::GET_LATENCY, 0, 0, f64::from(v));
        v
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        self.info.check(
            call::SETUP_PROCESSING,
            &[lifecycle::INITIALIZED, lifecycle::SETUP_DONE],
        );
        let (mode, size, max, rate) = match setup.as_ref() {
            Some(s) => (
                s.processMode,
                s.symbolicSampleSize,
                s.maxSamplesPerBlock,
                s.sampleRate,
            ),
            None => (-1, -1, -1, 0.0),
        };
        self.info.rec(
            kind::SETUP_PROCESSING,
            i64::from(mode) | i64::from(size) << 8,
            i64::from(max),
            rate,
        );
        if setup.is_null() {
            return kInvalidArgument;
        }
        let r = if fault(fault::BAD_SETUP_RESULT) {
            crate::state::BAD_TRESULT
        } else {
            res(call::SETUP_PROCESSING, kResultOk)
        };
        if r == kResultOk {
            self.rate.store(rate.to_bits(), Ordering::SeqCst);
            self.info.set_state(lifecycle::SETUP_DONE);
            if crate::exchange::wants(crate::exchange::dx_ext::OPEN_IN_SETUP) {
                crate::exchange::open_inside();
            }
        }
        r
    }

    unsafe fn setProcessing(&self, state: u8) -> tresult {
        self.info.check(
            call::SET_PROCESSING,
            &[lifecycle::ACTIVE, lifecycle::PROCESSING],
        );
        let r = res(call::SET_PROCESSING, kResultOk);
        self.info
            .rec(kind::SET_PROCESSING, i64::from(state), i64::from(r), 0.0);
        if r == kResultOk {
            self.info.set_state(if state != 0 {
                lifecycle::PROCESSING
            } else {
                lifecycle::ACTIVE
            });
        }
        r
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        self.process_block(data)
    }

    unsafe fn getTailSamples(&self) -> u32 {
        self.info.check(
            call::GET_TAIL,
            &[
                lifecycle::SETUP_DONE,
                lifecycle::ACTIVE,
                lifecycle::PROCESSING,
            ],
        );
        let v = TAIL.load(Ordering::SeqCst);
        self.info.rec(kind::GET_TAIL, 0, 0, f64::from(v));
        v
    }
}

impl IProcessContextRequirementsTrait for Comp {
    unsafe fn getProcessContextRequirements(&self) -> u32 {
        self.info.check(
            call::GET_PROCESS_CONTEXT_REQUIREMENTS,
            &[
                lifecycle::SETUP_DONE,
                lifecycle::ACTIVE,
                lifecycle::PROCESSING,
            ],
        );
        let time = if ext_on(ext::NO_SYSTEM_TIME) {
            0
        } else {
            kNeedSystemTime
        };
        let v = (time | kNeedTempo | kNeedTransportState) as u32;
        self.info
            .rec(kind::GET_PROCESS_CONTEXT_REQUIREMENTS, 0, 0, f64::from(v));
        v
    }
}

impl IAudioPresentationLatencyTrait for Comp {
    unsafe fn setAudioPresentationLatencySamples(
        &self,
        dir: i32,
        bus: i32,
        latency: u32,
    ) -> tresult {
        self.info.check(
            call::SET_PRESENTATION_LATENCY,
            &[lifecycle::ACTIVE, lifecycle::PROCESSING],
        );
        let r = res(call::SET_PRESENTATION_LATENCY, kResultOk);
        self.info.rec(
            kind::SET_PRESENTATION_LATENCY,
            i64::from(dir) | i64::from(bus) << 8,
            i64::from(latency),
            f64::from(r),
        );
        r
    }
}

impl IConnectionPointTrait for Comp {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        crate::conn::connect(&self.info, other)
    }
    unsafe fn disconnect(&self, other: *mut IConnectionPoint) -> tresult {
        crate::conn::disconnect(&self.info, other)
    }
    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        crate::conn::notify(&self.info, message)
    }
}

edit_controller!(Comp);

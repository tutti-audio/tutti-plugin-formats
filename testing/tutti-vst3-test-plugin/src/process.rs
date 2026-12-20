//! `IAudioProcessor::process`: record everything the host sent, then render.
//!
//! Nothing in this module allocates or waits when `ext::QUIET` is set: records go through `push_rt` and the
//! texts of events are not recorded.

use std::f64::consts::TAU;
use std::sync::atomic::Ordering;

use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::{
    kChordEvent, kDataEvent, kLegacyMIDICCOutEvent, kNoteExpressionIntValueEvent,
    kNoteExpressionTextEvent, kNoteExpressionValueEvent, kNoteOffEvent, kNoteOnEvent,
    kPolyPressureEvent, kScaleEvent,
};
use tutti_vst3_sys::Steinberg::Vst::{
    AudioBusBuffers, ChordEvent, DataEvent, Event, IEventListTrait, IParamValueQueueTrait,
    IParameterChangesTrait, NoteExpressionTextEvent, NoteOnEvent, ProcessData,
};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kResultOk, tresult};

use crate::component::Comp;
use crate::controller::param;
use crate::record::{kind, lifecycle, push_rt, push_text};
use crate::state::{call, ext, ext_on, fault, next_seq, res};

/// A sample type of the two the plugin renders.
trait Smp: Copy {
    fn get(self) -> f64;
    fn make(v: f64) -> Self;
}

impl Smp for f32 {
    fn get(self) -> f64 {
        f64::from(self)
    }
    fn make(v: f64) -> Self {
        v as f32
    }
}

impl Smp for f64 {
    fn get(self) -> f64 {
        self
    }
    fn make(v: f64) -> Self {
        v
    }
}

const MAX_CHANNELS: usize = 16;
const MAX_POINTS: usize = 64;

fn pack3(channel: i16, pitch: i16, note_id: i32) -> i64 {
    i64::from(channel as u16) | i64::from(pitch as u16) << 16 | i64::from(note_id as u32) << 32
}

/// The channel pointer `ch` of a bus, or null.
unsafe fn chan<T>(b: &AudioBusBuffers, ch: usize, is64: bool) -> *mut T {
    if ch as i32 >= b.numChannels {
        return std::ptr::null_mut();
    }
    let base = if is64 {
        b.__field0.channelBuffers64 as *mut *mut T
    } else {
        b.__field0.channelBuffers32 as *mut *mut T
    };
    if base.is_null() {
        std::ptr::null_mut()
    } else {
        *base.add(ch)
    }
}

unsafe fn all_channels_ok(b: &AudioBusBuffers, is64: bool) -> bool {
    let base = if is64 {
        b.__field0.channelBuffers64 as *mut *mut u8
    } else {
        b.__field0.channelBuffers32 as *mut *mut u8
    };
    if b.numChannels <= 0 {
        return true;
    }
    if base.is_null() {
        return false;
    }
    (0..b.numChannels.min(64) as usize).all(|c| !(*base.add(c)).is_null())
}

fn silence_all(channels: i32) -> u64 {
    if channels >= 64 {
        u64::MAX
    } else {
        (1u64 << channels.max(0)) - 1
    }
}

unsafe fn record_event(e: &Event, quiet: bool) {
    let ty = u32::from(e.r#type);
    let mut c = 0i64;
    let mut y = 0.0;
    let (mut pa, mut pb, mut pc, mut px) = (0i64, 0i64, 0i64, 0.0);
    let mut text: Option<(*const u16, usize)> = None;
    if ty == kNoteOnEvent as u32 {
        let n = e.__field0.noteOn;
        c = pack3(n.channel, n.pitch, n.noteId);
        y = f64::from(n.velocity);
        pa = i64::from(n.length);
        px = f64::from(n.tuning);
    } else if ty == kNoteOffEvent as u32 {
        let n = e.__field0.noteOff;
        c = pack3(n.channel, n.pitch, n.noteId);
        y = f64::from(n.velocity);
        px = f64::from(n.tuning);
    } else if ty == kDataEvent as u32 {
        let d = e.__field0.data;
        c = i64::from(d.size);
        pa = i64::from(d.r#type);
        pb = if d.size > 0 && !d.bytes.is_null() {
            i64::from(*d.bytes)
        } else {
            -1
        };
        pc = i64::from(!d.bytes.is_null());
    } else if ty == kPolyPressureEvent as u32 {
        let n = e.__field0.polyPressure;
        c = pack3(n.channel, n.pitch, n.noteId);
        y = f64::from(n.pressure);
    } else if ty == kNoteExpressionValueEvent as u32 {
        let n = e.__field0.noteExpressionValue;
        c = i64::from(n.typeId) | i64::from(n.noteId as u32) << 32;
        y = n.value;
    } else if ty == kNoteExpressionTextEvent as u32 {
        let n = e.__field0.noteExpressionText;
        c = i64::from(n.typeId) | i64::from(n.noteId as u32) << 32;
        pa = i64::from(n.textLen);
        pc = i64::from(!n.text.is_null());
        text = Some((n.text, n.textLen as usize));
    } else if ty == kChordEvent as u32 {
        let n = e.__field0.chord;
        c = i64::from(n.root as u16)
            | i64::from(n.bassNote as u16) << 16
            | i64::from(n.mask as u16) << 32;
        pa = i64::from(n.textLen);
        pc = i64::from(!n.text.is_null());
        text = Some((n.text, n.textLen as usize));
    } else if ty == kScaleEvent as u32 {
        let n = e.__field0.scale;
        c = i64::from(n.root as u16) | i64::from(n.mask as u16) << 16;
        pa = i64::from(n.textLen);
        pc = i64::from(!n.text.is_null());
        text = Some((n.text, n.textLen as usize));
    } else if ty == kNoteExpressionIntValueEvent as u32 {
        let n = e.__field0.noteExpressionIntValue;
        c = i64::from(n.typeId) | i64::from(n.noteId as u32) << 32;
        pa = n.value as i64;
    } else if ty == kLegacyMIDICCOutEvent as u32 {
        let n = e.__field0.midiCCOut;
        c = i64::from(n.controlNumber)
            | i64::from(n.channel as u8) << 8
            | i64::from(n.value as u8) << 16
            | i64::from(n.value2 as u8) << 24;
    }
    push_rt(
        kind::PROCESS_EVENT,
        i64::from(e.r#type) | i64::from(e.flags) << 16 | i64::from(e.busIndex) << 32,
        i64::from(e.sampleOffset),
        c,
        e.ppqPosition,
        y,
    );
    push_rt(kind::PROCESS_EVENT_PAYLOAD, pa, pb, pc, px, 0.0);
    if let (Some((p, n)), false) = (text, quiet)
        && !p.is_null()
        && n <= 256
    {
        push_text(kind::PROCESS_EVENT, std::slice::from_raw_parts(p, n));
    }
}

fn bad_note_on(bus: i32, offset: i32, channel: i16) -> Event {
    // SAFETY: `Event` is plain integers, floats and pointers: all-zero is a valid value.
    let mut e: Event = unsafe { std::mem::zeroed() };
    e.busIndex = bus;
    e.sampleOffset = offset;
    e.r#type = kNoteOnEvent as u16;
    e.__field0.noteOn = NoteOnEvent {
        channel,
        pitch: 60,
        tuning: 0.0,
        velocity: 0.8,
        length: 0,
        noteId: -1,
    };
    e
}

impl Comp {
    /// `process`: record, render, answer.
    pub(crate) unsafe fn process_block(
        &self,
        data: *mut tutti_vst3_sys::Steinberg::Vst::ProcessData,
    ) -> tresult {
        let Some(d) = data.as_ref() else {
            return kInvalidArgument;
        };
        let quiet = ext_on(ext::QUIET);
        let seq = next_seq();
        let state = self.info.state();
        if state != lifecycle::PROCESSING {
            push_rt(
                kind::ILLEGAL,
                i64::from(call::PROCESS),
                i64::from(state),
                i64::from(self.info.id),
                seq,
                0.0,
            );
        }
        let flags = i64::from(!d.processContext.is_null())
            | i64::from(!d.inputParameterChanges.is_null()) << 1
            | i64::from(!d.outputParameterChanges.is_null()) << 2
            | i64::from(!d.inputEvents.is_null()) << 3
            | i64::from(!d.outputEvents.is_null()) << 4
            | i64::from(!d.inputs.is_null()) << 5
            | i64::from(!d.outputs.is_null()) << 6;
        push_rt(
            kind::PROCESS,
            i64::from(d.numSamples),
            i64::from(d.processMode) | i64::from(d.symbolicSampleSize) << 8,
            i64::from(d.numInputs & 0xFF) | i64::from(d.numOutputs & 0xFF) << 8 | flags << 16,
            seq,
            0.0,
        );
        let is64 = d.symbolicSampleSize == 1;
        for (dir, n, buses) in [(0i64, d.numInputs, d.inputs), (1, d.numOutputs, d.outputs)] {
            if buses.is_null() {
                continue;
            }
            for i in 0..n.clamp(0, 16) as usize {
                let b = &*buses.add(i);
                push_rt(
                    kind::PROCESS_BUS,
                    dir | (i as i64) << 8,
                    i64::from(b.numChannels) | i64::from(all_channels_ok(b, is64)) << 16,
                    b.silenceFlags as i64,
                    seq,
                    0.0,
                );
            }
        }
        if let Some(c) = d.processContext.as_ref() {
            push_rt(
                kind::PROCESS_CONTEXT,
                i64::from(c.state),
                c.systemTime,
                c.projectTimeSamples,
                c.sampleRate,
                c.tempo,
            );
            push_rt(
                kind::PROCESS_CONTEXT2,
                c.continousTimeSamples,
                i64::from(c.timeSigNumerator),
                i64::from(c.timeSigDenominator),
                c.projectTimeMusic,
                c.barPositionMusic,
            );
        }
        // Input events.
        let in_events = ComRef::from_raw(d.inputEvents);
        let event_count = in_events.map_or(-1, |l| l.getEventCount());
        push_rt(
            kind::PROCESS_EVENT_COUNT,
            i64::from(event_count),
            0,
            0,
            0.0,
            0.0,
        );
        if let Some(l) = in_events {
            for i in 0..event_count.clamp(0, 4096) {
                let mut e: Event = std::mem::zeroed();
                if l.getEvent(i, &mut e) == kResultOk {
                    record_event(&e, quiet);
                }
            }
        }
        // Input parameter queues, kept for the gain curve.
        let mut curve = [(0i32, 0.0f64); MAX_POINTS];
        let mut curve_len = 0;
        let in_changes = ComRef::from_raw(d.inputParameterChanges);
        let queue_count = in_changes.map_or(-1, |c| c.getParameterCount());
        push_rt(
            kind::PROCESS_PARAM_COUNT,
            i64::from(queue_count),
            0,
            0,
            0.0,
            0.0,
        );
        if let Some(c) = in_changes {
            for qi in 0..queue_count.clamp(0, 64) {
                let Some(q) = ComRef::from_raw(c.getParameterData(qi)) else {
                    continue;
                };
                let id = q.getParameterId();
                let n = q.getPointCount();
                push_rt(
                    kind::PROCESS_PARAM_QUEUE,
                    i64::from(id),
                    i64::from(n),
                    i64::from(qi),
                    0.0,
                    0.0,
                );
                for pi in 0..n.clamp(0, 256) {
                    let (mut offset, mut value) = (0i32, 0.0f64);
                    if q.getPoint(pi, &mut offset, &mut value) != kResultOk {
                        continue;
                    }
                    push_rt(
                        kind::PROCESS_PARAM_POINT,
                        i64::from(id),
                        i64::from(offset),
                        i64::from(pi),
                        value,
                        0.0,
                    );
                    if id == param::GAIN && curve_len < MAX_POINTS {
                        curve[curve_len] = (offset, value);
                        curve_len += 1;
                    }
                }
            }
        }
        if ext_on(ext::RETAIN) {
            crate::retain::keep(d);
        }

        // SAFETY: the audio thread, inside `process`.
        unsafe { crate::exchange::on_process() };
        let n = d.numSamples.max(0) as usize;
        let peak = if is64 {
            self.render::<f64>(d, n, &curve[..curve_len])
        } else {
            self.render::<f32>(d, n, &curve[..curve_len])
        };
        self.write_out_events(d);
        self.write_out_params(d, peak);
        if fault(fault::QUERY_IN_PROCESS) {
            crate::retain::query_release_now(d);
        }
        if fault(fault::OVER_RELEASE_IN_PROCESS) {
            crate::retain::over_release_now(d);
        }
        if ext_on(ext::PROCESS_HOST_CALL) {
            // SAFETY: the host call needs no output record.
            unsafe {
                crate::host_calls::host_call(
                    crate::host_call::REQUEST_OPEN_EDITOR,
                    0,
                    0.0,
                    std::ptr::null_mut(),
                );
            }
        }
        let r = res(call::PROCESS, kResultOk);
        push_rt(kind::PROCESS_DONE, i64::from(r), 0, 0, seq, 0.0);
        r
    }

    /// Renders the block; the peak of the main output.
    unsafe fn render<T: Smp>(&self, d: &ProcessData, n: usize, curve: &[(i32, f64)]) -> f64 {
        let is64 = d.symbolicSampleSize == 1;
        let out = if d.numOutputs >= 1 && !d.outputs.is_null() {
            &mut *d.outputs
        } else {
            return 0.0;
        };
        let out_ch = out.numChannels.clamp(0, MAX_CHANNELS as i32) as usize;
        let mut ptrs = [std::ptr::null_mut::<T>(); MAX_CHANNELS];
        for (c, p) in ptrs.iter_mut().enumerate().take(out_ch) {
            *p = chan::<T>(out, c, is64);
        }
        let mut peak = 0.0f64;
        let mut silent_out = true;
        if self.info.role == crate::record::role::GAIN {
            let main = if d.numInputs >= 1 && !d.inputs.is_null() {
                Some(&*d.inputs)
            } else {
                None
            };
            let aux =
                if d.numInputs >= 2 && !d.inputs.is_null() && self.active[1].load(Ordering::SeqCst)
                {
                    Some(&*d.inputs.add(1))
                } else {
                    None
                };
            let start = f64::from(self.gain_plain());
            let mut final_gain = start;
            if let Some(&(_, v)) = curve.last() {
                final_gain = v * 2.0;
            }
            let main_silent = main.is_none_or(|b| {
                b.silenceFlags & silence_all(b.numChannels) == silence_all(b.numChannels)
            });
            let aux_silent = aux.is_none_or(|b| {
                b.silenceFlags & silence_all(b.numChannels) == silence_all(b.numChannels)
                    || b.numChannels <= 0
            });
            silent_out = main_silent && aux_silent;
            for (c, &op) in ptrs.iter().enumerate().take(out_ch) {
                if op.is_null() {
                    continue;
                }
                let ip = main.map_or(std::ptr::null_mut(), |b| chan::<T>(b, c, is64));
                let ap = aux.map_or(std::ptr::null_mut(), |b| {
                    let last = (b.numChannels.max(1) as usize - 1).min(c);
                    chan::<T>(b, last, is64)
                });
                let mut g = start;
                let mut pi = 0;
                for s in 0..n {
                    while pi < curve.len() && curve[pi].0 as i64 <= s as i64 {
                        g = curve[pi].1 * 2.0;
                        pi += 1;
                    }
                    let mut v = if ip.is_null() {
                        0.0
                    } else {
                        (*ip.add(s)).get() * g
                    };
                    if !ap.is_null() {
                        v += (*ap.add(s)).get();
                    }
                    *op.add(s) = T::make(v);
                    peak = peak.max(v.abs());
                }
            }
            self.gain
                .store((final_gain as f32).to_bits(), Ordering::SeqCst);
        } else {
            silent_out = self.render_synth::<T>(d, n, &ptrs[..out_ch], &mut peak) && silent_out;
        }
        out.silenceFlags = if silent_out {
            silence_all(out.numChannels)
        } else {
            0
        };
        peak
    }

    /// The instrument: events at their offsets, a sine for the held note. True if the block was silent.
    unsafe fn render_synth<T: Smp>(
        &self,
        d: &ProcessData,
        n: usize,
        ptrs: &[*mut T],
        peak: &mut f64,
    ) -> bool {
        let rate = f64::from_bits(self.rate.load(Ordering::SeqCst));
        let gain = f64::from(self.gain_plain());
        let v = &self.voice;
        let mut silent = true;
        let mut pos = 0usize;
        let events = ComRef::from_raw(d.inputEvents);
        let count = events.map_or(0, |l| l.getEventCount().clamp(0, 4096));
        let mut fill = |from: usize, to: usize, silent: &mut bool| {
            let on = v.on.load(Ordering::SeqCst);
            let freq = f64::from_bits(v.freq.load(Ordering::SeqCst));
            let amp = f64::from(f32::from_bits(v.amp.load(Ordering::SeqCst)));
            let mut phase = f64::from_bits(v.phase.load(Ordering::SeqCst));
            for s in from..to {
                let sample = if on {
                    (phase * TAU).sin() * amp * gain
                } else {
                    0.0
                };
                if on {
                    phase = (phase + freq / rate).fract();
                    *silent = false;
                }
                *peak = peak.max(sample.abs());
                for &p in ptrs {
                    if !p.is_null() {
                        *p.add(s) = T::make(sample);
                    }
                }
            }
            v.phase.store(phase.to_bits(), Ordering::SeqCst);
        };
        for i in 0..count {
            let mut e: Event = std::mem::zeroed();
            if events.is_none_or(|l| l.getEvent(i, &mut e) != kResultOk) {
                continue;
            }
            let at = (e.sampleOffset.max(0) as usize).min(n).max(pos);
            fill(pos, at, &mut silent);
            pos = at;
            let ty = u32::from(e.r#type);
            if ty == kNoteOnEvent as u32 {
                let on = e.__field0.noteOn;
                let freq = 440.0
                    * 2f64.powf((f64::from(on.pitch) - 69.0 + f64::from(on.tuning) / 100.0) / 12.0);
                v.freq.store(freq.to_bits(), Ordering::SeqCst);
                v.amp.store(on.velocity.to_bits(), Ordering::SeqCst);
                v.pitch.store(i32::from(on.pitch), Ordering::SeqCst);
                v.note_id.store(on.noteId, Ordering::SeqCst);
                v.on.store(true, Ordering::SeqCst);
            } else if ty == kNoteOffEvent as u32 {
                let off = e.__field0.noteOff;
                if i32::from(off.pitch) == v.pitch.load(Ordering::SeqCst)
                    || (off.noteId >= 0 && off.noteId == v.note_id.load(Ordering::SeqCst))
                {
                    v.on.store(false, Ordering::SeqCst);
                }
            }
        }
        fill(pos, n, &mut silent);
        silent
    }

    /// Copies each input event to the output list, and adds the faulty ones.
    unsafe fn write_out_events(&self, d: &ProcessData) {
        let Some(out) = ComRef::from_raw(d.outputEvents) else {
            return;
        };
        let send = |mut e: Event| {
            let r = out.addEvent(&mut e);
            push_rt(
                kind::PROCESS_OUT_EVENT,
                i64::from(r),
                i64::from(e.r#type),
                i64::from(e.busIndex),
                f64::from(e.sampleOffset),
                0.0,
            );
        };
        if let Some(l) = ComRef::from_raw(d.inputEvents) {
            for i in 0..l.getEventCount().clamp(0, 4096) {
                let mut e: Event = std::mem::zeroed();
                if l.getEvent(i, &mut e) == kResultOk {
                    e.busIndex = 0;
                    send(e);
                }
            }
        }
        if fault(fault::OUT_EVENT_BAD_FIELDS) {
            let mut e: Event = std::mem::zeroed();
            e.r#type = kChordEvent as u16;
            e.__field0.chord = ChordEvent {
                root: 200,
                bassNote: 0,
                mask: 0,
                textLen: 0,
                text: std::ptr::null(),
            };
            send(e);
            let mut e: Event = std::mem::zeroed();
            e.r#type = kNoteExpressionValueEvent as u16;
            e.__field0.noteExpressionValue =
                tutti_vst3_sys::Steinberg::Vst::NoteExpressionValueEvent {
                    typeId: u32::MAX,
                    noteId: -1,
                    value: 0.5,
                };
            send(e);
            let mut e = bad_note_on(0, 0, 0);
            e.__field0.noteOn.tuning = f32::NAN;
            send(e);
            send(bad_note_on(0, 0, 0));
        }
        if fault(fault::OUT_EVENT_PPQ_BACKWARDS) {
            let mut e = bad_note_on(0, 0, 0);
            e.ppqPosition = 10.0;
            send(e);
            e.ppqPosition = 1.0;
            send(e);
        }
        if fault(fault::OUT_EVENT_BAD_BUS) {
            send(bad_note_on(7, 0, 0));
        }
        if fault(fault::OUT_EVENT_BAD_OFFSET) {
            send(bad_note_on(0, d.numSamples + 5, 0));
        }
        if fault(fault::OUT_EVENT_BAD_CHANNEL) {
            send(bad_note_on(0, 0, 99));
        }
        if fault(fault::OUT_EVENT_SYSEX_NULL) {
            let mut e: Event = std::mem::zeroed();
            e.r#type = kDataEvent as u16;
            e.__field0.data = DataEvent {
                size: 4,
                r#type: 0,
                bytes: std::ptr::null(),
            };
            send(e);
        }
        if fault(fault::OUT_EVENT_TEXT_NULL) {
            let mut e: Event = std::mem::zeroed();
            e.r#type = kChordEvent as u16;
            e.__field0.chord = ChordEvent {
                root: 0,
                bassNote: 0,
                mask: 0,
                textLen: 3,
                text: std::ptr::null(),
            };
            send(e);
            let mut e: Event = std::mem::zeroed();
            e.r#type = kNoteExpressionTextEvent as u16;
            e.__field0.noteExpressionText = NoteExpressionTextEvent {
                typeId: 0,
                noteId: -1,
                textLen: 3,
                text: std::ptr::null(),
            };
            send(e);
        }
    }

    /// Writes the meter: the block peak at offset 0, and the faulty points.
    unsafe fn write_out_params(&self, d: &ProcessData, peak: f64) {
        let Some(out) = ComRef::from_raw(d.outputParameterChanges) else {
            return;
        };
        let add = |value: f64, offset: i32| {
            let id = param::METER;
            let mut index = 0i32;
            let q = ComRef::from_raw(out.addParameterData(&id, &mut index));
            let r = q.map_or(-1, |q| q.addPoint(offset, value, &mut index));
            push_rt(
                kind::PROCESS_OUT_PARAM,
                i64::from(q.is_some()),
                i64::from(r),
                i64::from(id),
                value,
                f64::from(offset),
            );
        };
        add(peak.min(1.0), 0);
        if fault(fault::OUT_PARAM_TOO_BIG) {
            add(1.5, 0);
        }
        if fault(fault::OUT_PARAM_NAN) {
            add(f64::NAN, 0);
        }
        if fault(fault::OUT_PARAM_BAD_OFFSET) {
            add(0.5, d.numSamples + 5);
        }
    }
}

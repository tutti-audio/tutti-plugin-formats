//! The blocks a unit calls while it renders: for its input, for the host's transport, and with the
//! MIDI it sends.

use std::cell::Cell;
use std::ffi::c_double;
use std::mem::size_of;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use block2::{DynBlock, RcBlock};
use objc2::runtime::Bool;
use objc2::{msg_send, rc::Retained};
use objc2_audio_toolbox::{
    AUAudioUnit, AUAudioUnitStatus, AUEventSampleTimeImmediate, AUHostTransportStateFlags,
    AudioUnitRenderActionFlags, kAudioUnitErr_CannotDoInCurrentContext,
    kAudioUnitErr_InvalidElement, kAudioUnitErr_MIDIOutputBufferFull,
    kAudioUnitErr_TooManyFramesToProcess,
};
use objc2_core_audio_types::{AudioBufferList, AudioTimeStamp, AudioTimeStampFlags};
use objc2_core_midi::{MIDIEventList, MIDIEventPacket, MIDIProtocolID};
use objc2_foundation::ns_string;
use tutti_buffers::{ChannelCount, MaxBlock, Planes};
use tutti_events::Timed;
use tutti_rt_main_thread::current_thread_id;
use tutti_ump::{MessageType, Ump};
use tutti_units::{Losses, Samples};

use crate::buffer_list::buffers;
use crate::events::{MidiEvent, OutEvents};
use crate::plugin::set_number;
use crate::transport::{MusicalContext, TransportFlags, TransportState};

pub(crate) type PullInput = dyn Fn(
    NonNull<AudioUnitRenderActionFlags>,
    NonNull<AudioTimeStamp>,
    u32,
    isize,
    NonNull<AudioBufferList>,
) -> AUAudioUnitStatus;

/// `AUMIDIEventListBlock`: sample time, cable, events.
pub(crate) type MidiEventListBlock = dyn Fn(i64, u8, NonNull<MIDIEventList>) -> i32;

/// `AUHostMusicalContextBlock`: tempo, time signature's top and bottom, beat, samples to the next
/// beat, downbeat.
type GetMusicalContext = dyn Fn(
    *mut c_double,
    *mut c_double,
    *mut isize,
    *mut c_double,
    *mut isize,
    *mut c_double,
) -> Bool;

/// `AUHostTransportStateBlock`: flags, sample position, cycle start and end.
type GetTransportState =
    dyn Fn(*mut AUHostTransportStateFlags, *mut c_double, *mut c_double, *mut c_double) -> Bool;

/// How far past `AUEventSampleTimeImmediate` a time may be and still be relative to the block
/// (Apple's limit).
const IMMEDIATE_SPAN: i64 = 4096;

/// What the unit may ask of the block being rendered.
#[derive(Clone, Copy)]
pub(crate) struct Current {
    /// One per input bus.
    pub(crate) inputs: *const [Planes<'static, f32>],
    pub(crate) frames: u32,
    pub(crate) sample_time: i64,
    pub(crate) musical_context: Option<MusicalContext>,
    pub(crate) transport_state: Option<TransportState>,
    /// Null when the host takes no events.
    pub(crate) out_events: *mut OutEvents,
}

impl Current {
    /// The frame of the block that a pull of `frames` at `time` starts with: a unit may pull a
    /// block in parts. One that gives no time in the block means its start.
    fn start_of(&self, time: &AudioTimeStamp, frames: u32) -> usize {
        if !time.mFlags.contains(AudioTimeStampFlags::SampleTimeValid) {
            return 0;
        }
        let start = time.mSampleTime - self.sample_time as f64;
        if (0.0..=f64::from(self.frames - frames)).contains(&start) {
            start as usize
        } else {
            0
        }
    }
}

/// What the blocks read, shared by all of them.
pub(crate) struct HostBlocks {
    /// The thread that is rendering, or 0. A call on any other thread is answered as one outside a
    /// render.
    rendering: AtomicUsize,
    /// The last block rendered. Touched only by the thread in `rendering`, so its pointers are
    /// valid when read.
    current: Cell<Option<Current>>,
    /// The transport changed in a block since the unit last asked. Touched as `current` is.
    transport_changed: Cell<bool>,
    /// For each input bus, a plane per channel of the most frames a block has: what the unit gets
    /// when it brings no buffers of its own. It may write there, so the caller's inputs are never
    /// handed out.
    scratch: Box<[Box<[Cell<f32>]>]>,
    max_frames: usize,
}

// SAFETY: the cells are touched only by the thread whose id is in `rendering`. `render` puts it there for the length
// of its call, which one thread at a time makes: it has the `Rendering` borrowed mutably. That borrow passes between
// threads through a lock, which orders their accesses.
unsafe impl Sync for HostBlocks {}

// SAFETY: as above; the pointers in `current` are only there during a render.
unsafe impl Send for HostBlocks {}

impl HostBlocks {
    pub(crate) fn new(input_channels: &[ChannelCount], max_frames: MaxBlock) -> Self {
        Self {
            rendering: AtomicUsize::new(0),
            current: Cell::new(None),
            transport_changed: Cell::new(false),
            scratch: input_channels
                .iter()
                .map(|channels| {
                    vec![Cell::new(0.0); channels.interleaved_len(max_frames.samples())]
                        .into_boxed_slice()
                })
                .collect(),
            max_frames: max_frames.get(),
        }
    }

    /// Lets the unit's calls on this thread see `current` while `render` runs.
    ///
    /// # Safety
    ///
    /// The pointers in `current` are valid for the length of the call, `out_events` is borrowed
    /// mutably for it, and no other thread is in this function.
    pub(crate) unsafe fn during<R>(&self, current: Current, render: impl FnOnce() -> R) -> R {
        self.rendering
            .store(current_thread_id().get(), Ordering::Relaxed);
        let changed = |state: TransportState| state.flags.contains(TransportFlags::CHANGED);
        if current.transport_state.is_some_and(changed) {
            self.transport_changed.set(true);
        }
        self.current.set(Some(current));
        let result = render();
        self.rendering.store(0, Ordering::Relaxed);
        result
    }

    fn current(&self) -> Option<Current> {
        (self.rendering.load(Ordering::Relaxed) == current_thread_id().get())
            .then(|| self.current.get())
            .flatten()
    }

    /// The block through which the unit pulls its input.
    pub(crate) fn pull_block(self: &Arc<Self>) -> RcBlock<PullInput> {
        let this = Arc::clone(self);
        RcBlock::new(
            move |flags: NonNull<AudioUnitRenderActionFlags>,
                  time: NonNull<AudioTimeStamp>,
                  frames,
                  bus,
                  list| {
                // SAFETY: the unit passes flags, a time and a list that live for the call.
                unsafe { this.pull(flags, time.as_ref(), frames, bus, list) }
            },
        )
    }

    /// Gives the unit the blocks it keeps: for the transport, and for the MIDI it sends.
    pub(crate) fn install(self: &Arc<Self>, unit: &Retained<AUAudioUnit>) {
        let this = Arc::clone(self);
        let context: RcBlock<GetMusicalContext> = RcBlock::new(
            move |tempo, numerator, denominator, beat, to_next, downbeat| {
                let Some(context) = this.current().and_then(|current| current.musical_context)
                else {
                    return Bool::NO;
                };
                let signature = context.time_signature;
                // SAFETY: each pointer is null or the unit's place for one number.
                unsafe {
                    put(tempo, context.tempo.get());
                    put(numerator, f64::from(signature.beats_per_bar().get()));
                    put(denominator, signature.note_value().get() as isize);
                    put(beat, context.beat_position.get());
                    put(to_next, context.samples_to_next_beat.get() as isize);
                    put(downbeat, context.measure_downbeat.get());
                }
                Bool::YES
            },
        );
        let this = Arc::clone(self);
        let transport: RcBlock<GetTransportState> =
            RcBlock::new(move |flags, position, cycle_start, cycle_end| {
                let Some(state) = this.current().and_then(|current| current.transport_state) else {
                    return Bool::NO;
                };
                let (start, end) = state
                    .cycle
                    .map_or((0.0, 0.0), |cycle| (cycle.start().get(), cycle.end().get()));
                let mut given = state.flags;
                if this.transport_changed.take() {
                    given |= TransportFlags::CHANGED;
                }
                // SAFETY: as above.
                unsafe {
                    put(flags, AUHostTransportStateFlags(given.bits()));
                    put(position, state.sample_position as f64);
                    put(cycle_start, start);
                    put(cycle_end, end);
                }
                Bool::YES
            });
        let this = Arc::clone(self);
        let midi_output: RcBlock<MidiEventListBlock> = RcBlock::new(move |time, cable, list| {
            // SAFETY: the unit passes a list that lives for the call.
            unsafe { this.receive(time, cable, list) }
        });
        // SAFETY: property writes on the main thread, before the resources are allocated and in the order the header
        // gives. Each block is copied, may be called on any thread, and has the type its property states; the
        // toolbox crate leaves the last one out.
        unsafe {
            unit.setMusicalContextBlock(RcBlock::as_ptr(&context));
            unit.setTransportStateBlock(RcBlock::as_ptr(&transport));
            set_number(
                unit,
                ns_string!("hostMIDIProtocol"),
                MIDIProtocolID::Protocol_2_0.0,
            );
            let block: *mut DynBlock<MidiEventListBlock> = RcBlock::as_ptr(&midi_output);
            let _: () = msg_send![&**unit, setMIDIOutputEventListBlock: block];
        }
    }

    /// Answers a pull of `frames` from input `bus`.
    ///
    /// # Safety
    ///
    /// `flags` is live, and `list` is a buffer list whose non-null buffers hold their byte size.
    unsafe fn pull(
        &self,
        flags: NonNull<AudioUnitRenderActionFlags>,
        time: &AudioTimeStamp,
        frames: u32,
        bus: isize,
        list: NonNull<AudioBufferList>,
    ) -> AUAudioUnitStatus {
        let Some(current) = self.current() else {
            return kAudioUnitErr_CannotDoInCurrentContext;
        };
        let Some((bus, scratch)) = usize::try_from(bus)
            .ok()
            .and_then(|bus| Some((bus, self.scratch.get(bus)?)))
        else {
            return kAudioUnitErr_InvalidElement;
        };
        let count = frames as usize;
        if frames > current.frames {
            return kAudioUnitErr_TooManyFramesToProcess;
        }
        let start = current.start_of(time, frames);
        // SAFETY: the inputs are valid for the render call, which this one is inside.
        let planes = unsafe { &*current.inputs }
            .get(bus)
            .filter(|planes| planes.channels() != ChannelCount::EMPTY);
        // SAFETY: the caller's: the list counts its buffers.
        let channels = unsafe { (*list.as_ptr()).mNumberBuffers } as usize;
        for channel in 0..channels {
            // SAFETY: `channel` is below the list's count.
            let buffer = unsafe { &mut *buffers(list).add(channel) };
            let len = count * size_of::<f32>();
            if buffer.mData.is_null() {
                let Some(own) = scratch.chunks_exact(self.max_frames).nth(channel) else {
                    return kAudioUnitErr_InvalidElement;
                };
                buffer.mData = own.as_ptr().cast_mut().cast();
            } else if (buffer.mDataByteSize as usize) < len {
                return kAudioUnitErr_TooManyFramesToProcess;
            }
            buffer.mNumberChannels = 1;
            buffer.mDataByteSize = len as u32;
            let to = buffer.mData.cast::<f32>();
            match planes.and_then(|planes| planes.get_plane(channel)) {
                // SAFETY: `to` has room for `count` samples (checked above, or a scratch plane of `max_frames`),
                // and the plane holds the block's frames, no fewer than `start + count`. `copy` allows a unit that
                // pulls into the caller's own output, which may be the memory of the input.
                Some(plane) => unsafe { ptr::copy(plane.as_ptr().add(start), to, count) },
                // SAFETY: as above; all zero bits are 0.0.
                None => unsafe { ptr::write_bytes(to, 0, count) },
            }
        }
        if planes.is_none() {
            // SAFETY: the caller's.
            unsafe {
                *flags.as_ptr() |= AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence;
            }
        }
        0
    }

    /// Takes the MIDI the unit sends at `time`.
    ///
    /// # Safety
    ///
    /// `list` is an event list with as many packets as it counts, each with as many words as it counts.
    unsafe fn receive(&self, time: i64, cable: u8, list: NonNull<MIDIEventList>) -> i32 {
        let Some(current) = self.current() else {
            return kAudioUnitErr_CannotDoInCurrentContext;
        };
        // SAFETY: null, or the list borrowed for the render call, which this one is inside; no other reference to it
        // lives while the unit's code runs.
        let Some(out) = (unsafe { current.out_events.as_mut() }) else {
            return 0;
        };
        let relative = time.wrapping_sub(AUEventSampleTimeImmediate);
        let offset = if (0..IMMEDIATE_SPAN).contains(&relative) {
            relative
        } else {
            time.saturating_sub(current.sample_time)
        };
        // A time before the block has no frame in it, and `usize::MAX` is past any block's end.
        let offset = Samples::new(usize::try_from(offset).unwrap_or(usize::MAX));
        let mut kept = true;
        // SAFETY: the caller's.
        let cut_off = unsafe {
            for_each_packet(list, |packet| {
                if !out.push(Timed::new(offset, MidiEvent { cable, packet })) {
                    out.add_losses(Losses::refused(1));
                    kept = false;
                }
            })
        };
        out.add_losses(Losses::lost(cut_off));
        if kept {
            0
        } else {
            kAudioUnitErr_MIDIOutputBufferFull
        }
    }
}

/// Writes one of the numbers a unit asked for; a unit passes null for one it does not want.
///
/// # Safety
///
/// `to` is null or valid for a write.
unsafe fn put<T>(to: *mut T, value: T) {
    if !to.is_null() {
        // SAFETY: the caller's.
        unsafe { to.write(value) };
    }
}

/// The list of one packet, at no time of its own.
pub(crate) fn event_list(packet: Ump) -> MIDIEventList {
    let words = packet.words();
    let mut raw = [0; 64];
    raw[..words.len()].copy_from_slice(words);
    MIDIEventList {
        protocol: if packet.message_type() == MessageType::Midi1ChannelVoice {
            MIDIProtocolID::Protocol_1_0
        } else {
            MIDIProtocolID::Protocol_2_0
        },
        numPackets: 1,
        packet: [MIDIEventPacket {
            timeStamp: 0,
            wordCount: words.len() as u32,
            words: raw,
        }],
    }
}

/// Calls `each` with every whole message of a list, and returns how many packets ended in words
/// that are no whole message.
///
/// # Safety
///
/// `list` is an event list with as many packets as it counts, each with as many words as it counts.
unsafe fn for_each_packet(list: NonNull<MIDIEventList>, mut each: impl FnMut(Ump)) -> u64 {
    let mut cut_off = 0;
    // SAFETY: the caller's. The packets follow each other, each as long as its words, and are 4-byte aligned; they
    // are read through raw pointers, as a whole `MIDIEventPacket` may reach past the end of the list. `wordCount` may
    // be past the 64 words the type declares, and the next packet then starts after all of them
    // (`MIDIEventPacketNext`).
    unsafe {
        let count = (*list.as_ptr()).numPackets;
        let mut packet = (&raw const (*list.as_ptr()).packet).cast::<MIDIEventPacket>();
        for _ in 0..count {
            let len = (&raw const (*packet).wordCount).read_unaligned() as usize;
            let first = (&raw const (*packet).words).cast::<u32>();
            let words = std::slice::from_raw_parts(first, len);
            let mut messages = tutti_ump::packets(words);
            messages.by_ref().for_each(&mut each);
            cut_off += u64::from(!messages.remainder().is_empty());
            packet = first.add(len).cast();
        }
    }
    cut_off
}

#[cfg(test)]
mod tests {
    use tutti_ump::midi1::channel_voice::{Message, NoteNumber};
    use tutti_ump::midi1::{MidiChannel, U7};
    use tutti_ump::{Address, Message as UmpMessage};

    use super::*;

    fn note_on(key: u8) -> Ump {
        let message = Message::NoteOn {
            note: NoteNumber::new(key).unwrap(),
            velocity: U7::MAX,
        };
        UmpMessage::midi1(Address::from(MidiChannel::MIN), message).into()
    }

    /// A packet holds as many words as it counts, also past the 64 the C struct declares.
    #[test]
    fn a_packet_of_more_than_64_words_is_read_whole_and_the_next_one_after_it() {
        let long: Vec<Ump> = (0..70).map(note_on).collect();
        let last = note_on(100);
        // The list as C lays it out, in 4-byte words: the protocol and the count of packets, then each packet's time
        // (two words), its count of words, and the words.
        let mut raw = vec![1, 2];
        for messages in [&long[..], &[last]] {
            let words: Vec<u32> = messages.iter().flat_map(|m| m.words().to_vec()).collect();
            raw.extend([0, 0, words.len() as u32]);
            raw.extend(words);
        }
        // A walk that goes wrong stays inside the buffer, and fails the test.
        raw.extend([0; 128]);
        let mut read = Vec::new();
        // SAFETY: a list of two packets, each with the words it counts.
        let cut_off = unsafe {
            for_each_packet(NonNull::from(&mut raw[..]).cast(), |packet| {
                read.push(packet)
            })
        };
        assert_eq!(cut_off, 0);
        assert_eq!(read[..70], long[..]);
        assert_eq!(read[70..], [last]);
    }

    /// The first word of a two-word MIDI 2.0 Note On, and nothing after it (M2-104 section
    /// 2.1.4), at the end of one packet: the message before it is read, the packet after it too,
    /// and the cut one is counted.
    #[test]
    fn words_that_are_no_whole_message_are_counted() {
        let (first, last) = (note_on(60), note_on(62));
        let mut raw = vec![1, 2];
        for words in [&[first.words()[0], 0x4090_3C00][..], last.words()] {
            raw.extend([0, 0, words.len() as u32]);
            raw.extend(words);
        }
        raw.extend([0; 8]);
        let mut read = Vec::new();
        // SAFETY: a list of two packets, each with the words it counts.
        let cut_off = unsafe {
            for_each_packet(NonNull::from(&mut raw[..]).cast(), |packet| {
                read.push(packet)
            })
        };
        assert_eq!(cut_off, 1);
        assert_eq!(read, [first, last]);
    }
}

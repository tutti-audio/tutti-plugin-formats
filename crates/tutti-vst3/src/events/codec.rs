//! The conversion between [`Event`] and the C `Event`, and `Transport` and `ProcessContext`.

use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_units::{Beat, Bpm, Normalized, Samples, Velocity};
use tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::{
    kChordEvent, kDataEvent, kLegacyMIDICCOutEvent, kNoteExpressionIntValueEvent,
    kNoteExpressionTextEvent, kNoteExpressionValueEvent, kNoteOffEvent, kNoteOnEvent,
    kPolyPressureEvent, kScaleEvent,
};
use tutti_vst3_sys::Steinberg::Vst::ProcessContext_::StatesAndFlags_ as sf;
use tutti_vst3_sys::Steinberg::Vst::{
    ChordEvent as RawChord, DataEvent, Event as RawEvent, Event__type0, FrameRate as RawFrameRate,
    LegacyMIDICCOutEvent, NoteExpressionIntValueEvent, NoteExpressionTextEvent,
    NoteExpressionValueEvent, NoteOffEvent, NoteOnEvent, PolyPressureEvent, ProcessContext,
    ScaleEvent as RawScale,
};

use super::transport::{FrameRate, Smpte, Transport};
use super::{
    BusChannel, ChordEvent, DataKind, Event, EventBody, EventFlags, LegacyMidiCcOut,
    NoteExpression, NoteExpressionTypeId, NoteId, NoteOff, NoteOn, PolyPressure, ScaleEvent,
    Tuning, note_id_raw,
};

/// How an event does not fit the plugin-facing C layout, or the bus it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A field outside its range (a note length over `i32::MAX`, a note id in the plugin's range).
    Range,
    /// A bus the plugin does not have.
    Bus,
    /// A channel the bus does not have.
    Channel,
    /// The payload does not fit the arena.
    Arena,
}

/// The arenas of an event list: bytes and UTF-16 text, both fixed in size and never reallocated.
pub(crate) struct Arena {
    pub(crate) bytes: Box<[u8]>,
    pub(crate) text: Box<[u16]>,
    bytes_used: usize,
    text_used: usize,
}

impl Arena {
    pub(crate) fn new(raw_bytes: usize) -> Self {
        Self {
            bytes: vec![0u8; raw_bytes].into_boxed_slice(),
            text: vec![0u16; raw_bytes / 2].into_boxed_slice(),
            bytes_used: 0,
            text_used: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.bytes_used = 0;
        self.text_used = 0;
    }

    /// Copies what `other` holds into `self`, which has the same capacity or more. `false` when it
    /// does not fit; nothing is allocated.
    pub(crate) fn copy_from(&mut self, other: &Arena) -> bool {
        if other.bytes_used > self.bytes.len() || other.text_used > self.text.len() {
            return false;
        }
        self.bytes[..other.bytes_used].copy_from_slice(&other.bytes[..other.bytes_used]);
        self.text[..other.text_used].copy_from_slice(&other.text[..other.text_used]);
        self.bytes_used = other.bytes_used;
        self.text_used = other.text_used;
        true
    }

    /// Copies `src` into the byte arena; the pointer is stable until `clear`.
    pub(crate) fn push_bytes(&mut self, src: &[u8]) -> Option<(*const u8, usize)> {
        let at = self.bytes_used;
        let end = at.checked_add(src.len())?;
        if end > self.bytes.len() {
            return None;
        }
        self.bytes[at..end].copy_from_slice(src);
        self.bytes_used = end;
        Some((self.bytes[at..].as_ptr(), at))
    }

    /// Validates `units` as UTF-16 and stores them as UTF-8 in the byte arena: the offset and the
    /// length in bytes. Nothing is allocated.
    pub(crate) fn push_utf16_as_utf8(&mut self, units: &[u16]) -> Result<(usize, usize), Refusal> {
        let mut size = 0usize;
        for c in char::decode_utf16(units.iter().copied()) {
            size += c.map_err(|_| Refusal::Range)?.len_utf8();
        }
        let at = self.bytes_used;
        let end = at.checked_add(size).ok_or(Refusal::Arena)?;
        if end > self.bytes.len() {
            return Err(Refusal::Arena);
        }
        let mut to = at;
        for c in char::decode_utf16(units.iter().copied()).flatten() {
            to += c.encode_utf8(&mut self.bytes[to..end]).len();
        }
        self.bytes_used = end;
        Ok((at, size))
    }

    /// Encodes `text` as UTF-16 into the text arena.
    pub(crate) fn push_text(&mut self, text: &str) -> Option<(*const u16, u32)> {
        let at = self.text_used;
        let mut n = 0usize;
        for unit in text.encode_utf16() {
            let slot = at.checked_add(n)?;
            if slot + 1 >= self.text.len() {
                return None;
            }
            self.text[slot] = unit;
            n += 1;
        }
        let end = at + n + 1;
        if end > self.text.len() {
            return None;
        }
        self.text[end - 1] = 0;
        self.text_used = end;
        Some((self.text[at..].as_ptr(), u32::try_from(n).ok()?))
    }
}

fn pitch(note: NoteNumber) -> i16 {
    i16::from(note.get())
}

/// The C event of `event`, its payloads copied into `arena`. `bus_ok` and `channels` say what the
/// plugin has.
pub(crate) fn encode(
    event: &Event<'_>,
    sample_offset: i32,
    arena: &mut Arena,
    buses: u32,
    channels: &[u32],
) -> Result<RawEvent, Refusal> {
    if event.bus >= buses {
        return Err(Refusal::Bus);
    }
    if !event.ppq_position.get().is_finite() {
        return Err(Refusal::Range);
    }
    let channel_count = channels.get(event.bus as usize).copied().unwrap_or(0);
    let channel_ok = |c: BusChannel| u32::from(c.get()) < channel_count;
    let id = |n: Option<NoteId>| match n {
        Some(n) if n.is_plugin_range() => Err(Refusal::Range),
        n => Ok(note_id_raw(n)),
    };
    let mut raw = RawEvent {
        busIndex: i32::try_from(event.bus).map_err(|_| Refusal::Bus)?,
        sampleOffset: sample_offset,
        ppqPosition: event.ppq_position.get(),
        flags: event.flags.bits(),
        r#type: 0,
        // SAFETY: an all-zero union is a valid (if meaningless) `Event__type0`: every member is
        // plain data and a null pointer.
        __field0: unsafe { std::mem::zeroed() },
    };
    match event.body {
        EventBody::NoteOn(n) => {
            if !channel_ok(n.channel) {
                return Err(Refusal::Channel);
            }
            let length = i32::try_from(n.length.get()).map_err(|_| Refusal::Range)?;
            raw.r#type = kNoteOnEvent as u16;
            raw.__field0 = Event__type0 {
                noteOn: NoteOnEvent {
                    channel: i16::try_from(n.channel.get()).map_err(|_| Refusal::Channel)?,
                    pitch: pitch(n.pitch),
                    tuning: n.tuning.get() as f32,
                    velocity: n.velocity.get() as f32,
                    length,
                    noteId: id(n.note_id)?,
                },
            };
        }
        EventBody::NoteOff(n) => {
            if !channel_ok(n.channel) {
                return Err(Refusal::Channel);
            }
            raw.r#type = kNoteOffEvent as u16;
            raw.__field0 = Event__type0 {
                noteOff: NoteOffEvent {
                    channel: i16::try_from(n.channel.get()).map_err(|_| Refusal::Channel)?,
                    pitch: pitch(n.pitch),
                    velocity: n.velocity.get() as f32,
                    noteId: id(n.note_id)?,
                    tuning: n.tuning.get() as f32,
                },
            };
        }
        EventBody::PolyPressure(n) => {
            if !channel_ok(n.channel) {
                return Err(Refusal::Channel);
            }
            raw.r#type = kPolyPressureEvent as u16;
            raw.__field0 = Event__type0 {
                polyPressure: PolyPressureEvent {
                    channel: i16::try_from(n.channel.get()).map_err(|_| Refusal::Channel)?,
                    pitch: pitch(n.pitch),
                    pressure: n.pressure.get() as f32,
                    noteId: id(n.note_id)?,
                },
            };
        }
        EventBody::Data { kind, bytes } => {
            let (ptr, _) = arena.push_bytes(bytes).ok_or(Refusal::Arena)?;
            raw.r#type = kDataEvent as u16;
            raw.__field0 = Event__type0 {
                data: DataEvent {
                    size: u32::try_from(bytes.len()).map_err(|_| Refusal::Arena)?,
                    r#type: match kind {
                        DataKind::SysEx => 0,
                        DataKind::Other(n) => n,
                    },
                    bytes: ptr,
                },
            };
        }
        EventBody::NoteExpression(e) => {
            raw.r#type = kNoteExpressionValueEvent as u16;
            raw.__field0 = Event__type0 {
                noteExpressionValue: NoteExpressionValueEvent {
                    typeId: e.type_id.get(),
                    noteId: id(e.note)?,
                    value: e.value.get(),
                },
            };
        }
        EventBody::NoteExpressionText {
            type_id,
            note,
            text,
        } => {
            let (ptr, len) = arena.push_text(text).ok_or(Refusal::Arena)?;
            raw.r#type = kNoteExpressionTextEvent as u16;
            raw.__field0 = Event__type0 {
                noteExpressionText: NoteExpressionTextEvent {
                    typeId: type_id.get(),
                    noteId: id(note)?,
                    textLen: len,
                    text: ptr,
                },
            };
        }
        EventBody::NoteExpressionInt {
            type_id,
            note,
            value,
        } => {
            raw.r#type = kNoteExpressionIntValueEvent as u16;
            raw.__field0 = Event__type0 {
                noteExpressionIntValue: NoteExpressionIntValueEvent {
                    typeId: type_id.get(),
                    noteId: id(note)?,
                    value,
                },
            };
        }
        EventBody::Chord(c) => {
            let (ptr, len) = arena.push_text(c.name).ok_or(Refusal::Arena)?;
            raw.r#type = kChordEvent as u16;
            raw.__field0 = Event__type0 {
                chord: RawChord {
                    root: pitch(c.root),
                    bassNote: pitch(c.bass),
                    mask: c.mask as i16,
                    textLen: u16::try_from(len).map_err(|_| Refusal::Arena)?,
                    text: ptr,
                },
            };
        }
        EventBody::Scale(s) => {
            let (ptr, len) = arena.push_text(s.name).ok_or(Refusal::Arena)?;
            raw.r#type = kScaleEvent as u16;
            raw.__field0 = Event__type0 {
                scale: RawScale {
                    root: pitch(s.root),
                    mask: s.mask as i16,
                    textLen: u16::try_from(len).map_err(|_| Refusal::Arena)?,
                    text: ptr,
                },
            };
        }
        EventBody::LegacyMidiCcOut(m) => {
            raw.r#type = kLegacyMIDICCOutEvent as u16;
            raw.__field0 = Event__type0 {
                midiCCOut: LegacyMIDICCOutEvent {
                    controlNumber: m.control,
                    channel: m.channel.get() as i8,
                    value: m.value.get() as i8,
                    value2: m.value2.get() as i8,
                },
            };
        }
    }
    Ok(raw)
}

/// A C event by value. Its pointer fields are null (a stored output event) or point into the
/// arena of the object that holds it (an input event): data owned alongside, never another
/// thread's.
#[derive(Clone, Copy)]
pub(crate) struct PlainEvent(pub(crate) RawEvent);

// SAFETY: see above: the pointers are followed only through the owning object, under its gate.
unsafe impl Send for PlainEvent {}

/// What a plugin's event owns beyond the C struct: its payload, copied into the arenas.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Payload {
    pub(crate) bytes: Option<(usize, usize)>,
    pub(crate) text: Option<(usize, usize)>,
}

/// Validates a plugin's event and copies its payload into `arena`: the stored event has its
/// pointers zeroed and the offsets in `Payload` say where the copies are (text is stored as UTF-8
/// in the byte arena).
///
/// Every check [`view`] relies on is made here, so a stored event always views.
///
/// # Safety
///
/// `raw`'s pointer fields are the plugin's: valid for the lengths they state (the length is checked
/// here against the arena before any read, and the pointer against null).
pub(crate) unsafe fn decode_into(
    raw: &RawEvent,
    arena: &mut Arena,
    buses: u32,
    channels: &[u32],
) -> Result<(RawEvent, Payload), Refusal> {
    if raw.busIndex < 0 || raw.busIndex as u32 >= buses || !raw.ppqPosition.is_finite() {
        return Err(Refusal::Bus);
    }
    let channel_count = channels.get(raw.busIndex as usize).copied().unwrap_or(0);
    let mut out = *raw;
    let mut payload = Payload::default();
    let ty = u32::from(raw.r#type);
    let type_id = |id: u32| {
        NoteExpressionTypeId::new(id)
            .map(|_| ())
            .ok_or(Refusal::Range)
    };
    // SAFETY: every union read below reads the member the event's `type` names.
    unsafe {
        if ty == kNoteOnEvent as u32 {
            let n = raw.__field0.noteOn;
            check_note(n.channel, n.pitch, channel_count)?;
            check_unit(n.velocity)?;
            check_finite(n.tuning)?;
            if n.length < 0 {
                return Err(Refusal::Range);
            }
        } else if ty == kNoteOffEvent as u32 {
            let n = raw.__field0.noteOff;
            check_note(n.channel, n.pitch, channel_count)?;
            check_unit(n.velocity)?;
            check_finite(n.tuning)?;
        } else if ty == kPolyPressureEvent as u32 {
            let n = raw.__field0.polyPressure;
            check_note(n.channel, n.pitch, channel_count)?;
            check_unit(n.pressure)?;
        } else if ty == kDataEvent as u32 {
            let d = raw.__field0.data;
            let size = d.size as usize;
            if size > arena.bytes.len() {
                return Err(Refusal::Arena);
            }
            if size > 0 {
                if d.bytes.is_null() {
                    return Err(Refusal::Range);
                }
                let src = std::slice::from_raw_parts(d.bytes, size);
                let (_, at) = arena.push_bytes(src).ok_or(Refusal::Arena)?;
                payload.bytes = Some((at, size));
            }
            out.__field0.data.bytes = std::ptr::null();
        } else if ty == kNoteExpressionValueEvent as u32 {
            let e = raw.__field0.noteExpressionValue;
            type_id(e.typeId)?;
            if Normalized::new(e.value).is_none() {
                return Err(Refusal::Range);
            }
        } else if ty == kNoteExpressionTextEvent as u32 {
            let t = raw.__field0.noteExpressionText;
            type_id(t.typeId)?;
            payload.text = Some(copy_text(arena, t.text, t.textLen as usize)?);
            out.__field0.noteExpressionText.text = std::ptr::null();
        } else if ty == kNoteExpressionIntValueEvent as u32 {
            type_id(raw.__field0.noteExpressionIntValue.typeId)?;
        } else if ty == kChordEvent as u32 {
            let c = raw.__field0.chord;
            check_note_number(c.root)?;
            check_note_number(c.bassNote)?;
            payload.text = Some(copy_text(arena, c.text, usize::from(c.textLen))?);
            out.__field0.chord.text = std::ptr::null();
        } else if ty == kScaleEvent as u32 {
            let s = raw.__field0.scale;
            check_note_number(s.root)?;
            payload.text = Some(copy_text(arena, s.text, usize::from(s.textLen))?);
            out.__field0.scale.text = std::ptr::null();
        } else if ty == kLegacyMIDICCOutEvent as u32 {
            let m = raw.__field0.midiCCOut;
            if legacy_channel(m.channel).is_none()
                || legacy_data(m.value).is_none()
                || legacy_data(m.value2).is_none()
            {
                return Err(Refusal::Range);
            }
        } else {
            return Err(Refusal::Range);
        }
    }
    Ok((out, payload))
}

fn legacy_channel(channel: i8) -> Option<MidiChannel> {
    u8::try_from(channel).ok().and_then(MidiChannel::new)
}

fn legacy_data(value: i8) -> Option<U7> {
    u8::try_from(value).ok().and_then(U7::new)
}

fn check_note_number(note: i16) -> Result<(), Refusal> {
    if (0..=127).contains(&note) {
        Ok(())
    } else {
        Err(Refusal::Range)
    }
}

fn check_finite(x: f32) -> Result<(), Refusal> {
    if x.is_finite() {
        Ok(())
    } else {
        Err(Refusal::Range)
    }
}

fn check_note(channel: i16, pitch: i16, channels: u32) -> Result<(), Refusal> {
    if channel < 0 || channel as u32 >= channels {
        return Err(Refusal::Channel);
    }
    check_note_number(pitch)
}

fn check_unit(x: f32) -> Result<(), Refusal> {
    if x.is_finite() && (0.0..=1.0).contains(&x) {
        Ok(())
    } else {
        Err(Refusal::Range)
    }
}

/// Reads `len` UTF-16 units from `text` (never to a terminator), validates them and stores them as
/// UTF-8 in the byte arena: the offset and the length in bytes.
///
/// # Safety
///
/// `text` is null or points to `len` readable units.
unsafe fn copy_text(
    arena: &mut Arena,
    text: *const u16,
    len: usize,
) -> Result<(usize, usize), Refusal> {
    if len == 0 {
        return Ok((0, 0));
    }
    // A text of `len` units has at most `3 * len` UTF-8 bytes; one that cannot fit the arena is refused
    // before a slice of the plugin's memory is formed.
    if len > arena.bytes.len() {
        return Err(Refusal::Arena);
    }
    if text.is_null() {
        return Err(Refusal::Range);
    }
    // SAFETY: the caller's contract; the length is bounded by the arena's.
    let units = unsafe { std::slice::from_raw_parts(text, len) };
    arena.push_utf16_as_utf8(units)
}

/// The public event of a stored one, borrowing the byte arena. `None` for an event type
/// `decode_into` does not store (it refuses those, so this does not happen).
pub(crate) fn view<'a>(raw: &RawEvent, payload: Payload, arena: &'a Arena) -> Option<Event<'a>> {
    let ty = u32::from(raw.r#type);
    let note = |id: i32| NoteId::new(id);
    let stored =
        |p: Option<(usize, usize)>| p.map_or(&arena.bytes[..0], |(at, n)| &arena.bytes[at..at + n]);
    let text = |p: Option<(usize, usize)>| std::str::from_utf8(stored(p)).ok();
    // SAFETY: every union read below reads the member the event's `type` names.
    let body = unsafe {
        if ty == kNoteOnEvent as u32 {
            let n = raw.__field0.noteOn;
            EventBody::NoteOn(NoteOn {
                channel: BusChannel::new(n.channel as u16),
                pitch: NoteNumber::new(n.pitch as u8)?,
                tuning: Tuning::new(f64::from(n.tuning))?,
                velocity: Velocity::new(f64::from(n.velocity))?,
                length: Samples::new(usize::try_from(n.length).ok()?),
                note_id: note(n.noteId),
            })
        } else if ty == kNoteOffEvent as u32 {
            let n = raw.__field0.noteOff;
            EventBody::NoteOff(NoteOff {
                channel: BusChannel::new(n.channel as u16),
                pitch: NoteNumber::new(n.pitch as u8)?,
                velocity: Velocity::new(f64::from(n.velocity))?,
                note_id: note(n.noteId),
                tuning: Tuning::new(f64::from(n.tuning))?,
            })
        } else if ty == kPolyPressureEvent as u32 {
            let n = raw.__field0.polyPressure;
            EventBody::PolyPressure(PolyPressure {
                channel: BusChannel::new(n.channel as u16),
                pitch: NoteNumber::new(n.pitch as u8)?,
                pressure: Normalized::new(f64::from(n.pressure))?,
                note_id: note(n.noteId),
            })
        } else if ty == kDataEvent as u32 {
            let d = raw.__field0.data;
            EventBody::Data {
                kind: if d.r#type == 0 {
                    DataKind::SysEx
                } else {
                    DataKind::Other(d.r#type)
                },
                bytes: stored(payload.bytes),
            }
        } else if ty == kNoteExpressionValueEvent as u32 {
            let e = raw.__field0.noteExpressionValue;
            EventBody::NoteExpression(NoteExpression {
                type_id: NoteExpressionTypeId::new(e.typeId)?,
                note: note(e.noteId),
                value: Normalized::new(e.value)?,
            })
        } else if ty == kNoteExpressionTextEvent as u32 {
            let e = raw.__field0.noteExpressionText;
            EventBody::NoteExpressionText {
                type_id: NoteExpressionTypeId::new(e.typeId)?,
                note: note(e.noteId),
                text: text(payload.text)?,
            }
        } else if ty == kNoteExpressionIntValueEvent as u32 {
            let e = raw.__field0.noteExpressionIntValue;
            EventBody::NoteExpressionInt {
                type_id: NoteExpressionTypeId::new(e.typeId)?,
                note: note(e.noteId),
                value: e.value,
            }
        } else if ty == kChordEvent as u32 {
            let c = raw.__field0.chord;
            EventBody::Chord(ChordEvent {
                root: NoteNumber::new(c.root as u8)?,
                bass: NoteNumber::new(c.bassNote as u8)?,
                mask: c.mask as u16,
                name: text(payload.text)?,
            })
        } else if ty == kScaleEvent as u32 {
            let s = raw.__field0.scale;
            EventBody::Scale(ScaleEvent {
                root: NoteNumber::new(s.root as u8)?,
                mask: s.mask as u16,
                name: text(payload.text)?,
            })
        } else if ty == kLegacyMIDICCOutEvent as u32 {
            let m = raw.__field0.midiCCOut;
            EventBody::LegacyMidiCcOut(LegacyMidiCcOut {
                control: m.controlNumber,
                channel: legacy_channel(m.channel)?,
                value: legacy_data(m.value)?,
                value2: legacy_data(m.value2)?,
            })
        } else {
            return None;
        }
    };
    Some(Event {
        bus: raw.busIndex as u32,
        ppq_position: Beat::finite(raw.ppqPosition)?,
        flags: EventFlags::from_bits_retain(raw.flags),
        body,
    })
}

/// The `ProcessContext` of `transport`.
pub(crate) fn context(
    t: &Transport,
    sample_rate: f64,
    system_time: Option<i64>,
    steady_time: Option<i64>,
) -> Option<ProcessContext> {
    let finite = |p: Option<Beat>| p.is_none_or(|b| b.get().is_finite());
    if !(finite(t.project_time_music) && finite(t.bar_position)) {
        return None;
    }
    let mut state = 0u32;
    let mut flag = |on: bool, bit: u32| {
        if on {
            state |= bit;
        }
    };
    flag(t.playing, sf::kPlaying as u32);
    flag(t.cycle_active, sf::kCycleActive as u32);
    flag(t.recording, sf::kRecording as u32);
    flag(system_time.is_some(), sf::kSystemTimeValid as u32);
    flag(steady_time.is_some(), sf::kContTimeValid as u32);
    flag(
        t.project_time_music.is_some(),
        sf::kProjectTimeMusicValid as u32,
    );
    flag(t.bar_position.is_some(), sf::kBarPositionValid as u32);
    flag(t.cycle.is_some(), sf::kCycleValid as u32);
    flag(t.tempo.is_some(), sf::kTempoValid as u32);
    flag(t.time_signature.is_some(), sf::kTimeSigValid as u32);
    flag(t.smpte.is_some(), sf::kSmpteValid as u32);
    flag(t.clock.is_some(), sf::kClockValid as u32);
    flag(t.chord.is_some(), sf::kChordValid as u32);
    let (cycle_start, cycle_end) = t
        .cycle
        .map_or((0.0, 0.0), |c| (c.start().get(), c.end().get()));
    let (num, den) = t
        .time_signature
        .map_or((4, 4), |s| (s.numerator.get(), s.denominator.get()));
    let Smpte {
        offset_subframes: subframes,
        rate,
    } = t.smpte.unwrap_or(Smpte::new(0, FrameRate::new(0)));
    let chord = t.chord.map_or(
        tutti_vst3_sys::Steinberg::Vst::Chord {
            keyNote: 0xFF,
            rootNote: 0,
            chordMask: 0,
        },
        |c| tutti_vst3_sys::Steinberg::Vst::Chord {
            keyNote: c.key_note.get(),
            rootNote: c.root_note.get(),
            chordMask: c.mask.get() as i16,
        },
    );
    Some(ProcessContext {
        state,
        sampleRate: sample_rate,
        projectTimeSamples: t.project_time_samples,
        systemTime: system_time.unwrap_or(0),
        continousTimeSamples: steady_time.unwrap_or(0),
        projectTimeMusic: t.project_time_music.map_or(0.0, Beat::get),
        barPositionMusic: t.bar_position.map_or(0.0, Beat::get),
        cycleStartMusic: cycle_start,
        cycleEndMusic: cycle_end,
        tempo: t.tempo.map_or(120.0, Bpm::get),
        timeSigNumerator: num,
        timeSigDenominator: den,
        chord,
        smpteOffsetSubframes: subframes,
        frameRate: RawFrameRate {
            framesPerSecond: rate.frames_per_second,
            flags: u32::from(rate.pull_down) | (u32::from(rate.drop_frame) << 1),
        },
        samplesToNextClock: t.clock.unwrap_or(0),
    })
}

//! Private: events between Rust's types and CLAP's C structs.

use std::collections::TryReserveError;
use std::ffi::c_void;
use std::mem::{MaybeUninit, align_of, size_of};
use std::ptr;

use clap_sys::events::{
    CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI, CLAP_EVENT_MIDI_SYSEX, CLAP_EVENT_MIDI2,
    CLAP_EVENT_NOTE_CHOKE, CLAP_EVENT_NOTE_END, CLAP_EVENT_NOTE_EXPRESSION, CLAP_EVENT_NOTE_OFF,
    CLAP_EVENT_NOTE_ON, CLAP_EVENT_PARAM_GESTURE_BEGIN, CLAP_EVENT_PARAM_GESTURE_END,
    CLAP_EVENT_PARAM_MOD, CLAP_EVENT_PARAM_VALUE, CLAP_EVENT_TRANSPORT,
    CLAP_NOTE_EXPRESSION_BRIGHTNESS, CLAP_NOTE_EXPRESSION_EXPRESSION, CLAP_NOTE_EXPRESSION_PAN,
    CLAP_NOTE_EXPRESSION_PRESSURE, CLAP_NOTE_EXPRESSION_TUNING, CLAP_NOTE_EXPRESSION_VIBRATO,
    CLAP_NOTE_EXPRESSION_VOLUME, CLAP_TRANSPORT_HAS_BEATS_TIMELINE,
    CLAP_TRANSPORT_HAS_SECONDS_TIMELINE, CLAP_TRANSPORT_HAS_TEMPO,
    CLAP_TRANSPORT_HAS_TIME_SIGNATURE, CLAP_TRANSPORT_IS_LOOP_ACTIVE, CLAP_TRANSPORT_IS_PLAYING,
    CLAP_TRANSPORT_IS_RECORDING, CLAP_TRANSPORT_IS_WITHIN_PRE_ROLL, clap_event_header,
    clap_event_midi, clap_event_midi_sysex, clap_event_midi2, clap_event_note,
    clap_event_note_expression, clap_event_param_gesture, clap_event_param_mod,
    clap_event_param_value, clap_event_transport,
};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_param::ParamId;
use tutti_units::{
    Amplitude, Beat, Bpm, Normalized, RoundFrom, Seconds, Semitones, TryRoundFrom, Velocity,
};

use crate::events::{
    BeatsTimeline, Cookie, CookieKind, Event, EventBody, EventCapacity, EventFlags, Expression,
    LoopRange, Midi, Midi2, MidiSysex, Note, NoteAddress, NoteExpression, NoteId, NoteOn,
    NoteOnAddress, Pan, ParamMod, ParamValue, PortIndex, RawEvent, SecondsTimeline,
    SignatureNumber, Tempo, TempoIncrement, TimeSignature, Transport, TransportError,
};
use crate::fixedpoint::{BeatTime, SecTime};
use crate::plugin::InstanceId;
use tutti_events::Events;

/// The bytes one core event takes in scratch: the largest C event (the transport, 104 bytes) fits.
pub(crate) const SLOT_BYTES: usize = 128;

/// Room for one core C event, aligned as the C structs are.
#[repr(C, align(8))]
pub(crate) struct Slot([u8; SLOT_BYTES]);

const HEADER_BYTES: usize = size_of::<clap_event_header>();

/// Which instance and cookie epoch the binding currently issues cookies for.
#[derive(Clone, Copy)]
pub(crate) struct CookieKey {
    pub(crate) instance: InstanceId,
    pub(crate) epoch: u64,
    #[cfg(feature = "unstable-drafts")]
    pub(crate) trigger_epoch: u64,
}

/// Why an input event was not built.
pub(crate) enum Fault {
    OutOfRange,
    TooManyEvents,
    RawCore,
    #[cfg(feature = "unstable-drafts")]
    RawDraft,
}

fn put<T>(slot: &mut MaybeUninit<Slot>, value: T) -> *const clap_event_header {
    const { assert!(size_of::<T>() <= SLOT_BYTES && align_of::<T>() <= align_of::<Slot>()) };
    let at = slot.as_mut_ptr().cast::<T>();
    // SAFETY: the slot is `SLOT_BYTES` long and 8-aligned, which the const assertion above checks `T`
    // fits; every C event struct starts with its header, so the pointer is the header's.
    unsafe { at.write(value) };
    at.cast::<clap_event_header>().cast_const()
}

fn header(size: usize, time: u32, type_: u16, flags: EventFlags) -> clap_event_header {
    clap_event_header {
        // A C event is far smaller than `u32::MAX` bytes.
        size: size as u32,
        time,
        space_id: CLAP_CORE_EVENT_SPACE_ID,
        type_,
        flags: flags.bits(),
    }
}

fn wildcard(raw: Option<i32>) -> i32 {
    raw.unwrap_or(-1)
}

/// The note address as CLAP's `(note_id, port_index, channel, key)`, with `-1` for a wildcard.
fn address(a: &NoteAddress) -> (i32, i16, i16, i16) {
    (
        wildcard(a.note_id.map(NoteId::get)),
        // A range-checked `i16` or a 7- or 4-bit value, which widen to `i16` exactly.
        a.port_index.map_or(-1, PortIndex::get),
        a.channel.map_or(-1, |c| i16::from(c.get())),
        a.key.map_or(-1, |k| i16::from(k.get())),
    )
}

fn cookie_ptr(cookie: Option<Cookie>, key: CookieKey, kind: CookieKind) -> *mut c_void {
    let epoch = match kind {
        CookieKind::Param => key.epoch,
        #[cfg(feature = "unstable-drafts")]
        CookieKind::Trigger => key.trigger_epoch,
    };
    match cookie {
        Some(c) if c.instance == key.instance && c.kind == kind && c.epoch == epoch => {
            c.ptr as *mut c_void
        }
        _ => ptr::null_mut(),
    }
}

fn expression(e: &Expression) -> Result<(i32, f64), Fault> {
    if !e.is_in_range() {
        return Err(Fault::OutOfRange);
    }
    Ok(match *e {
        Expression::Volume(v) => (CLAP_NOTE_EXPRESSION_VOLUME, v.get()),
        Expression::Tuning(t) => (CLAP_NOTE_EXPRESSION_TUNING, t.get()),
        Expression::Pan(p) => (CLAP_NOTE_EXPRESSION_PAN, p.get()),
        Expression::Vibrato(n) => (CLAP_NOTE_EXPRESSION_VIBRATO, n.get()),
        Expression::Expression(n) => (CLAP_NOTE_EXPRESSION_EXPRESSION, n.get()),
        Expression::Brightness(n) => (CLAP_NOTE_EXPRESSION_BRIGHTNESS, n.get()),
        Expression::Pressure(n) => (CLAP_NOTE_EXPRESSION_PRESSURE, n.get()),
    })
}

fn note(
    time: u32,
    flags: EventFlags,
    type_: u16,
    a: &NoteAddress,
    velocity: f64,
) -> clap_event_note {
    let (note_id, port_index, channel, key) = address(a);
    clap_event_note {
        header: header(size_of::<clap_event_note>(), time, type_, flags),
        note_id,
        port_index,
        channel,
        key,
        velocity,
    }
}

/// Builds a core event into `slot`; `None` for an event that does not fit one (a raw event).
fn encode(
    time: u32,
    event: &Event<'_>,
    slot: &mut MaybeUninit<Slot>,
    key: CookieKey,
) -> Result<Option<*const clap_event_header>, Fault> {
    let flags = event.flags;
    Ok(Some(match &event.body {
        EventBody::NoteOn(n) => put(
            slot,
            note(
                time,
                flags,
                CLAP_EVENT_NOTE_ON,
                &n.address.into(),
                n.velocity.get(),
            ),
        ),
        EventBody::NoteOff(n) => put(
            slot,
            note(
                time,
                flags,
                CLAP_EVENT_NOTE_OFF,
                &n.address,
                n.velocity.get(),
            ),
        ),
        EventBody::NoteChoke(a) => put(slot, note(time, flags, CLAP_EVENT_NOTE_CHOKE, a, 0.0)),
        EventBody::NoteEnd(a) => put(slot, note(time, flags, CLAP_EVENT_NOTE_END, a, 0.0)),
        EventBody::NoteExpression(e) => {
            let (expression_id, value) = expression(&e.expression)?;
            let (note_id, port_index, channel, key) = address(&e.address);
            put(
                slot,
                clap_event_note_expression {
                    header: header(
                        size_of::<clap_event_note_expression>(),
                        time,
                        CLAP_EVENT_NOTE_EXPRESSION,
                        flags,
                    ),
                    expression_id,
                    note_id,
                    port_index,
                    channel,
                    key,
                    value,
                },
            )
        }
        EventBody::ParamValue(p) => {
            let (note_id, port_index, channel, k) = address(&p.address);
            put(
                slot,
                clap_event_param_value {
                    header: header(
                        size_of::<clap_event_param_value>(),
                        time,
                        CLAP_EVENT_PARAM_VALUE,
                        flags,
                    ),
                    param_id: p.param_id.get(),
                    cookie: cookie_ptr(p.cookie, key, CookieKind::Param),
                    note_id,
                    port_index,
                    channel,
                    key: k,
                    value: p.value,
                },
            )
        }
        EventBody::ParamMod(p) => {
            let (note_id, port_index, channel, k) = address(&p.address);
            put(
                slot,
                clap_event_param_mod {
                    header: header(
                        size_of::<clap_event_param_mod>(),
                        time,
                        CLAP_EVENT_PARAM_MOD,
                        flags,
                    ),
                    param_id: p.param_id.get(),
                    cookie: cookie_ptr(p.cookie, key, CookieKind::Param),
                    note_id,
                    port_index,
                    channel,
                    key: k,
                    amount: p.amount,
                },
            )
        }
        EventBody::ParamGestureBegin(id) => put(
            slot,
            clap_event_param_gesture {
                header: header(
                    size_of::<clap_event_param_gesture>(),
                    time,
                    CLAP_EVENT_PARAM_GESTURE_BEGIN,
                    flags,
                ),
                param_id: id.get(),
            },
        ),
        EventBody::ParamGestureEnd(id) => put(
            slot,
            clap_event_param_gesture {
                header: header(
                    size_of::<clap_event_param_gesture>(),
                    time,
                    CLAP_EVENT_PARAM_GESTURE_END,
                    flags,
                ),
                param_id: id.get(),
            },
        ),
        EventBody::Transport(t) => put(
            slot,
            transport_to_c(time, flags, t).map_err(|_| Fault::OutOfRange)?,
        ),
        EventBody::Midi(m) => put(
            slot,
            clap_event_midi {
                header: header(size_of::<clap_event_midi>(), time, CLAP_EVENT_MIDI, flags),
                port_index: m.port_index.get().unsigned_abs(),
                data: m.data,
            },
        ),
        EventBody::MidiSysex(s) => put(
            slot,
            clap_event_midi_sysex {
                header: header(
                    size_of::<clap_event_midi_sysex>(),
                    time,
                    CLAP_EVENT_MIDI_SYSEX,
                    flags,
                ),
                port_index: s.port_index.get().unsigned_abs(),
                buffer: s.buffer.as_ptr(),
                size: u32::try_from(s.buffer.len()).map_err(|_| Fault::OutOfRange)?,
            },
        ),
        EventBody::Midi2(m) => put(
            slot,
            clap_event_midi2 {
                header: header(size_of::<clap_event_midi2>(), time, CLAP_EVENT_MIDI2, flags),
                port_index: m.port_index.get().unsigned_abs(),
                data: m.data,
            },
        ),
        #[cfg(feature = "unstable-drafts")]
        EventBody::Trigger(t) => {
            let (note_id, port_index, channel, k) = address(&t.address);
            put(
                slot,
                clap_sys::ext::draft::triggers::clap_event_trigger {
                    header: header_in(
                        crate::events::EVENT_SPACE_TRIGGERS,
                        size_of::<clap_sys::ext::draft::triggers::clap_event_trigger>(),
                        time,
                        clap_sys::ext::draft::triggers::CLAP_EVENT_TRIGGER,
                        flags,
                    ),
                    trigger_id: t.trigger_id.get(),
                    cookie: cookie_ptr(t.cookie, key, CookieKind::Trigger),
                    note_id,
                    port_index,
                    channel,
                    key: k,
                },
            )
        }
        #[cfg(feature = "unstable-drafts")]
        EventBody::Tuning(t) => put(
            slot,
            clap_sys::ext::draft::tuning::clap_event_tuning {
                header: header_in(
                    crate::events::EVENT_SPACE_TUNING,
                    size_of::<clap_sys::ext::draft::tuning::clap_event_tuning>(),
                    time,
                    0,
                    flags,
                ),
                port_index: t.port_index.map_or(-1, PortIndex::get),
                channel: t.channel.map_or(-1, |c| i16::from(c.get())),
                tunning_id: t.tuning_id.get(),
            },
        ),
        EventBody::Raw(_) => return Ok(None),
    }))
}

#[cfg(feature = "unstable-drafts")]
fn header_in(
    space_id: u16,
    size: usize,
    time: u32,
    type_: u16,
    flags: EventFlags,
) -> clap_event_header {
    clap_event_header {
        space_id,
        ..header(size, time, type_, flags)
    }
}

/// The trigger event in a raw event's payload (the bytes after the header). The cookie is not read: a
/// plugin's own pointer in an event it sent is never exposed.
#[cfg(feature = "unstable-drafts")]
pub(crate) fn decode_trigger(
    raw: &RawEvent<'_>,
) -> Result<crate::ext::triggers::TriggerEvent, crate::events::DecodeError> {
    use clap_sys::ext::draft::triggers::{CLAP_EVENT_TRIGGER, clap_event_trigger};
    use std::mem::offset_of;

    use crate::events::DecodeError;
    if raw.space_id() != crate::events::EVENT_SPACE_TRIGGERS || raw.type_id() != CLAP_EVENT_TRIGGER
    {
        return Err(DecodeError::WrongEvent);
    }
    let p = raw.payload();
    let at = |field: usize| field - HEADER_BYTES;
    if p.len() < at(offset_of!(clap_event_trigger, key)) + 2 {
        return Err(DecodeError::Truncated);
    }
    let u32_at = |o: usize| u32::from_ne_bytes(p[o..o + 4].try_into().unwrap_or([0; 4]));
    let i32_at = |o: usize| u32_at(o) as i32;
    let i16_at = |o: usize| i16::from_ne_bytes(p[o..o + 2].try_into().unwrap_or([0; 2]));
    Ok(crate::ext::triggers::TriggerEvent {
        trigger_id: crate::id::Id::new(u32_at(at(offset_of!(clap_event_trigger, trigger_id))))
            .ok_or(DecodeError::OutOfRange)?,
        cookie: None,
        address: read_address(
            i32_at(at(offset_of!(clap_event_trigger, note_id))),
            i16_at(at(offset_of!(clap_event_trigger, port_index))),
            i16_at(at(offset_of!(clap_event_trigger, channel))),
            i16_at(at(offset_of!(clap_event_trigger, key))),
        )
        .ok_or(DecodeError::OutOfRange)?,
    })
}

/// The tuning event in a raw event's payload.
#[cfg(feature = "unstable-drafts")]
pub(crate) fn decode_tuning(
    raw: &RawEvent<'_>,
) -> Result<crate::ext::tuning::TuningEvent, crate::events::DecodeError> {
    use clap_sys::ext::draft::tuning::clap_event_tuning;
    use std::mem::offset_of;

    use crate::events::DecodeError;
    if raw.space_id() != crate::events::EVENT_SPACE_TUNING || raw.type_id() != 0 {
        return Err(DecodeError::WrongEvent);
    }
    let p = raw.payload();
    let at = |field: usize| field - HEADER_BYTES;
    if p.len() < at(offset_of!(clap_event_tuning, tunning_id)) + 4 {
        return Err(DecodeError::Truncated);
    }
    let i16_at = |o: usize| i16::from_ne_bytes(p[o..o + 2].try_into().unwrap_or([0; 2]));
    let id_at = at(offset_of!(clap_event_tuning, tunning_id));
    let id = u32::from_ne_bytes(p[id_at..id_at + 4].try_into().unwrap_or([0; 4]));
    let wildcard16 = |raw: i16| -> Option<i16> { (raw == -1).then_some(-1) };
    let port = i16_at(at(offset_of!(clap_event_tuning, port_index)));
    let channel = i16_at(at(offset_of!(clap_event_tuning, channel)));
    Ok(crate::ext::tuning::TuningEvent {
        port_index: match wildcard16(port) {
            Some(_) => None,
            None => Some(PortIndex::new(port).ok_or(DecodeError::OutOfRange)?),
        },
        channel: match wildcard16(channel) {
            Some(_) => None,
            None => Some(
                u8::try_from(channel)
                    .ok()
                    .and_then(MidiChannel::new)
                    .ok_or(DecodeError::OutOfRange)?,
            ),
        },
        tuning_id: crate::id::Id::new(id).ok_or(DecodeError::OutOfRange)?,
    })
}

/// `clap_event_transport` for `t`: a flag per `Some` field, 0 in the fields of a flag that is not set.
pub(crate) fn transport_to_c(
    time: u32,
    flags: EventFlags,
    t: &Transport,
) -> Result<clap_event_transport, TransportError> {
    let mut bits = 0;
    let mut state = |on: bool, bit: u32| {
        if on {
            bits |= bit;
        }
    };
    state(t.tempo.is_some(), CLAP_TRANSPORT_HAS_TEMPO);
    state(t.beats.is_some(), CLAP_TRANSPORT_HAS_BEATS_TIMELINE);
    state(t.seconds.is_some(), CLAP_TRANSPORT_HAS_SECONDS_TIMELINE);
    state(
        t.time_signature.is_some(),
        CLAP_TRANSPORT_HAS_TIME_SIGNATURE,
    );
    state(t.playing, CLAP_TRANSPORT_IS_PLAYING);
    state(t.recording, CLAP_TRANSPORT_IS_RECORDING);
    state(t.loop_active, CLAP_TRANSPORT_IS_LOOP_ACTIVE);
    state(t.within_pre_roll, CLAP_TRANSPORT_IS_WITHIN_PRE_ROLL);
    let has_loop = t.beats.is_some_and(|b| b.loop_range.is_some())
        || t.seconds.is_some_and(|s| s.loop_range.is_some());
    if has_loop && !t.loop_active {
        return Err(TransportError::LoopRangeWhileInactive);
    }
    let beat = |b: Beat| Ok::<_, TransportError>(BeatTime::try_round_from(b)?.raw());
    let sec = |s: Seconds| Ok::<_, TransportError>(SecTime::try_round_from(s)?.raw());
    let (tempo, tempo_inc) = t
        .tempo
        .map_or((0.0, 0.0), |t| (t.bpm.get(), t.increment.get()));
    let (num, denom) = t
        .time_signature
        .map_or((0, 0), |s| (s.numerator.get(), s.denominator.get()));
    let (mut song_pos_beats, mut loop_start_beats, mut loop_end_beats) = (0, 0, 0);
    let (mut bar_start, mut bar_number) = (0, 0);
    if let Some(b) = t.beats {
        song_pos_beats = beat(b.position)?;
        bar_start = beat(b.bar_start)?;
        bar_number = b.bar_number;
        if let Some(range) = b.loop_range {
            (loop_start_beats, loop_end_beats) = (beat(range.start())?, beat(range.end())?);
        }
    }
    let (mut song_pos_seconds, mut loop_start_seconds, mut loop_end_seconds) = (0, 0, 0);
    if let Some(s) = t.seconds {
        song_pos_seconds = sec(s.position)?;
        if let Some(range) = s.loop_range {
            (loop_start_seconds, loop_end_seconds) = (sec(range.start())?, sec(range.end())?);
        }
    }
    Ok(clap_event_transport {
        header: header(
            size_of::<clap_event_transport>(),
            time,
            CLAP_EVENT_TRANSPORT,
            flags,
        ),
        flags: bits,
        song_pos_beats,
        song_pos_seconds,
        tempo,
        tempo_inc,
        loop_start_beats,
        loop_end_beats,
        loop_start_seconds,
        loop_end_seconds,
        bar_start,
        bar_number,
        tsig_num: num,
        tsig_denom: denom,
    })
}

/// The largest count of `1 / 2^31` that an `f64` holds exactly.
const EXACT_RAW: i64 = 1 << 53;

/// `raw / 2^31` beats, exactly: `None` for a count past 2^53, which an `f64` would round.
pub(crate) fn beat_exact(raw: i64) -> Option<Beat> {
    (raw.unsigned_abs() <= EXACT_RAW as u64).then(|| Beat::round_from(BeatTime::from_raw(raw)))
}

/// `raw / 2^31` seconds, exactly: `None` for a count past 2^53.
pub(crate) fn seconds_exact(raw: i64) -> Option<Seconds> {
    (raw.unsigned_abs() <= EXACT_RAW as u64).then(|| Seconds::round_from(SecTime::from_raw(raw)))
}

/// `raw / 2^31` beats as a length, exactly: `None` for a count past 2^53 or a negative one.
#[cfg(feature = "unstable-drafts")]
pub(crate) fn beat_length_exact(raw: i64) -> Option<tutti_units::BeatDuration> {
    (raw >= 0).then_some(())?;
    beat_exact(raw).map(|b| tutti_units::BeatDuration::new(b.get()))
}

/// The [`Transport`] of a plugin's `clap_event_transport`; `None` when a field the flags make valid is
/// outside what the types hold: a count past 2^53 (it would round), a tempo that is not positive and finite,
/// a `tempo_inc` that is not finite, a time signature with a zero number, or a loop that ends before it
/// starts. A field of a flag that is not set is not read.
pub(crate) fn transport_from_c(e: &clap_event_transport) -> Option<Transport> {
    let has = |bit: u32| e.flags & bit != 0;
    let beat = beat_exact;
    let sec = seconds_exact;
    let loop_active = has(CLAP_TRANSPORT_IS_LOOP_ACTIVE);
    let tempo = if has(CLAP_TRANSPORT_HAS_TEMPO) {
        Some(Tempo::new(Bpm::new(e.tempo)?).with_increment(TempoIncrement::new(e.tempo_inc)?))
    } else {
        None
    };
    let time_signature = if has(CLAP_TRANSPORT_HAS_TIME_SIGNATURE) {
        Some(TimeSignature::new(
            SignatureNumber::new(e.tsig_num)?,
            SignatureNumber::new(e.tsig_denom)?,
        ))
    } else {
        None
    };
    let beats = if has(CLAP_TRANSPORT_HAS_BEATS_TIMELINE) {
        let mut timeline =
            BeatsTimeline::new(beat(e.song_pos_beats)?, beat(e.bar_start)?, e.bar_number);
        if loop_active {
            timeline.loop_range = Some(LoopRange::new(
                beat(e.loop_start_beats)?,
                beat(e.loop_end_beats)?,
            )?);
        }
        Some(timeline)
    } else {
        None
    };
    let seconds = if has(CLAP_TRANSPORT_HAS_SECONDS_TIMELINE) {
        let mut timeline = SecondsTimeline::new(sec(e.song_pos_seconds)?);
        if loop_active {
            timeline.loop_range = Some(LoopRange::new(
                sec(e.loop_start_seconds)?,
                sec(e.loop_end_seconds)?,
            )?);
        }
        Some(timeline)
    } else {
        None
    };
    Some(Transport {
        playing: has(CLAP_TRANSPORT_IS_PLAYING),
        recording: has(CLAP_TRANSPORT_IS_RECORDING),
        loop_active,
        within_pre_roll: has(CLAP_TRANSPORT_IS_WITHIN_PRE_ROLL),
        tempo,
        time_signature,
        beats,
        seconds,
    })
}

/// The scratch an activation reserves for one block's input events.
///
/// `slots` and `raw` stay empty: `fill` writes into their spare capacity. So the memory a full block would take is
/// reserved and not touched, and a plugin that is never sent that many events does not use it. The system maps a page
/// of it at the first block that needs the page.
pub(crate) struct InScratch {
    slots: Vec<Slot>,
    pointers: Vec<*const clap_event_header>,
    /// Raw events, header and payload contiguous, in 8-byte words so the header is aligned.
    raw: Vec<u64>,
}

// SAFETY: the pointers are rebuilt in every `fill` and only read during the `process` call that follows,
// under the audio-thread role; no pointer outlives the call or is shared between threads.
unsafe impl Send for InScratch {}

impl InScratch {
    pub(crate) fn new(capacity: EventCapacity) -> Result<Self, TryReserveError> {
        // A raw event takes a 16-byte header and its payload rounded up to 8 bytes.
        let words = capacity
            .count
            .saturating_mul(3)
            .saturating_add(capacity.raw_bytes / 8)
            .saturating_add(1);
        let mut slots = Vec::new();
        slots.try_reserve_exact(capacity.count)?;
        let mut pointers = Vec::new();
        pointers.try_reserve_exact(capacity.count)?;
        let mut raw = Vec::new();
        raw.try_reserve_exact(words)?;
        Ok(Self {
            slots,
            pointers,
            raw,
        })
    }

    /// Builds `events` into the scratch; the C pointers stay valid until the next `fill`.
    pub(crate) fn fill(
        &mut self,
        events: &Events<'_, Event<'_>>,
        capacity: EventCapacity,
        key: CookieKey,
    ) -> Result<(), Fault> {
        if events.len() > capacity.count {
            return Err(Fault::TooManyEvents);
        }
        self.pointers.clear();
        let mut cursor = 0usize;
        let mut raw_total = 0usize;
        // One pointer for the whole arena: every raw event's pointer is derived from it, and `self.raw`
        // is not borrowed again, so no later access invalidates an earlier event's pointer.
        let arena = self.raw.spare_capacity_mut();
        let raw_words = arena.len();
        let arena = arena.as_mut_ptr().cast::<u8>();
        // There is a slot for each: `new` reserved `capacity.count`.
        for (timed, slot) in events.iter().zip(self.slots.spare_capacity_mut()) {
            let time = u32::try_from(timed.offset.get()).map_err(|_| Fault::OutOfRange)?;
            let event = timed.value;
            if let EventBody::Raw(raw) = &event.body {
                if raw.space_id() == CLAP_CORE_EVENT_SPACE_ID {
                    return Err(Fault::RawCore);
                }
                #[cfg(feature = "unstable-drafts")]
                if crate::events::is_typed(raw.space_id()) {
                    return Err(Fault::RawDraft);
                }
                let payload = raw.payload();
                raw_total = raw_total.saturating_add(payload.len());
                let words = 2 + payload.len().div_ceil(8);
                if raw_total > capacity.raw_bytes || cursor + words > raw_words {
                    return Err(Fault::TooManyEvents);
                }
                // SAFETY: `cursor + words <= raw_words` (checked above), so the offset stays inside the arena.
                let start = unsafe { arena.add(cursor * 8) };
                let size =
                    u32::try_from(HEADER_BYTES + payload.len()).map_err(|_| Fault::OutOfRange)?;
                let head = clap_event_header {
                    size,
                    time,
                    space_id: raw.space_id(),
                    type_: raw.type_id(),
                    flags: event.flags.bits(),
                };
                // SAFETY: `raw[cursor..cursor + words]` is 8-aligned (a `u64` slice) and holds
                // `words * 8 >= HEADER_BYTES + payload.len()` bytes; the header and the payload copy
                // do not overlap the source slice.
                unsafe {
                    start.cast::<clap_event_header>().write(head);
                    ptr::copy_nonoverlapping(
                        payload.as_ptr(),
                        start.add(HEADER_BYTES),
                        payload.len(),
                    );
                }
                self.pointers
                    .push(start.cast::<clap_event_header>().cast_const());
                cursor += words;
            } else if let Some(p) = encode(time, event, slot, key)? {
                self.pointers.push(p);
            }
        }
        Ok(())
    }

    pub(crate) fn pointers(&self) -> &[*const clap_event_header] {
        &self.pointers
    }
}

/// An output event as the plugin sent it, its bytes still the plugin's.
pub(crate) enum Decoded<'p> {
    Plain(EventBody<'static>),
    Sysex {
        port_index: PortIndex,
        bytes: &'p [u8],
    },
    Raw {
        space_id: u16,
        type_id: u16,
        payload: &'p [u8],
    },
}

fn opt<T>(raw: i64, make: impl FnOnce(i64) -> Option<T>) -> Option<Option<T>> {
    if raw == -1 {
        Some(None)
    } else {
        make(raw).map(Some)
    }
}

fn read_address(note_id: i32, port: i16, channel: i16, key: i16) -> Option<NoteAddress> {
    Some(NoteAddress {
        note_id: opt(i64::from(note_id), |r| NoteId::new(i32::try_from(r).ok()?))?,
        port_index: opt(i64::from(port), |r| PortIndex::new(i16::try_from(r).ok()?))?,
        channel: opt(i64::from(channel), |r| {
            MidiChannel::new(u8::try_from(r).ok()?)
        })?,
        key: opt(i64::from(key), |r| NoteNumber::new(u8::try_from(r).ok()?))?,
    })
}

fn read_cookie(raw: *mut c_void, key: CookieKey) -> Option<Cookie> {
    (!raw.is_null()).then_some(Cookie {
        ptr: raw as usize,
        instance: key.instance,
        kind: CookieKind::Param,
        epoch: key.epoch,
    })
}

fn read_expression(id: i32, value: f64) -> Option<Expression> {
    let expression = match id {
        CLAP_NOTE_EXPRESSION_VOLUME => Expression::Volume(Amplitude::new(value)?),
        CLAP_NOTE_EXPRESSION_PAN => Expression::Pan(Pan::new(value)?),
        CLAP_NOTE_EXPRESSION_TUNING => Expression::Tuning(Semitones::new(value)),
        CLAP_NOTE_EXPRESSION_VIBRATO => Expression::Vibrato(Normalized::new(value)?),
        CLAP_NOTE_EXPRESSION_EXPRESSION => Expression::Expression(Normalized::new(value)?),
        CLAP_NOTE_EXPRESSION_BRIGHTNESS => Expression::Brightness(Normalized::new(value)?),
        CLAP_NOTE_EXPRESSION_PRESSURE => Expression::Pressure(Normalized::new(value)?),
        _ => return None,
    };
    expression.is_in_range().then_some(expression)
}

/// Reads one event the plugin pushed: its time, flags and what it is; `None` when a field is outside the
/// ranges events.h states.
///
/// # Safety
///
/// `h` points to a readable event of `(*h).size` bytes, and a SysEx event's buffer to `size` bytes, valid
/// for `'p`.
pub(crate) unsafe fn decode<'p>(
    h: *const clap_event_header,
    key: CookieKey,
) -> Option<(u32, EventFlags, Decoded<'p>)> {
    // SAFETY: the caller's contract makes the header readable; a plugin's pointer may be unaligned.
    let head = unsafe { h.read_unaligned() };
    let size = head.size as usize;
    if size < HEADER_BYTES {
        return None;
    }
    let flags = EventFlags::from_bits_retain(head.flags);
    let body_at = |needed: usize| (size >= needed).then_some(());
    macro_rules! read {
        ($t:ty) => {{
            body_at(size_of::<$t>())?;
            // SAFETY: `size >= size_of::<$t>()`, so the plugin's event holds the whole struct.
            unsafe { h.cast::<$t>().read_unaligned() }
        }};
    }
    let plain = |body| Some((head.time, flags, Decoded::Plain(body)));
    if head.space_id == CLAP_CORE_EVENT_SPACE_ID {
        match head.type_ {
            CLAP_EVENT_NOTE_ON | CLAP_EVENT_NOTE_OFF => {
                let e = read!(clap_event_note);
                let address = read_address(e.note_id, e.port_index, e.channel, e.key)?;
                let velocity = Velocity::new(e.velocity)?;
                return plain(if head.type_ == CLAP_EVENT_NOTE_ON {
                    // A note-on with a wildcard port, channel or key is invalid (events.h): refused.
                    EventBody::NoteOn(NoteOn {
                        address: NoteOnAddress {
                            note_id: address.note_id,
                            port_index: address.port_index?,
                            channel: address.channel?,
                            key: address.key?,
                        },
                        velocity,
                    })
                } else {
                    EventBody::NoteOff(Note { address, velocity })
                });
            }
            CLAP_EVENT_NOTE_CHOKE | CLAP_EVENT_NOTE_END => {
                // The velocity is ignored (events.h:157-159): never read, never refused.
                let e = read!(clap_event_note);
                let a = read_address(e.note_id, e.port_index, e.channel, e.key)?;
                return plain(if head.type_ == CLAP_EVENT_NOTE_CHOKE {
                    EventBody::NoteChoke(a)
                } else {
                    EventBody::NoteEnd(a)
                });
            }
            CLAP_EVENT_NOTE_EXPRESSION => {
                let e = read!(clap_event_note_expression);
                return plain(EventBody::NoteExpression(NoteExpression {
                    address: read_address(e.note_id, e.port_index, e.channel, e.key)?,
                    expression: read_expression(e.expression_id, e.value)?,
                }));
            }
            CLAP_EVENT_PARAM_VALUE => {
                let e = read!(clap_event_param_value);
                return plain(EventBody::ParamValue(ParamValue {
                    param_id: ParamId::new(e.param_id),
                    cookie: read_cookie(e.cookie, key),
                    address: read_address(e.note_id, e.port_index, e.channel, e.key)?,
                    value: e.value,
                }));
            }
            CLAP_EVENT_PARAM_MOD => {
                let e = read!(clap_event_param_mod);
                return plain(EventBody::ParamMod(ParamMod {
                    param_id: ParamId::new(e.param_id),
                    cookie: read_cookie(e.cookie, key),
                    address: read_address(e.note_id, e.port_index, e.channel, e.key)?,
                    amount: e.amount,
                }));
            }
            CLAP_EVENT_PARAM_GESTURE_BEGIN | CLAP_EVENT_PARAM_GESTURE_END => {
                let e = read!(clap_event_param_gesture);
                let id = ParamId::new(e.param_id);
                return plain(if head.type_ == CLAP_EVENT_PARAM_GESTURE_BEGIN {
                    EventBody::ParamGestureBegin(id)
                } else {
                    EventBody::ParamGestureEnd(id)
                });
            }
            CLAP_EVENT_TRANSPORT => {
                let e = read!(clap_event_transport);
                return plain(EventBody::Transport(transport_from_c(&e)?));
            }
            CLAP_EVENT_MIDI => {
                let e = read!(clap_event_midi);
                return plain(EventBody::Midi(Midi {
                    port_index: PortIndex::new(i16::try_from(e.port_index).ok()?)?,
                    data: e.data,
                }));
            }
            CLAP_EVENT_MIDI_SYSEX => {
                let e = read!(clap_event_midi_sysex);
                let bytes: &[u8] = if e.size == 0 {
                    &[]
                } else if e.buffer.is_null() {
                    return None;
                } else {
                    // SAFETY: the caller's contract: the buffer holds `size` bytes for `'p`.
                    unsafe { std::slice::from_raw_parts(e.buffer, e.size as usize) }
                };
                return Some((
                    head.time,
                    flags,
                    Decoded::Sysex {
                        port_index: PortIndex::new(i16::try_from(e.port_index).ok()?)?,
                        bytes,
                    },
                ));
            }
            CLAP_EVENT_MIDI2 => {
                let e = read!(clap_event_midi2);
                return plain(EventBody::Midi2(Midi2 {
                    port_index: PortIndex::new(i16::try_from(e.port_index).ok()?)?,
                    data: e.data,
                }));
            }
            _ => {}
        }
    }
    // Another space, or a core type this crate does not decode: the bytes after the header.
    // SAFETY: the event holds `size` bytes, of which `HEADER_BYTES` are the header.
    let payload = unsafe {
        std::slice::from_raw_parts(h.cast::<u8>().add(HEADER_BYTES), size - HEADER_BYTES)
    };
    Some((
        head.time,
        flags,
        Decoded::Raw {
            space_id: head.space_id,
            type_id: head.type_,
            payload,
        },
    ))
}

/// A `RawEvent` as a plugin sent it.
pub(crate) fn raw<'a>(space_id: u16, type_id: u16, payload: &'a [u8]) -> RawEvent<'a> {
    RawEvent::from_plugin(space_id, type_id, payload)
}

/// A `MidiSysex` over `bytes`.
pub(crate) fn sysex(port_index: PortIndex, bytes: &[u8]) -> MidiSysex<'_> {
    MidiSysex {
        port_index,
        buffer: bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap_sys::events::{clap_event_midi_sysex, clap_event_note};

    fn key() -> CookieKey {
        CookieKey {
            instance: InstanceId::next(),
            epoch: 0,
            #[cfg(feature = "unstable-drafts")]
            trigger_epoch: 0,
        }
    }

    fn header(size: usize, type_: u16, space_id: u16) -> clap_event_header {
        clap_event_header {
            size: size as u32,
            time: 0,
            space_id,
            type_,
            flags: 0,
        }
    }

    /// `head` followed by `body`, in a heap block of exactly `len` bytes (zero-padded), so a read past `len`
    /// is a read past the allocation.
    fn exact(head: clap_event_header, len: usize, body: &[u8]) -> Box<[u8]> {
        let mut bytes = vec![0u8; len].into_boxed_slice();
        // SAFETY: `head` is a plain C struct; its bytes are readable.
        let head_bytes = unsafe {
            std::slice::from_raw_parts(
                (&raw const head).cast::<u8>(),
                size_of::<clap_event_header>(),
            )
        };
        let n = len.min(head_bytes.len());
        bytes[..n].copy_from_slice(&head_bytes[..n]);
        let room = len.saturating_sub(head_bytes.len()).min(body.len());
        bytes[head_bytes.len()..head_bytes.len() + room].copy_from_slice(&body[..room]);
        bytes
    }

    fn decode_bytes(bytes: &[u8]) -> Option<(u32, EventFlags, Decoded<'_>)> {
        // SAFETY: `bytes` holds the event whole, as the event's own `size` says, or less than it says only
        // in the cases that test the refusal before any read past the header.
        unsafe { decode(bytes.as_ptr().cast(), key()) }
    }

    #[test]
    fn a_header_that_says_it_is_smaller_than_a_header_is_refused() {
        for size in [0, 1, HEADER_BYTES - 1] {
            let bytes = exact(header(size, CLAP_EVENT_NOTE_ON, 0), HEADER_BYTES, &[]);
            assert!(decode_bytes(&bytes).is_none(), "size {size}");
        }
    }

    #[test]
    fn a_core_event_smaller_than_its_struct_is_refused_without_reading_past_its_size() {
        let types = [
            CLAP_EVENT_NOTE_ON,
            CLAP_EVENT_NOTE_OFF,
            CLAP_EVENT_NOTE_CHOKE,
            CLAP_EVENT_NOTE_END,
            CLAP_EVENT_NOTE_EXPRESSION,
            CLAP_EVENT_PARAM_VALUE,
            CLAP_EVENT_PARAM_MOD,
            CLAP_EVENT_PARAM_GESTURE_BEGIN,
            CLAP_EVENT_PARAM_GESTURE_END,
            CLAP_EVENT_TRANSPORT,
            CLAP_EVENT_MIDI,
            CLAP_EVENT_MIDI_SYSEX,
            CLAP_EVENT_MIDI2,
        ];
        for type_ in types {
            // Header only, and the struct less one byte: the largest size that is still too small.
            let whole = match type_ {
                CLAP_EVENT_NOTE_ON
                | CLAP_EVENT_NOTE_OFF
                | CLAP_EVENT_NOTE_CHOKE
                | CLAP_EVENT_NOTE_END => size_of::<clap_event_note>(),
                CLAP_EVENT_MIDI_SYSEX => size_of::<clap_event_midi_sysex>(),
                CLAP_EVENT_TRANSPORT => size_of::<clap_event_transport>(),
                CLAP_EVENT_MIDI => size_of::<clap_event_midi>(),
                CLAP_EVENT_MIDI2 => size_of::<clap_event_midi2>(),
                CLAP_EVENT_NOTE_EXPRESSION => size_of::<clap_event_note_expression>(),
                CLAP_EVENT_PARAM_VALUE => size_of::<clap_event_param_value>(),
                CLAP_EVENT_PARAM_MOD => size_of::<clap_event_param_mod>(),
                _ => size_of::<clap_event_param_gesture>(),
            };
            for size in [HEADER_BYTES, whole - 1] {
                let bytes = exact(header(size, type_, 0), size, &[]);
                assert!(decode_bytes(&bytes).is_none(), "type {type_}, size {size}");
            }
        }
    }

    #[test]
    fn a_sysex_with_a_size_and_no_buffer_is_refused_and_one_with_no_size_is_empty() {
        let sysex = |buffer: *const u8, size: u32| clap_event_midi_sysex {
            header: header(size_of::<clap_event_midi_sysex>(), CLAP_EVENT_MIDI_SYSEX, 0),
            port_index: 0,
            buffer,
            size,
        };
        let e = sysex(std::ptr::null(), 4);
        // SAFETY: `e` is a whole event; the null buffer is refused before it is read.
        assert!(unsafe { decode((&raw const e).cast(), key()) }.is_none());
        let e = sysex(std::ptr::null(), 0);
        // SAFETY: as above; a size of 0 reads no buffer.
        let (_, _, decoded) = unsafe { decode((&raw const e).cast(), key()) }.unwrap();
        assert!(matches!(decoded, Decoded::Sysex { bytes: [], .. }));
    }

    #[test]
    fn an_unknown_space_or_type_is_raw_with_the_bytes_after_the_header() {
        let bytes = exact(
            header(HEADER_BYTES + 3, 9, 0x7777),
            HEADER_BYTES + 3,
            &[1, 2, 3],
        );
        let (_, _, decoded) = decode_bytes(&bytes).unwrap();
        let Decoded::Raw {
            space_id,
            type_id,
            payload,
        } = decoded
        else {
            panic!("a raw event")
        };
        assert_eq!((space_id, type_id, payload), (0x7777, 9, &[1u8, 2, 3][..]));
        let bytes = exact(header(HEADER_BYTES, 999, 0), HEADER_BYTES, &[]);
        let (_, _, decoded) = decode_bytes(&bytes).unwrap();
        assert!(matches!(decoded, Decoded::Raw { payload: [], .. }));
    }

    // The header's definitions: `CLAP_BEATTIME_FACTOR` and `CLAP_SECTIME_FACTOR` are `1 << 31`, and the flags
    // are bits 0..=7 in the order of `clap_transport_flags`.
    const FACTOR: i64 = 1 << 31;

    fn c_transport(flags: u32) -> clap_event_transport {
        clap_event_transport {
            header: header(size_of::<clap_event_transport>(), CLAP_EVENT_TRANSPORT, 0),
            flags,
            song_pos_beats: 0,
            song_pos_seconds: 0,
            tempo: 0.0,
            tempo_inc: 0.0,
            loop_start_beats: 0,
            loop_end_beats: 0,
            loop_start_seconds: 0,
            loop_end_seconds: 0,
            bar_start: 0,
            bar_number: 0,
            tsig_num: 0,
            tsig_denom: 0,
        }
    }

    fn sent(t: &Transport) -> Result<clap_event_transport, TransportError> {
        transport_to_c(7, EventFlags::empty(), t)
    }

    fn signature(n: u16, d: u16) -> TimeSignature {
        TimeSignature::new(
            SignatureNumber::new(n).unwrap(),
            SignatureNumber::new(d).unwrap(),
        )
    }

    fn range<T: PartialOrd + Copy>(start: T, end: T) -> LoopRange<T> {
        LoopRange::new(start, end).unwrap()
    }

    /// Every field set, so each flag and each raw value is observable.
    fn full() -> Transport {
        Transport::default()
            .with_playing(true)
            .with_recording(true)
            .with_loop_active(true)
            .with_within_pre_roll(true)
            .with_tempo(
                Tempo::new(Bpm::new(133.5).unwrap())
                    .with_increment(TempoIncrement::new(-0.25).unwrap()),
            )
            .with_time_signature(signature(7, 8))
            .with_beats(
                BeatsTimeline::new(Beat::new(9.5), Beat::new(8.0), -2)
                    .with_loop_range(range(Beat::new(4.0), Beat::new(12.25))),
            )
            .with_seconds(
                SecondsTimeline::new(Seconds::new(4.75))
                    .with_loop_range(range(Seconds::new(2.0), Seconds::new(6.5))),
            )
    }

    #[test]
    fn a_transport_sends_each_field_as_the_headers_fixed_point_and_a_flag_per_valid_field() {
        let c = sent(&full()).unwrap();
        assert_eq!(c.flags, 0b1111_1111);
        assert_eq!((c.header.time, c.header.type_), (7, CLAP_EVENT_TRANSPORT));
        assert_eq!(c.header.size as usize, size_of::<clap_event_transport>());
        // 9.5 = 19 * 2^30 units, 8 beats = 2^34, 12.25 = 49 * 2^29.
        assert_eq!(c.song_pos_beats, 19 << 30);
        assert_eq!((c.bar_start, c.bar_number), (8 * FACTOR, -2));
        assert_eq!(
            (c.loop_start_beats, c.loop_end_beats),
            (4 * FACTOR, 49 << 29)
        );
        // 4.75 s = 19 * 2^29 units.
        assert_eq!(c.song_pos_seconds, 19 << 29);
        assert_eq!(
            (c.loop_start_seconds, c.loop_end_seconds),
            (2 * FACTOR, 13 << 30)
        );
        assert_eq!((c.tempo, c.tempo_inc), (133.5, -0.25));
        assert_eq!((c.tsig_num, c.tsig_denom), (7, 8));
    }

    #[test]
    fn each_state_and_validity_flag_is_its_own_bit_and_an_absent_field_is_zero() {
        let none = sent(&Transport::default()).unwrap();
        assert_eq!(none.flags, 0);
        assert_eq!(
            (
                none.song_pos_beats,
                none.song_pos_seconds,
                none.tempo,
                none.tsig_num,
                none.tsig_denom
            ),
            (0, 0, 0.0, 0, 0)
        );
        let t = Transport::default();
        let bit = |t: Transport| sent(&t).unwrap().flags;
        assert_eq!(bit(t.with_tempo(Tempo::new(Bpm::new(1.0).unwrap()))), 1);
        assert_eq!(
            bit(t.with_beats(BeatsTimeline::new(Beat::new(0.0), Beat::new(0.0), 0))),
            2
        );
        assert_eq!(
            bit(t.with_seconds(SecondsTimeline::new(Seconds::new(0.0)))),
            4
        );
        assert_eq!(bit(t.with_time_signature(signature(1, 1))), 8);
        assert_eq!(bit(t.with_playing(true)), 16);
        assert_eq!(bit(t.with_recording(true)), 32);
        assert_eq!(bit(t.with_loop_active(true)), 64);
        assert_eq!(bit(t.with_within_pre_roll(true)), 128);
    }

    #[test]
    fn a_position_rounds_to_the_nearest_unit_and_the_smallest_unit_and_a_negative_one_are_exact() {
        let at = |beats: f64| {
            sent(&Transport::default().with_beats(BeatsTimeline::new(
                Beat::new(beats),
                Beat::new(0.0),
                0,
            )))
            .unwrap()
            .song_pos_beats
        };
        let unit = 1.0 / FACTOR as f64;
        assert_eq!(at(unit), 1);
        assert_eq!(at(0.4 * unit), 0);
        assert_eq!(at(0.6 * unit), 1);
        assert_eq!(at(-1.25), -5 << 29);
        // 2^32 - 1 beats is the largest whole count that is far from the `i64` edge, and exact.
        assert_eq!(at(f64::from(u32::MAX)), i64::from(u32::MAX) << 31);
    }

    #[test]
    fn a_position_that_does_not_fit_or_is_not_a_number_is_refused_never_saturated() {
        for beats in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            4_294_967_296.0,
            -4_294_967_297.0,
            1e300,
        ] {
            let t = Transport::default().with_beats(BeatsTimeline::new(
                Beat::new(beats),
                Beat::new(0.0),
                0,
            ));
            assert!(
                matches!(sent(&t), Err(TransportError::Time(_))),
                "beats {beats}"
            );
            let t = Transport::default().with_beats(BeatsTimeline::new(
                Beat::new(0.0),
                Beat::new(beats),
                0,
            ));
            assert!(
                matches!(sent(&t), Err(TransportError::Time(_))),
                "bar start {beats}"
            );
            let t = Transport::default().with_seconds(SecondsTimeline::new(Seconds::new(beats)));
            assert!(
                matches!(sent(&t), Err(TransportError::Time(_))),
                "seconds {beats}"
            );
        }
        // -2^32 beats is `i64::MIN` units, the one count the negative edge holds.
        let t =
            Transport::default().with_seconds(SecondsTimeline::new(Seconds::new(-4_294_967_296.0)));
        assert_eq!(sent(&t).unwrap().song_pos_seconds, i64::MIN);
    }

    #[test]
    fn a_loop_range_while_the_loop_is_not_active_is_refused() {
        let timeline = BeatsTimeline::new(Beat::new(0.0), Beat::new(0.0), 0);
        let beats = timeline.with_loop_range(range(Beat::new(1.0), Beat::new(2.0)));
        let seconds = SecondsTimeline::new(Seconds::new(0.0))
            .with_loop_range(range(Seconds::new(1.0), Seconds::new(2.0)));
        for t in [
            Transport::default().with_beats(beats),
            Transport::default().with_seconds(seconds),
        ] {
            assert_eq!(sent(&t).err(), Some(TransportError::LoopRangeWhileInactive));
            assert!(sent(&t.with_loop_active(true)).is_ok());
        }
        assert!(
            sent(&Transport::default().with_beats(timeline)).is_ok(),
            "no range, no loop needed"
        );
    }

    #[test]
    fn what_a_plugin_sends_is_read_exactly_and_sending_it_back_is_the_same_bytes() {
        let mut c = c_transport(0b1111_1111);
        c.song_pos_beats = 3 * FACTOR / 2 + 1;
        c.song_pos_seconds = -FACTOR / 4;
        c.tempo = 90.0;
        c.tempo_inc = 0.125;
        (c.loop_start_beats, c.loop_end_beats) = (FACTOR, 5 * FACTOR);
        (c.loop_start_seconds, c.loop_end_seconds) = (0, 3 * FACTOR);
        c.bar_start = 3 * FACTOR;
        c.bar_number = 1;
        (c.tsig_num, c.tsig_denom) = (6, 8);
        let t = transport_from_c(&c).unwrap();
        let beats = t.beats.unwrap();
        // An `f64` holds `raw / 2^31` exactly for a count of at most 2^53.
        assert_eq!(
            beats.position,
            Beat::new((3 * FACTOR / 2 + 1) as f64 / FACTOR as f64)
        );
        assert_eq!(beats.bar_start, Beat::new(3.0));
        assert_eq!(
            beats.loop_range,
            Some(range(Beat::new(1.0), Beat::new(5.0)))
        );
        assert_eq!(t.seconds.unwrap().position, Seconds::new(-0.25));
        assert_eq!(
            t.seconds.unwrap().loop_range,
            Some(range(Seconds::new(0.0), Seconds::new(3.0)))
        );
        assert_eq!(t.tempo.unwrap().bpm, Bpm::new(90.0).unwrap());
        assert_eq!(t.tempo.unwrap().increment.get(), 0.125);
        assert_eq!(t.time_signature, Some(signature(6, 8)));
        assert!(t.playing && t.recording && t.loop_active && t.within_pre_roll);
        let back = transport_to_c(c.header.time, EventFlags::empty(), &t).unwrap();
        assert_eq!(back.flags, c.flags);
        assert_eq!(
            [
                back.song_pos_beats,
                back.song_pos_seconds,
                back.loop_start_beats,
                back.loop_end_beats
            ],
            [
                c.song_pos_beats,
                c.song_pos_seconds,
                c.loop_start_beats,
                c.loop_end_beats
            ]
        );
        assert_eq!(
            (back.tempo, back.tempo_inc, back.bar_start),
            (c.tempo, c.tempo_inc, c.bar_start)
        );
        assert_eq!(transport_from_c(&back), Some(t));
        assert_eq!(transport_from_c(&sent(&full()).unwrap()), Some(full()));
    }

    #[test]
    fn a_count_past_two_to_the_53_is_refused_and_two_to_the_53_is_read_exactly() {
        let edge = 1i64 << 53;
        let mut c = c_transport(2);
        c.song_pos_beats = edge;
        assert_eq!(
            transport_from_c(&c).unwrap().beats.unwrap().position,
            Beat::new(edge as f64 / FACTOR as f64)
        );
        c.song_pos_beats = -edge;
        assert!(transport_from_c(&c).is_some());
        for raw in [edge + 1, -edge - 1, i64::MAX, i64::MIN] {
            let mut c = c_transport(2);
            c.song_pos_beats = raw;
            assert!(transport_from_c(&c).is_none(), "song position {raw}");
            let mut c = c_transport(2);
            c.bar_start = raw;
            assert!(transport_from_c(&c).is_none(), "bar start {raw}");
            let mut c = c_transport(4);
            c.song_pos_seconds = raw;
            assert!(transport_from_c(&c).is_none(), "seconds {raw}");
            let mut c = c_transport(2 | 64);
            c.loop_end_beats = raw;
            assert!(transport_from_c(&c).is_none(), "loop end {raw}");
        }
    }

    #[test]
    fn a_flagged_field_outside_its_type_refuses_the_event() {
        for tempo in [0.0, -120.0, f64::NAN, f64::INFINITY] {
            let mut c = c_transport(1);
            c.tempo = tempo;
            assert!(transport_from_c(&c).is_none(), "tempo {tempo}");
        }
        for inc in [f64::NAN, f64::INFINITY] {
            let mut c = c_transport(1);
            (c.tempo, c.tempo_inc) = (120.0, inc);
            assert!(transport_from_c(&c).is_none(), "tempo_inc {inc}");
        }
        for (n, d) in [(0, 4), (4, 0), (0, 0)] {
            let mut c = c_transport(8);
            (c.tsig_num, c.tsig_denom) = (n, d);
            assert!(transport_from_c(&c).is_none(), "{n}/{d}");
        }
        let mut c = c_transport(2 | 64);
        (c.loop_start_beats, c.loop_end_beats) = (5 * FACTOR, FACTOR);
        assert!(transport_from_c(&c).is_none());
        let mut c = c_transport(4 | 64);
        (c.loop_start_seconds, c.loop_end_seconds) = (5 * FACTOR, FACTOR);
        assert!(transport_from_c(&c).is_none());
        let mut c = c_transport(8);
        (c.tsig_num, c.tsig_denom) = (u16::MAX, u16::MAX);
        assert_eq!(
            transport_from_c(&c).unwrap().time_signature,
            Some(signature(u16::MAX, u16::MAX))
        );
    }

    #[test]
    fn a_field_whose_flag_is_not_set_is_not_read() {
        let mut c = c_transport(16);
        c.tempo = f64::NAN;
        c.tempo_inc = f64::NAN;
        (c.tsig_num, c.tsig_denom) = (0, 0);
        c.song_pos_beats = i64::MAX;
        c.song_pos_seconds = i64::MIN;
        (c.loop_start_beats, c.loop_end_beats) = (5 * FACTOR, FACTOR);
        let t = transport_from_c(&c).unwrap();
        assert_eq!(t, Transport::default().with_playing(true));
        // A loop that is not active has no range, whatever the fields hold, and the timeline is still read.
        let mut c = c_transport(2 | 128);
        (c.loop_start_beats, c.loop_end_beats) = (5 * FACTOR, FACTOR);
        let t = transport_from_c(&c).unwrap();
        assert_eq!(t.beats.unwrap().loop_range, None);
        assert!(t.within_pre_roll && !t.loop_active);
        // A flag the header does not define is ignored.
        assert_eq!(
            transport_from_c(&c_transport(1 << 20)),
            Some(Transport::default())
        );
    }

    #[test]
    fn a_transport_event_is_decoded_from_its_bytes_and_a_refused_one_is_no_event() {
        let mut c = c_transport(1 | 16);
        c.tempo = 100.0;
        // SAFETY: `c` is a plain C struct; its bytes are readable.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&raw const c).cast::<u8>(),
                size_of::<clap_event_transport>(),
            )
        };
        let (_, _, decoded) = decode_bytes(bytes).unwrap();
        let Decoded::Plain(EventBody::Transport(t)) = decoded else {
            panic!("a transport")
        };
        assert_eq!(
            t,
            Transport::default()
                .with_playing(true)
                .with_tempo(Tempo::new(Bpm::new(100.0).unwrap()))
        );
        c.tempo = 0.0;
        // SAFETY: as above.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&raw const c).cast::<u8>(),
                size_of::<clap_event_transport>(),
            )
        };
        assert!(decode_bytes(bytes).is_none());
    }
}

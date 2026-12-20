//! Process-time objects the plugin keeps (`ext::RETAIN`), and the calls it makes on them after `process`.

use std::sync::atomic::{AtomicUsize, Ordering};

use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kNoteOnEvent;
use tutti_vst3_sys::Steinberg::Vst::{
    Event, IEventList, IEventListTrait, IParamValueQueue, IParamValueQueueTrait, IParameterChanges,
    IParameterChangesTrait, NoteOnEvent, ProcessData,
};
use tutti_vst3_sys::Steinberg::kInvalidArgument;

use crate::com::{raw_add_ref, raw_release};
use crate::record::{Record, kind, make, push, push_record, push_rt};

/// The kinds of `tutti_test_retained_call`. Each calls the kept object it names and answers (and records in
/// a `RETAINED_CALL`: `a` the kind, `b` the answer, `c` 1 if a returned pointer was non-null, `x` and `y`
/// values read) the count or `tresult` it got, or 1 or 0 for a pointer that is or is not null. `NO_RETAINED`
/// answers a call whose object was not kept.
pub mod retained {
    /// `inputParameterChanges->getParameterCount()`.
    pub const IN_CHANGES_COUNT: u32 = 1;
    /// `inputParameterChanges->getParameterData(a)`; `c` and the answer: the pointer is non-null.
    pub const IN_CHANGES_GET: u32 = 2;
    /// `inputParameterChanges->addParameterData(&a, &index)`; `c` and the answer: the pointer is non-null.
    pub const IN_CHANGES_ADD: u32 = 3;
    /// `outputParameterChanges->getParameterCount()`.
    pub const OUT_CHANGES_COUNT: u32 = 4;
    /// `outputParameterChanges->getParameterData(a)`.
    pub const OUT_CHANGES_GET: u32 = 5;
    /// `outputParameterChanges->addParameterData(&a, &index)`.
    pub const OUT_CHANGES_ADD: u32 = 6;
    /// `inputEvents->getEventCount()`.
    pub const IN_EVENTS_COUNT: u32 = 7;
    /// `inputEvents->getEvent(a, &e)`; the answer is the `tresult`; `x` the event's type, `y` its offset.
    pub const IN_EVENTS_GET: u32 = 8;
    /// `inputEvents->addEvent(note on, pitch 60)`; the answer is the `tresult`.
    pub const IN_EVENTS_ADD: u32 = 9;
    /// `outputEvents->getEventCount()`.
    pub const OUT_EVENTS_COUNT: u32 = 10;
    /// `outputEvents->getEvent(a, &e)`.
    pub const OUT_EVENTS_GET: u32 = 11;
    /// `outputEvents->addEvent(note on, pitch 60)`.
    pub const OUT_EVENTS_ADD: u32 = 12;
    /// `queue->getParameterId()` of the first input queue; the answer is the id.
    pub const QUEUE_ID: u32 = 13;
    /// `queue->getPointCount()`.
    pub const QUEUE_COUNT: u32 = 14;
    /// `queue->getPoint(a, &offset, &value)`; the answer is the `tresult`; `x` the offset, `y` the value.
    pub const QUEUE_GET_POINT: u32 = 15;
    /// `queue->addPoint(a, 0.5, &index)`; the answer is the `tresult`; `x` the index written.
    pub const QUEUE_ADD_POINT: u32 = 16;
    /// The answer of a call whose object was not kept (no `process` ran with `ext::RETAIN`, or it was
    /// over-released), or whose kind is not one of these.
    pub const NO_RETAINED: i32 = i32::MIN + 5;
}

/// The kept objects: input changes, output changes, input events, output events, the first input queue.
static KEPT: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

/// The objects `hold_kept` took an extra reference to, which nothing gives back: calls reach them after the
/// plugin is gone.
static HELD: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

/// Takes one more reference to each kept object and never releases it: a plugin that keeps a pointer past its
/// own end. The held objects answer `tutti_test_retained_call` when nothing is kept.
pub(crate) fn hold_kept() -> u32 {
    let mut n = 0;
    for (k, held) in KEPT.iter().zip(&HELD) {
        let p = k.load(Ordering::SeqCst);
        if p != 0 {
            // SAFETY: `p` is a kept object: a reference of the plugin's keeps it alive.
            unsafe { raw_add_ref(p as *mut _) };
            held.store(p, Ordering::SeqCst);
            n += 1;
        }
    }
    n
}

/// The four process-time objects and the first queue of this block, kept (`addRef`) in place of the last
/// block's.
pub(crate) unsafe fn keep(d: &ProcessData) {
    let mut first_queue = 0usize;
    if let Some(c) = ComRef::from_raw(d.inputParameterChanges)
        && c.getParameterCount() > 0
    {
        first_queue = c.getParameterData(0) as usize;
    }
    let ptrs = [
        d.inputParameterChanges as usize,
        d.outputParameterChanges as usize,
        d.inputEvents as usize,
        d.outputEvents as usize,
        first_queue,
    ];
    for (i, &p) in ptrs.iter().enumerate() {
        if p == 0 {
            continue;
        }
        raw_add_ref(p as *mut _);
        let old = KEPT[i].swap(p, Ordering::SeqCst);
        if old != 0 {
            raw_release(old as *mut _);
        }
        push_rt(kind::RETAINED, i as i64, p as i64, 0, 0.0, 0.0);
    }
}

/// Releases what is kept (the one reference each `keep` took).
pub(crate) fn release_all() {
    for k in &KEPT {
        let p = k.swap(0, Ordering::SeqCst);
        if p != 0 {
            // SAFETY: `p` is an object `keep` took a reference to; it lives until the host frees its
            // process-time objects, which is after the plugin object is dropped.
            unsafe { raw_release(p as *mut _) };
        }
    }
}

/// Releases each kept object `extra + 1` times: its own reference and `extra` it does not own.
pub(crate) fn over_release(extra: u32) {
    let mut n = 0;
    for k in &KEPT {
        let p = k.swap(0, Ordering::SeqCst);
        if p != 0 {
            n += 1;
            for _ in 0..=extra {
                // SAFETY: as in `release_all`; the extra releases are the point of the call.
                unsafe { raw_release(p as *mut _) };
            }
        }
    }
    push(kind::OVER_RELEASED, i64::from(extra), n, 0, 0.0, 0.0);
}

/// Releases the four objects once without owning that reference (`fault::OVER_RELEASE_IN_PROCESS`).
pub(crate) unsafe fn over_release_now(d: &ProcessData) {
    for p in [
        d.inputParameterChanges as usize,
        d.outputParameterChanges as usize,
        d.inputEvents as usize,
        d.outputEvents as usize,
    ] {
        if p != 0 {
            raw_release(p as *mut _);
        }
    }
}

/// Asks the input event list for `IEventList` and releases the answer (`fault::QUERY_IN_PROCESS`).
pub(crate) unsafe fn query_release_now(d: &ProcessData) {
    use tutti_vst3_sys::Steinberg::FUnknown;
    use tutti_vst3_sys::Steinberg::Vst::IEventList_iid;
    let p = d.inputEvents as *mut FUnknown;
    if p.is_null() {
        return;
    }
    let mut obj: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `p` is the host's live event list; the answer, if any, is a reference this call owns.
    unsafe {
        ((*(*p).vtbl).queryInterface)(p, &IEventList_iid, &mut obj);
        raw_release(obj);
    }
}

fn note_on() -> Event {
    // SAFETY: `Event` is plain integers, floats and pointers: all-zero is a valid value.
    let mut e: Event = unsafe { std::mem::zeroed() };
    e.r#type = kNoteOnEvent as u16;
    e.__field0.noteOn = NoteOnEvent {
        channel: 0,
        pitch: 60,
        tuning: 0.0,
        velocity: 0.8,
        length: 0,
        noteId: -1,
    };
    e
}

fn done(kind_: u32, b: i64, c: i64, x: f64, y: f64, out: *mut Record) -> i32 {
    let r = make(kind::RETAINED_CALL, i64::from(kind_), b, c, x, y);
    push_record(r);
    if !out.is_null() {
        // SAFETY: the caller passes a place for a record.
        unsafe { out.write(r) };
    }
    b as i32
}

/// Calls the kept object `kind_` names. See [`retained`].
pub(crate) unsafe fn call(kind_: u32, a: i64, out: *mut Record) -> i32 {
    let slot = match kind_ {
        1..=3 => 0,
        4..=6 => 1,
        7..=9 => 2,
        10..=12 => 3,
        13..=16 => 4,
        _ => 5,
    };
    let p = KEPT.get(slot).map_or(0, |k| k.load(Ordering::SeqCst));
    let p = if p == 0 {
        HELD.get(slot).map_or(0, |k| k.load(Ordering::SeqCst))
    } else {
        p
    };
    if p == 0 {
        done(kind_, i64::from(retained::NO_RETAINED), 0, 0.0, 0.0, out);
        return retained::NO_RETAINED;
    }
    match kind_ {
        1 | 4 => {
            let c = ComRef::<IParameterChanges>::from_raw_unchecked(p as *mut _);
            done(kind_, i64::from(c.getParameterCount()), 0, 0.0, 0.0, out)
        }
        2 | 5 => {
            let c = ComRef::<IParameterChanges>::from_raw_unchecked(p as *mut _);
            let q = c.getParameterData(a as i32);
            done(
                kind_,
                i64::from(!q.is_null()),
                i64::from(!q.is_null()),
                0.0,
                0.0,
                out,
            )
        }
        3 | 6 => {
            let c = ComRef::<IParameterChanges>::from_raw_unchecked(p as *mut _);
            let id = a as u32;
            let mut index = -1i32;
            let q = c.addParameterData(&id, &mut index);
            done(
                kind_,
                i64::from(!q.is_null()),
                i64::from(!q.is_null()),
                f64::from(index),
                0.0,
                out,
            )
        }
        7 | 10 => {
            let l = ComRef::<IEventList>::from_raw_unchecked(p as *mut _);
            done(kind_, i64::from(l.getEventCount()), 0, 0.0, 0.0, out)
        }
        8 | 11 => {
            let l = ComRef::<IEventList>::from_raw_unchecked(p as *mut _);
            let mut e = note_on();
            e.r#type = u16::MAX - 1;
            let r = l.getEvent(a as i32, &mut e);
            done(
                kind_,
                i64::from(r),
                0,
                f64::from(e.r#type),
                f64::from(e.sampleOffset),
                out,
            )
        }
        9 | 12 => {
            let l = ComRef::<IEventList>::from_raw_unchecked(p as *mut _);
            let mut e = note_on();
            done(kind_, i64::from(l.addEvent(&mut e)), 0, 0.0, 0.0, out)
        }
        13..=16 => {
            let q = ComRef::<IParamValueQueue>::from_raw_unchecked(p as *mut _);
            match kind_ {
                13 => done(kind_, i64::from(q.getParameterId()), 0, 0.0, 0.0, out),
                14 => done(kind_, i64::from(q.getPointCount()), 0, 0.0, 0.0, out),
                15 => {
                    let (mut offset, mut value) = (-1i32, f64::NAN);
                    let r = q.getPoint(a as i32, &mut offset, &mut value);
                    done(kind_, i64::from(r), 0, f64::from(offset), value, out)
                }
                _ => {
                    let mut index = -1i32;
                    let r = q.addPoint(a as i32, 0.5, &mut index);
                    done(kind_, i64::from(r), 0, f64::from(index), 0.0, out)
                }
            }
        }
        _ => {
            done(kind_, i64::from(kInvalidArgument), 0, 0.0, 0.0, out);
            retained::NO_RETAINED
        }
    }
}

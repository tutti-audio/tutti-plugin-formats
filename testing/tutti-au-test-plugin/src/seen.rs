#![expect(missing_docs, reason = "the fields are named by what they are")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// What a unit was told while it rendered. Offsets count from the block's first frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen {
    /// A block without audio was rendered.
    Block { sample_time: f64, frames: u32 },
    /// A parameter changes.
    Parameter {
        address: u64,
        offset: i64,
        ramp: u32,
        value: f32,
    },
    /// A MIDI message, in MIDI 2.0 packets for the version 3 units and as three bytes for the version 2 unit.
    Midi {
        offset: i64,
        cable: u8,
        words: [u32; 4],
    },
    /// The host's musical context: tempo, top and bottom of the time signature, beat, samples to the next beat,
    /// downbeat.
    Context(f64, f64, isize, f64, isize, f64),
    /// The host's transport: flags, position, cycle.
    Transport(usize, f64, f64, f64),
}

const CAPACITY: usize = 256;
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

fn list() -> MutexGuard<'static, Vec<Seen>> {
    SEEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes room, so that a render does not allocate.
pub(crate) fn reserve() {
    list().reserve(CAPACITY);
}

pub(crate) fn see(seen: Seen) {
    let mut list = list();
    if list.len() < CAPACITY {
        list.push(seen);
    }
}

/// Everything seen since the last call.
pub fn take_seen() -> Vec<Seen> {
    let mut list = list();
    let seen = list.clone();
    list.clear();
    seen
}

static ASKS_TRANSPORT: AtomicBool = AtomicBool::new(true);

/// Whether the music units ask for the host's transport in each block, as they do at first.
pub fn set_asks_transport(asks: bool) {
    ASKS_TRANSPORT.store(asks, Ordering::Relaxed);
}

pub(crate) fn asks_transport() -> bool {
    ASKS_TRANSPORT.load(Ordering::Relaxed)
}

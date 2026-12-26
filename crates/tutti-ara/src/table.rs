//! Host refs and the tables behind them.
//!
//! The plug-in hands a host ref back in every callback and calls on any thread, so a host ref is a
//! **key that is looked up**, never a pointer that is dereferenced:
//! `kind:8 | generation:24 | slot:32`. The kind rejects a source ref used as a region ref, the
//! generation rejects a ref of an object that has been destroyed (a slot is reused with the
//! generation bumped, and **retired** when the generation would wrap), and generations start at 1
//! so a null ref (or the `-1` placeholder) never names a slot. A forged ref can name only a live
//! object of the same kind in the same controller: it cannot reach freed memory.

use std::collections::HashMap;
use std::hash::Hash;

/// The kinds a host ref can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    MusicalContext = 1,
    RegionSequence = 2,
    AudioSource = 3,
    AudioModification = 4,
    PlaybackRegion = 5,
    AudioReader = 6,
    /// A reader of host content the app made for the plug-in.
    ContentReader = 7,
    ControllerAudio = 0x11,
    ControllerArchiving = 0x12,
    ControllerContent = 0x13,
    ControllerModelUpdate = 0x14,
    ControllerPlayback = 0x15,
    /// The archive of a `store` or `restore` in progress: the generation of the archive slot.
    Archive = 0x16,
}

impl Kind {
    fn from_raw(raw: u8) -> Option<Self> {
        Some(match raw {
            1 => Self::MusicalContext,
            2 => Self::RegionSequence,
            3 => Self::AudioSource,
            4 => Self::AudioModification,
            5 => Self::PlaybackRegion,
            6 => Self::AudioReader,
            7 => Self::ContentReader,
            0x11 => Self::ControllerAudio,
            0x12 => Self::ControllerArchiving,
            0x13 => Self::ControllerContent,
            0x14 => Self::ControllerModelUpdate,
            0x15 => Self::ControllerPlayback,
            0x16 => Self::Archive,
            _ => return None,
        })
    }
}

/// The largest generation a slot goes through before it is retired.
pub(crate) const MAX_GENERATION: u32 = 0x00FF_FFFF;

/// The largest generation of a reader slot: a reader's ref also holds its format (see
/// [`reader_ref`]).
pub(crate) const READER_MAX_GENERATION: u32 = 0x7FFF;

/// The host ref of an audio reader: `kind:8 | channels:8 | use64:1 | generation:15 | slot:32`.
///
/// A reader's ref carries the two facts a read needs to fill its buffers with silence (the channel
/// count and the sample width), so that a read that names a reader or a controller that is gone is
/// still answered the way the header asks: `kARAFalse` with silence in the buffers.
pub(crate) fn reader_ref(handle: Handle, channels: u8, use_64_bit: bool) -> usize {
    (usize::from(Kind::AudioReader as u8) << 56)
        | (usize::from(channels) << 48)
        | (usize::from(use_64_bit) << 47)
        | ((handle.generation as usize) << 32)
        | handle.slot as usize
}

/// What a reader ref says of itself, whether or not the reader is alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReaderRef {
    pub(crate) handle: Handle,
    pub(crate) channels: u8,
    pub(crate) use_64_bit: bool,
}

pub(crate) fn decode_reader(raw: usize) -> Option<ReaderRef> {
    if Kind::from_raw((raw >> 56) as u8)? != Kind::AudioReader {
        return None;
    }
    let generation = ((raw >> 32) & READER_MAX_GENERATION as usize) as u32;
    (generation != 0).then_some(ReaderRef {
        handle: Handle {
            slot: raw as u32,
            generation,
        },
        channels: (raw >> 48) as u8,
        use_64_bit: (raw >> 47) & 1 == 1,
    })
}

/// The place of an entry in a table: a slot and the generation the slot had when the entry was
/// made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Handle {
    pub(crate) slot: u32,
    pub(crate) generation: u32,
}

impl Handle {
    /// The host ref of this handle for `kind`.
    pub(crate) fn encode(self, kind: Kind) -> usize {
        (usize::from(kind as u8) << 56) | ((self.generation as usize) << 32) | self.slot as usize
    }

    /// The kind and handle a host ref names, or `None` for a ref that names nothing (null, `-1`, an
    /// unknown kind, generation 0).
    pub(crate) fn decode(raw: usize) -> Option<(Kind, Self)> {
        let kind = Kind::from_raw((raw >> 56) as u8)?;
        let generation = ((raw >> 32) & MAX_GENERATION as usize) as u32;
        (generation != 0).then_some((
            kind,
            Self {
                slot: raw as u32,
                generation,
            },
        ))
    }

    /// The handle of `raw` when it names a `kind`.
    pub(crate) fn decode_kind(raw: usize, kind: Kind) -> Option<Self> {
        Self::decode(raw).and_then(|(found, handle)| (found == kind).then_some(handle))
    }
}

struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// A table of entries with generation-checked handles. An entry never moves, a destroyed entry's
/// handle stays dead and a slot whose generation would wrap is retired.
pub(crate) struct Slab<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    max_generation: u32,
}

impl<T> Slab<T> {
    pub(crate) const fn new() -> Self {
        Self::with_max_generation(MAX_GENERATION)
    }

    pub(crate) const fn with_max_generation(max_generation: u32) -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            max_generation,
        }
    }

    pub(crate) fn insert(&mut self, value: T) -> Handle {
        if let Some(slot) = self.free.pop() {
            let entry = &mut self.slots[slot as usize];
            entry.value = Some(value);
            return Handle {
                slot,
                generation: entry.generation,
            };
        }
        let slot = u32::try_from(self.slots.len()).expect("a table holds fewer than 2^32 entries");
        self.slots.push(Slot {
            generation: 1,
            value: Some(value),
        });
        Handle {
            slot,
            generation: 1,
        }
    }

    /// The slot the next [`insert`](Self::insert) takes.
    pub(crate) fn next_slot(&self) -> u32 {
        self.free.last().copied().unwrap_or_else(|| {
            u32::try_from(self.slots.len()).expect("a table holds fewer than 2^32 entries")
        })
    }

    pub(crate) fn get(&self, handle: Handle) -> Option<&T> {
        let slot = self.slots.get(handle.slot as usize)?;
        (slot.generation == handle.generation)
            .then_some(slot.value.as_ref())
            .flatten()
    }

    pub(crate) fn get_mut(&mut self, handle: Handle) -> Option<&mut T> {
        let slot = self.slots.get_mut(handle.slot as usize)?;
        (slot.generation == handle.generation)
            .then_some(slot.value.as_mut())
            .flatten()
    }

    /// Takes the entry out and bumps the slot's generation, so every handle of it is dead.
    pub(crate) fn remove(&mut self, handle: Handle) -> Option<T> {
        let slot = self.slots.get_mut(handle.slot as usize)?;
        if slot.generation != handle.generation {
            return None;
        }
        let value = slot.value.take()?;
        slot.generation += 1;
        if slot.generation <= self.max_generation {
            self.free.push(handle.slot);
        }
        Some(value)
    }

    /// Removes (bumping each generation) and returns the entries `test` accepts.
    pub(crate) fn drain_where(&mut self, mut test: impl FnMut(&T) -> bool) -> Vec<T> {
        let mut taken = Vec::new();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.value.as_ref().is_some_and(&mut test) {
                taken.extend(slot.value.take());
                slot.generation += 1;
                if slot.generation <= self.max_generation {
                    self.free
                        .push(u32::try_from(index).expect("a table holds fewer than 2^32 entries"));
                }
            }
        }
        taken
    }

    /// The entries that are in the table now.
    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| slot.value.as_ref())
    }
}

/// Where an object stands: its host ref is live from before the plug-in's create call, so a
/// callback made from inside it resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// The create call is running: the plug-in's ref is not known yet.
    Creating,
    /// The create call returned.
    Live,
    /// The destroy call is running: the plug-in is tearing down what it holds.
    Destroying,
}

/// One object of a table: the app's id, the plug-in's ref and what the binding tracks of it.
pub(crate) struct Entry<I, M> {
    pub(crate) id: I,
    pub(crate) state: State,
    /// The plug-in's ref (`ARA_REF`), as a pointer-sized value; 0 until the create call returns.
    pub(crate) plugin_ref: usize,
    pub(crate) meta: M,
}

/// The objects of one kind: a slab and the map from the app's id to the handle.
pub(crate) struct ObjectTable<I, M> {
    slab: Slab<Entry<I, M>>,
    ids: HashMap<I, Handle>,
}

impl<I: Copy + Eq + Hash, M> ObjectTable<I, M> {
    pub(crate) fn new() -> Self {
        Self {
            slab: Slab::new(),
            ids: HashMap::new(),
        }
    }

    /// Reserves `id` in the `Creating` state, or `None` when the table holds it.
    pub(crate) fn reserve(&mut self, id: I, meta: M) -> Option<Handle> {
        if self.ids.contains_key(&id) {
            return None;
        }
        let handle = self.slab.insert(Entry {
            id,
            state: State::Creating,
            plugin_ref: 0,
            meta,
        });
        self.ids.insert(id, handle);
        Some(handle)
    }

    /// The create call returned `plugin_ref`.
    pub(crate) fn commit(&mut self, handle: Handle, plugin_ref: usize) {
        if let Some(entry) = self.slab.get_mut(handle) {
            entry.plugin_ref = plugin_ref;
            entry.state = State::Live;
        }
    }

    /// Takes the entry out (a failed create, or the end of a destroy): its handle is dead
    /// afterwards.
    pub(crate) fn remove(&mut self, handle: Handle) -> Option<Entry<I, M>> {
        let entry = self.slab.remove(handle)?;
        self.ids.remove(&entry.id);
        Some(entry)
    }

    /// The slot the next reserved entry takes.
    pub(crate) fn next_slot(&self) -> u32 {
        self.slab.next_slot()
    }

    pub(crate) fn handle_of(&self, id: I) -> Option<Handle> {
        self.ids.get(&id).copied()
    }

    /// The entry of `id`, whatever its state.
    pub(crate) fn find(&self, id: I) -> Option<(Handle, &Entry<I, M>)> {
        let handle = self.handle_of(id)?;
        Some((handle, self.slab.get(handle)?))
    }

    /// The live entry of `id`.
    pub(crate) fn live(&self, id: I) -> Option<(Handle, &Entry<I, M>)> {
        self.find(id)
            .filter(|(_, entry)| entry.state == State::Live)
    }

    pub(crate) fn live_mut(&mut self, id: I) -> Option<(Handle, &mut Entry<I, M>)> {
        let handle = self.handle_of(id)?;
        let entry = self.slab.get_mut(handle)?;
        (entry.state == State::Live).then_some((handle, entry))
    }

    pub(crate) fn get(&self, handle: Handle) -> Option<&Entry<I, M>> {
        self.slab.get(handle)
    }

    pub(crate) fn get_mut(&mut self, handle: Handle) -> Option<&mut Entry<I, M>> {
        self.slab.get_mut(handle)
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &Entry<I, M>> {
        self.slab.values()
    }

    /// Empties the table and returns the plug-in refs of the entries the plug-in knows (a ref of 0
    /// is an entry whose create call never returned).
    pub(crate) fn take_all(&mut self) -> Vec<usize> {
        let handles: Vec<Handle> = self.ids.drain().map(|(_, handle)| handle).collect();
        handles
            .into_iter()
            .filter_map(|handle| self.slab.remove(handle))
            .map(|entry| entry.plugin_ref)
            .filter(|plugin_ref| *plugin_ref != 0)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ref_round_trips_and_rejects_the_wrong_kind() {
        let handle = Handle {
            slot: 7,
            generation: 3,
        };
        let raw = handle.encode(Kind::AudioSource);
        assert_eq!(Handle::decode(raw), Some((Kind::AudioSource, handle)));
        assert_eq!(Handle::decode_kind(raw, Kind::AudioSource), Some(handle));
        assert_eq!(Handle::decode_kind(raw, Kind::PlaybackRegion), None);
    }

    #[test]
    fn null_minus_one_and_generation_zero_name_nothing() {
        assert_eq!(Handle::decode(0), None);
        assert_eq!(Handle::decode(usize::MAX), None);
        let zero = Handle {
            slot: 4,
            generation: 0,
        };
        assert_eq!(Handle::decode(zero.encode(Kind::AudioSource)), None);
    }

    #[test]
    fn a_destroyed_entry_leaves_a_dead_handle_and_the_slot_is_reused() {
        let mut slab = Slab::new();
        let old = slab.insert("a");
        assert_eq!(slab.remove(old), Some("a"));
        assert_eq!(slab.get(old), None);
        let new = slab.insert("b");
        assert_eq!(new.slot, old.slot);
        assert_eq!(new.generation, old.generation + 1);
        assert_eq!(slab.get(old), None);
        assert_eq!(slab.get(new), Some(&"b"));
        assert_eq!(slab.remove(old), None);
    }

    #[test]
    fn a_slot_whose_generation_would_wrap_is_retired() {
        let mut slab = Slab::with_max_generation(2);
        let first = slab.insert(1);
        slab.remove(first);
        let second = slab.insert(2);
        assert_eq!(
            (second.slot, second.generation),
            (first.slot, 2),
            "the slot is reused while generations remain"
        );
        slab.remove(second);
        // Generation 3 would pass the maximum: the slot is retired, a new entry takes a new slot.
        let third = slab.insert(3);
        assert_ne!(third.slot, first.slot);
        assert_eq!(slab.get(first), None);
        assert_eq!(slab.get(second), None);
        assert_eq!(slab.values().count(), 1);
    }

    #[test]
    fn a_table_refuses_a_duplicate_id_and_frees_it_after_removal() {
        let mut table: ObjectTable<u32, ()> = ObjectTable::new();
        let handle = table.reserve(5, ()).unwrap();
        assert!(table.reserve(5, ()).is_none());
        assert!(
            table.live(5).is_none(),
            "an entry is not live until its create returns"
        );
        table.commit(handle, 0x77);
        assert_eq!(table.live(5).unwrap().1.plugin_ref, 0x77);
        assert!(table.remove(handle).is_some());
        assert!(table.find(5).is_none());
        assert!(table.reserve(5, ()).is_some());
    }
}

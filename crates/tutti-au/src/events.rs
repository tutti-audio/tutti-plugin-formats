use std::fmt;

use tutti_events::{Events, Timed};
use tutti_ump::Ump;
use tutti_units::{Losses, Samples};

/// The address of a parameter (`AUParameterAddress`), by which a unit is told of a change.
///
/// Apple does not promise that a unit keeps a parameter's address from one version to the next, so a host saves a
/// parameter's [key path](crate::Parameter::key_path) and looks the address up.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParameterAddress(u64);

impl ParameterAddress {
    /// The address with Apple's number.
    #[must_use]
    pub const fn new(address: u64) -> Self {
        Self(address)
    }

    /// Apple's number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ParameterAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}

impl fmt::Debug for ParameterAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ParameterAddress({self})")
    }
}

/// What a unit is told at a frame of a block.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Event {
    /// A parameter changes.
    Parameter(ParameterEvent),
    /// A MIDI message arrives.
    Midi(MidiEvent),
}

/// A change of one parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParameterEvent {
    /// The parameter.
    pub address: ParameterAddress,
    /// Its new value, in the parameter's own range; at the end of the ramp, if there is one.
    pub value: f32,
    /// How long the parameter takes to get there, which may be past the end of the block; zero for at once. A
    /// parameter without [`CAN_RAMP`](crate::ParameterFlags::CAN_RAMP) ignores a change that has a ramp.
    pub ramp: Samples,
}

/// A MIDI message to or from a unit.
///
/// The system translates between MIDI 1.0 and 2.0: a unit gets the protocol it asks for, whichever is sent, and
/// what a unit sends always arrives as MIDI 2.0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MidiEvent {
    /// The virtual cable.
    pub cable: u8,
    /// The message. A System Exclusive message longer than a packet is sent as several, in order.
    pub packet: Ump,
}

impl From<ParameterEvent> for Event {
    fn from(event: ParameterEvent) -> Self {
        Self::Parameter(event)
    }
}

impl From<MidiEvent> for Event {
    fn from(event: MidiEvent) -> Self {
        Self::Midi(event)
    }
}

/// The MIDI a unit sent during one block, in memory allocated once.
///
/// [`Processor::process`](crate::Processor::process) empties it and fills it again.
pub struct OutEvents {
    items: Vec<Timed<MidiEvent>>,
    capacity: usize,
    frames: Samples,
    losses: Losses,
}

impl OutEvents {
    /// Room for `capacity` events in a block.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: Vec::with_capacity(capacity),
            capacity,
            frames: Samples::ZERO,
            losses: Losses::ZERO,
        }
    }

    /// The events of the last block, in the order of their frames.
    #[must_use]
    pub fn events(&self) -> Events<'_, MidiEvent> {
        // `push` keeps them sorted and inside the block, so the list is always one.
        Events::new(&self.items, self.frames).unwrap_or_default()
    }

    /// How many events were lost since the list was made, for lack of room or because their time was in another
    /// block. The unit is told of each.
    #[must_use]
    pub fn losses(&self) -> Losses {
        self.losses
    }

    pub(crate) fn begin(&mut self, frames: Samples) {
        self.items.clear();
        self.frames = frames;
    }

    /// Adds an event behind those of the same frame. A unit may send them in any order: Apple states none.
    pub(crate) fn push(&mut self, event: Timed<MidiEvent>) -> bool {
        let fits = self.items.len() < self.capacity && event.offset < self.frames;
        if fits {
            let at = self
                .items
                .partition_point(|earlier| earlier.offset <= event.offset);
            self.items.insert(at, event);
        }
        fits
    }

    pub(crate) fn lose_one(&mut self) {
        self.losses += Losses::refused(1);
    }
}

impl fmt::Debug for OutEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutEvents")
            .field("events", &self.events())
            .field("losses", &self.losses)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(offset: usize, cable: u8) -> Timed<MidiEvent> {
        let packet = Ump::default();
        Timed::new(Samples::new(offset), MidiEvent { cable, packet })
    }

    #[test]
    fn events_are_kept_in_order_and_inside_the_block() {
        let mut out = OutEvents::with_capacity(3);
        out.begin(Samples::new(8));
        let kept =
            [(5, 0), (2, 1), (8, 2), (5, 3), (0, 4)].map(|(at, cable)| out.push(event(at, cable)));
        assert_eq!(kept, [true, true, false, true, false]);
        // The two of frame 5 stay in the order they came.
        let cables: Vec<_> = out.events().iter().map(|event| event.value.cable).collect();
        assert_eq!(cables, [1, 0, 3]);
        out.begin(Samples::new(8));
        assert!(out.events().is_empty());
    }
}

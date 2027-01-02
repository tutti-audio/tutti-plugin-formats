use std::fmt;

use tutti_events::{Events, Timed};
use tutti_ump::Ump;
use tutti_units::{Losses, Samples};

/// The number that names a parameter in a change sent to a unit (`AUParameterAddress`).
///
/// Apple does not promise that a unit keeps a parameter's address from one version to the next. So
/// save a parameter's [key path](crate::Parameter::key_path) and look the address up.
///
/// # Examples
///
/// `Display` writes the address in hexadecimal:
///
/// ```
/// use tutti_au::ParameterAddress;
///
/// let address = ParameterAddress::new(11);
/// assert_eq!(address.get(), 11);
/// assert_eq!(address.to_string(), "0xb");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParameterAddress(u64);

impl ParameterAddress {
    /// Creates the address with Apple's number.
    ///
    /// See [`ParameterAddress`] for an example.
    #[must_use]
    pub const fn new(address: u64) -> Self {
        Self(address)
    }

    /// Returns Apple's number.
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

/// Something that happens to a unit at one frame of a block.
///
/// # Examples
///
/// A parameter change 100 frames into a block:
///
/// ```
/// use tutti_au::tutti_events::Timed;
/// use tutti_au::tutti_units::Samples;
/// use tutti_au::{Event, ParameterAddress, ParameterEvent};
///
/// let change = ParameterEvent {
///     address: ParameterAddress::new(0),
///     value: 50.0,
///     ramp: Samples::ZERO, // at once
/// };
/// let event = Timed::new(Samples::new(100), Event::from(change));
/// assert_eq!(event.offset.get(), 100);
/// ```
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
///
/// It is sent for one frame of a block. A unit may apply it at the block's start all the same, as
/// Apple's low-pass filter does.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParameterEvent {
    /// The parameter.
    pub address: ParameterAddress,
    /// Its new value, in the parameter's own range. With a ramp, it is the value at the ramp's end.
    pub value: f32,
    /// How long the parameter takes to get there; zero for at once.
    ///
    /// The ramp may go past the end of the block. A parameter without
    /// [`CAN_RAMP`](crate::ParameterFlags::CAN_RAMP) ignores a change that has a ramp.
    pub ramp: Samples,
}

/// A MIDI message to or from a unit, such as a note.
///
/// The system translates between MIDI 1.0 and 2.0. A unit gets the protocol it asks for, whichever
/// is sent, and what a unit sends always arrives as MIDI 2.0.
///
/// # Examples
///
/// The default message on the first cable:
///
/// ```
/// use tutti_au::{Event, MidiEvent};
///
/// let message = MidiEvent::default();
/// assert_eq!(message.cable, 0);
/// assert_eq!(Event::from(message), Event::Midi(message));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MidiEvent {
    /// The virtual cable: one of the separate MIDI connections a unit can have, counted from 0.
    pub cable: u8,
    /// The message, as a Universal MIDI Packet.
    ///
    /// A System Exclusive message longer than a packet is sent as several, in order.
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

/// The MIDI a unit sent during one block.
///
/// Its memory is allocated once, so it can be used on the audio thread. Give it to
/// [`Process::out_events`](crate::Process::out_events);
/// [`Processor::process`](crate::Processor::process) empties it and fills it again.
///
/// # Examples
///
/// Before any block it is empty:
///
/// ```
/// use tutti_au::OutEvents;
/// use tutti_au::tutti_units::Losses;
///
/// let out = OutEvents::with_capacity(64);
/// assert!(out.events().is_empty());
/// assert_eq!(out.losses(), Losses::ZERO);
/// ```
pub struct OutEvents {
    items: Vec<Timed<MidiEvent>>,
    capacity: usize,
    frames: Samples,
    losses: Losses,
}

impl OutEvents {
    /// Creates a list with room for `capacity` events in a block.
    ///
    /// See [`OutEvents`] for an example.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: Vec::with_capacity(capacity),
            capacity,
            frames: Samples::ZERO,
            losses: Losses::ZERO,
        }
    }

    /// Returns the events of the last block, in the order of their frames.
    #[must_use]
    pub fn events(&self) -> Events<'_, MidiEvent> {
        // `push` keeps them sorted and inside the block, so the list is always one.
        Events::new(&self.items, self.frames).unwrap_or_default()
    }

    /// Returns how many events were lost since the list was made.
    ///
    /// An event is refused when the list is full, or when its time is outside the block, and the
    /// unit is told. Words at the end of a packet that are no whole message are counted lost.
    #[must_use]
    pub fn losses(&self) -> Losses {
        self.losses
    }

    pub(crate) fn begin(&mut self, frames: Samples) {
        self.items.clear();
        self.frames = frames;
    }

    /// Adds an event behind those of the same frame. A unit may send them in any order: Apple
    /// states none.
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

    /// Counts events the list did not take, or could not read, such as words at the end of a
    /// packet that are no whole message.
    pub(crate) fn add_losses(&mut self, losses: Losses) {
        self.losses += losses;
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

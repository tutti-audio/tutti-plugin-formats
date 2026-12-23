//! Which audio ports are active: CLAP has no call that reads it back, so the binding records what
//! `audio_ports_activation.set_active` told the plugin and it accepted.
//!
//! Ports are active when a plugin is created, and the state is invalidated by `audio_ports_config.select` and
//! by `audio_ports.rescan(LIST)` (audio-ports-activation.h:21-25).

use std::cell::Cell;
use std::collections::TryReserveError;

use crate::ext::audio_ports::Direction;
use crate::plugin::layout::PortDecl;
use crate::plugin::layout::PortLayout;

/// The ports of an instance that are switched off, kept between activations. Every other port is active.
#[derive(Debug, Default)]
pub(crate) struct PortsOff(Vec<(Direction, u32)>);

impl PortsOff {
    pub(crate) fn is_off(&self, direction: Direction, index: u32) -> bool {
        self.0.contains(&(direction, index))
    }

    pub(crate) fn set(&mut self, direction: Direction, index: u32, active: bool) {
        self.0.retain(|&port| port != (direction, index));
        if !active {
            self.0.push((direction, index));
        }
    }

    /// The port at `index` of `direction` is gone: the ports after it move down.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn remove(&mut self, direction: Direction, index: u32) {
        self.set(direction, index, true);
        for port in &mut self.0 {
            if port.0 == direction && port.1 > index {
                port.1 -= 1;
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

/// One port's flag during an activation.
#[derive(Debug)]
struct Flag {
    active: Cell<bool>,
    /// The audio thread switched it, so the change outlives the activation.
    switched: Cell<bool>,
}

/// The flags of an activation's ports, which the audio thread may switch.
#[derive(Debug)]
pub(crate) struct ActiveFlags {
    inputs: Vec<Flag>,
    outputs: Vec<Flag>,
}

impl ActiveFlags {
    pub(crate) fn new(layout: &PortLayout, off: &PortsOff) -> Result<Self, TryReserveError> {
        let flags = |direction, ports: &[PortDecl]| -> Result<Vec<Flag>, TryReserveError> {
            let mut v = Vec::new();
            v.try_reserve_exact(ports.len())?;
            v.extend((0..ports.len()).map(|i| Flag {
                // The count came from a `u32`.
                active: Cell::new(!off.is_off(direction, i as u32)),
                switched: Cell::new(false),
            }));
            Ok(v)
        };
        Ok(Self {
            inputs: flags(Direction::Input, &layout.inputs)?,
            outputs: flags(Direction::Output, &layout.outputs)?,
        })
    }

    fn of(&self, direction: Direction) -> &[Flag] {
        if direction.is_input() {
            &self.inputs
        } else {
            &self.outputs
        }
    }

    /// Whether the port is active; a port the activation did not read is not.
    pub(crate) fn is_active(&self, direction: Direction, index: usize) -> bool {
        self.of(direction)
            .get(index)
            .is_some_and(|flag| flag.active.get())
    }

    #[inline]
    pub(crate) fn count_active(&self, direction: Direction) -> usize {
        self.of(direction)
            .iter()
            .filter(|flag| flag.active.get())
            .count()
    }

    /// The audio thread's switch of one port.
    pub(crate) fn switch(&self, direction: Direction, index: u32, active: bool) {
        if let Some(flag) = self.of(direction).get(index as usize) {
            flag.active.set(active);
            flag.switched.set(true);
        }
    }

    /// Records what the audio thread switched into the instance's record, when the activation ends.
    pub(crate) fn hand_back(&self, off: &mut PortsOff) {
        for direction in [Direction::Input, Direction::Output] {
            for (i, flag) in self.of(direction).iter().enumerate() {
                if flag.switched.get() {
                    off.set(direction, i as u32, flag.active.get());
                }
            }
        }
    }
}

#[cfg(all(test, feature = "unstable-drafts"))]
mod tests {
    use super::*;

    #[test]
    fn removing_a_port_moves_the_ones_after_it_down() {
        let mut off = PortsOff::default();
        off.set(Direction::Input, 1, false);
        off.set(Direction::Input, 3, false);
        off.set(Direction::Output, 3, false);
        off.remove(Direction::Input, 1);
        let inputs: Vec<u32> = (0..4)
            .filter(|&i| off.is_off(Direction::Input, i))
            .collect();
        assert_eq!(inputs, [2], "port 3 is port 2 now, and 1 is another port");
        assert!(off.is_off(Direction::Output, 3), "the other direction");
    }
}

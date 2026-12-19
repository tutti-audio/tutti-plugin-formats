//! `note-ports.h`: the note ports a plugin describes, and the dialects a host sends.

use std::fmt;
use std::marker::PhantomData;

use bitflags::bitflags;
use clap_sys::ext::note_ports::{
    CLAP_EXT_NOTE_PORTS, CLAP_NOTE_DIALECT_CLAP, CLAP_NOTE_DIALECT_MIDI,
    CLAP_NOTE_DIALECT_MIDI_MPE, CLAP_NOTE_DIALECT_MIDI2, CLAP_NOTE_PORTS_RESCAN_ALL,
    CLAP_NOTE_PORTS_RESCAN_NAMES, clap_note_port_info, clap_plugin_note_ports,
};

use crate::ext::audio_ports::Direction;
use crate::ext::{View, field};
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};

bitflags! {
    /// The note dialects a port speaks (`clap_note_dialect`, as a set).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    pub struct NoteDialects: u32 {
        /// `clap_event_note` and `clap_event_note_expression`.
        const CLAP = CLAP_NOTE_DIALECT_CLAP;
        /// `clap_event_midi`, no polyphonic expression.
        const MIDI = CLAP_NOTE_DIALECT_MIDI;
        /// `clap_event_midi` with polyphonic expression (MPE).
        const MIDI_MPE = CLAP_NOTE_DIALECT_MIDI_MPE;
        /// `clap_event_midi2`.
        const MIDI2 = CLAP_NOTE_DIALECT_MIDI2;
    }
}

/// One note dialect (`clap_note_dialect`, one value).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::note_ports::{NoteDialect, NoteDialects};
///
/// assert_eq!(NoteDialects::from(NoteDialect::Midi2), NoteDialects::MIDI2);
/// assert_eq!(NoteDialect::try_from(4), Ok(NoteDialect::MidiMpe));
/// assert_eq!(NoteDialect::try_from(3), Err(3), "two bits are not one dialect");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NoteDialect {
    /// CLAP's own note events.
    Clap,
    /// MIDI 1.0.
    Midi,
    /// MIDI 1.0 with MPE.
    MidiMpe,
    /// MIDI 2.0.
    Midi2,
}

impl fmt::Display for NoteDialect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Clap => "clap",
            Self::Midi => "midi",
            Self::MidiMpe => "midi mpe",
            Self::Midi2 => "midi2",
        })
    }
}

impl From<NoteDialect> for u32 {
    fn from(dialect: NoteDialect) -> u32 {
        match dialect {
            NoteDialect::Clap => CLAP_NOTE_DIALECT_CLAP,
            NoteDialect::Midi => CLAP_NOTE_DIALECT_MIDI,
            NoteDialect::MidiMpe => CLAP_NOTE_DIALECT_MIDI_MPE,
            NoteDialect::Midi2 => CLAP_NOTE_DIALECT_MIDI2,
        }
    }
}

impl TryFrom<u32> for NoteDialect {
    type Error = u32;

    fn try_from(raw: u32) -> Result<Self, u32> {
        match raw {
            CLAP_NOTE_DIALECT_CLAP => Ok(Self::Clap),
            CLAP_NOTE_DIALECT_MIDI => Ok(Self::Midi),
            CLAP_NOTE_DIALECT_MIDI_MPE => Ok(Self::MidiMpe),
            CLAP_NOTE_DIALECT_MIDI2 => Ok(Self::Midi2),
            other => Err(other),
        }
    }
}

impl From<NoteDialect> for NoteDialects {
    fn from(dialect: NoteDialect) -> Self {
        NoteDialects::from_bits_retain(dialect.into())
    }
}

bitflags! {
    /// What a plugin asks the host to rescan (`clap_host_note_ports::rescan`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    pub struct NotePortsRescan: u32 {
        /// The ports changed: a full scan (the plugin is not active).
        const ALL = CLAP_NOTE_PORTS_RESCAN_ALL;
        /// The ports' names changed.
        const NAMES = CLAP_NOTE_PORTS_RESCAN_NAMES;
    }
}

/// One note port (`clap_note_port_info`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NotePortInfo {
    /// The port's stable id; it may overlap between input and output ports.
    pub id: Id,
    /// The dialects the port speaks.
    pub supported_dialects: NoteDialects,
    /// The dialect the port prefers.
    pub preferred_dialect: NoteDialect,
    /// The displayable name.
    pub name: String,
}

/// The note ports a plugin describes (`clap_plugin_note_ports`).
///
/// "The note ports scan has to be done while the plugin is deactivated" (note-ports.h), but the plugin may
/// rescan its port names while it is active (`CLAP_NOTE_PORTS_RESCAN_NAMES`), and the host reads them right
/// away: the reads exist on the view of an [`Inactive`](crate::plugin::Inactive) or an [`Active`](crate::plugin::Active) plugin.
#[derive(Debug)]
pub struct PluginNotePorts<'a, C> {
    view: View<'a, clap_plugin_note_ports>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginNotePorts<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_NOTE_PORTS])?,
            _context: PhantomData,
        })
    }
}

impl<C: Main> PluginNotePorts<'_, C> {
    /// The number of ports in one direction (`[main-thread]`); 0 when the plugin has no `count`.
    #[must_use]
    pub fn count(&self, direction: Direction) -> u32 {
        self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin(), direction.is_input()) }
        })
    }

    /// The port `index` in one direction (`[main-thread]`); `None` when there is none or the answer breaks a
    /// rule: an id of `CLAP_INVALID_ID`, a preferred dialect that is not one dialect, or a string that is not
    /// UTF-8.
    #[must_use]
    pub fn get(&self, index: u32, direction: Direction) -> Option<NotePortInfo> {
        let get = self.view.ext().get?;
        let mut raw = clap_note_port_info {
            id: 0,
            supported_dialects: 0,
            preferred_dialect: 0,
            name: [0; 256],
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_note_port_info`.
        if !unsafe {
            get(
                self.view.plugin(),
                index,
                direction.is_input(),
                &raw mut raw,
            )
        } {
            return None;
        }
        Some(NotePortInfo {
            id: Id::new(raw.id)?,
            supported_dialects: NoteDialects::from_bits_retain(raw.supported_dialects),
            preferred_dialect: NoteDialect::try_from(raw.preferred_dialect).ok()?,
            name: field(&raw.name)?,
        })
    }
}

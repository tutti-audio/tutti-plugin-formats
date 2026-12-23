use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use bitflags::bitflags;
use tutti_buffers::ChannelCount;

use clap_sys::ext::note_ports::{
    CLAP_EXT_NOTE_PORTS, CLAP_NOTE_DIALECT_CLAP, CLAP_NOTE_DIALECT_MIDI,
    CLAP_NOTE_DIALECT_MIDI_MPE, CLAP_NOTE_DIALECT_MIDI2, CLAP_NOTE_PORTS_RESCAN_ALL,
    CLAP_NOTE_PORTS_RESCAN_NAMES, clap_note_port_info, clap_plugin_note_ports,
};

use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::audio_ports::Direction;
use crate::ext::{View, Walk, field};
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};

bitflags! {
    /// The note dialects a port speaks (`clap_note_dialect`, as a set).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
/// use tutti_clap::{NoteDialect, NoteDialects};
///
/// assert_eq!(NoteDialects::from(NoteDialect::Midi2), NoteDialects::MIDI2);
/// assert_eq!(NoteDialect::try_from(4), Ok(NoteDialect::MidiMpe));
/// assert_eq!(NoteDialect::try_from(3).map_err(|e| e.value()), Err(3), "two bits are not one dialect");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_NOTE_DIALECT_CLAP => Ok(Self::Clap),
            CLAP_NOTE_DIALECT_MIDI => Ok(Self::Midi),
            CLAP_NOTE_DIALECT_MIDI_MPE => Ok(Self::MidiMpe),
            CLAP_NOTE_DIALECT_MIDI2 => Ok(Self::Midi2),
            other => Err(UnknownValue::new("note dialect", other)),
        }
    }
}

impl From<NoteDialect> for NoteDialects {
    fn from(dialect: NoteDialect) -> Self {
        NoteDialects::from_bits_retain(dialect.into())
    }
}

bitflags! {
    /// What a plugin asks the host to rescan (`clap_host_note_ports::rescan`); the ones asked arrive in
    /// [`Notices::note_ports`](Notices::note_ports).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct NotePortsRescan: u32 {
        /// The ports changed: a full scan (the plugin is not active).
        const ALL = CLAP_NOTE_PORTS_RESCAN_ALL;
        /// The ports' names changed.
        const NAMES = CLAP_NOTE_PORTS_RESCAN_NAMES;
    }
}

/// One note port (`clap_note_port_info`), an owned copy of what the plugin wrote.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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

impl NotePortInfo {
    /// The channels of every note port: a note's channel is "0..15, same as MIDI1 Channel Number" (events.h).
    pub const CHANNELS: ChannelCount = ChannelCount::from_count(16);
}

/// The note ports a plugin describes (`clap_plugin_note_ports`).
///
/// Taken with [`Plugin::note_ports`](crate::Plugin::note_ports). "The note ports scan has to be done
/// while the plugin is deactivated" (note-ports.h), but the plugin may rescan its port names while it is
/// active (`CLAP_NOTE_PORTS_RESCAN_NAMES`), and the host reads them right away: the reads exist on the view of
/// an [`Inactive`](crate::Inactive) or an [`Active`](crate::Active) plugin. Every method is
/// `[main-thread]`. See the module.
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

impl<'a, C: Main> PluginNotePorts<'a, C> {
    /// The ports of one direction in index order (`[main-thread]`), as owned copies.
    ///
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`), is
    /// fused and clones. [`port`](Self::port) reads one port by its index, the index `process` names it by.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error when the plugin has no
    /// `get` or answers false for an index below its count, a port's id is `CLAP_INVALID_ID`, its preferred
    /// dialect is not one dialect, or a string is not UTF-8.
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants every
    /// readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the first with `?`.
    #[must_use]
    pub fn ports(&self, direction: Direction) -> NotePortInfos<'_, 'a, C> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin(), direction.is_input()) }
        });
        NotePortInfos(Walk::new(self, len, "read a note port"), direction)
    }

    /// The port `index` in one direction (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when the plugin has no such port;
    /// [`ErrorKind::Malformed`] when the plugin has no `get`, the port's id is `CLAP_INVALID_ID`, its
    /// preferred dialect is not one dialect, or a string is not UTF-8.
    pub fn port(&self, index: u32, direction: Direction) -> Result<NotePortInfo, Error> {
        let not_found = || {
            Error::new(
                ErrorKind::NotFound,
                "read a note port",
                "the plugin has no such port",
            )
        };
        let get = self
            .view
            .ext()
            .get
            .ok_or_else(|| Error::malformed("read a note port", "the plugin has no get"))?;
        let malformed = |what| Error::malformed("read a note port", what);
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
            return Err(not_found());
        }
        Ok(NotePortInfo {
            id: Id::new(raw.id).ok_or_else(|| malformed("a port id is CLAP_INVALID_ID"))?,
            supported_dialects: NoteDialects::from_bits_retain(raw.supported_dialects),
            preferred_dialect: NoteDialect::try_from(raw.preferred_dialect)
                .map_err(|_| malformed("a preferred dialect is not one dialect"))?,
            name: field(&raw.name).ok_or_else(|| malformed("a port name is not UTF-8"))?,
        })
    }
}

/// The ports of a [`PluginNotePorts`] view in one direction, in index order: see [`PluginNotePorts::ports`].
pub struct NotePortInfos<'v, 'a, C>(Walk<'v, PluginNotePorts<'a, C>>, Direction);

impl<C> Clone for NotePortInfos<'_, '_, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1)
    }
}

impl<C> fmt::Debug for NotePortInfos<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NotePortInfos")
            .field(&self.0)
            .field(&self.1)
            .finish()
    }
}

impl<C: Main> Iterator for NotePortInfos<'_, '_, C> {
    type Item = Result<NotePortInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.0.step()?;
        Some(index.and_then(|index| {
            view.port(index, self.1).map_err(|error| {
                if error.kind() == ErrorKind::NotFound {
                    Error::malformed(
                        "read a note port",
                        "the plugin has no port for an index below its count",
                    )
                } else {
                    error
                }
            })
        }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.hint()
    }
}

impl<C: Main> ExactSizeIterator for NotePortInfos<'_, '_, C> {}

impl<C: Main> FusedIterator for NotePortInfos<'_, '_, C> {}

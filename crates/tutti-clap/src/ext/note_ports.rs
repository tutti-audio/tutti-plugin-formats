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
    /// What a plugin asks the host to rescan (`clap_host_note_ports::rescan`); the ones asked
    /// arrive in [`Notices::note_ports`](Notices::note_ports).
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
    /// The channels of every note port: a note's channel is "0..15, same as MIDI1 Channel Number"
    /// (events.h).
    pub const CHANNELS: ChannelCount = ChannelCount::from_count(16);
}

/// Where a plugin takes notes in and sends them out, and which kind of note messages it
/// understands.
///
/// A *note port* is one stream of notes, as a MIDI input is. Its *dialects* are the message formats
/// it takes. Ask for this with [`Plugin::note_ports`](crate::Plugin::note_ports), which answers
/// `None` when the plugin has no note ports. This is `clap_plugin_note_ports`.
///
/// # Examples
///
/// Choosing what to send an instrument's note input:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{Direction, NoteDialect, NoteDialects};
///
/// let ports = plugin.note_ports().ok_or("no note ports")?;
/// let input = ports.port(0, Direction::Input)?;
/// assert_eq!(input.name, "notes in");
/// assert_eq!(input.preferred_dialect, NoteDialect::Clap);
/// assert!(input.supported_dialects.contains(NoteDialects::MIDI));
/// # Ok(())
/// # }
/// ```
///
/// The input ports that take MIDI 1.0:
///
/// ```no_run
/// use tutti_clap::Direction;
/// use tutti_clap::NoteDialects;
/// use tutti_clap::{Inactive, Plugin};
///
/// /// The indices of the input ports that take MIDI 1.0.
/// fn midi_inputs(plugin: &mut Plugin<Inactive>) -> Result<Vec<usize>, tutti_clap::Error> {
///     let Some(ports) = plugin.note_ports() else {
///         return Ok(Vec::new());
///     };
///     let mut found = Vec::new();
///     for (index, port) in ports.ports(Direction::Input).enumerate() {
///         if port?.supported_dialects.contains(NoteDialects::MIDI) {
///             found.push(index);
///         }
///     }
///     Ok(found)
/// }
/// # let _ = midi_inputs;
/// ```
///
/// # Using it
///
/// A plugin takes notes in (an instrument) or gives them out (a note effect, an arpeggiator). Each
/// port speaks one or more [dialects](NoteDialects) and prefers one. The events themselves go
/// through `process`: see [`Process`](crate::Process) and [`Event`](crate::Event). The index of a
/// port is the port number events name. Send a port the events of a dialect in
/// [`NotePortInfo::supported_dialects`]; [`preferred_dialect`](NotePortInfo::preferred_dialect) is
/// the one the plugin likes best.
///
/// # What the host must do
///
/// The plugin asks which dialects the host sends, and tells the host its ports changed. Both exist
/// only when the app offers them with [`Host::with_note_ports`](crate::Host::with_note_ports),
/// which takes the [`NoteDialects`] the app can send: `supported_dialects` answers with exactly
/// that set. When [`Notices::note_ports`](crate::Notices::note_ports) is not empty after
/// [`Plugin::take_notices`](crate::Plugin::take_notices), read the ports again. For
/// [`NAMES`](NotePortsRescan::NAMES) alone that is on the live plugin. For
/// [`ALL`](NotePortsRescan::ALL), [deactivate](crate::Plugin::deactivate) the plugin, read, and
/// activate it again. The flags come as the plugin sent them.
///
/// # When the ports can be read
///
/// "The note ports scan has to be done while the plugin is deactivated" (note-ports.h), but the
/// plugin may rename its ports while it is active (`CLAP_NOTE_PORTS_RESCAN_NAMES`), and the host
/// reads the names right away. So the reads exist on the view of an [`Inactive`](crate::Inactive)
/// or an [`Active`](crate::Active) plugin. Every method is `[main-thread]`.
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
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`),
    /// is fused and clones. [`port`](Self::port) reads one port by its index, the index `process`
    /// names it by.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error when the plugin has no `get` or answers false
    /// for an index below its count, a port's id is `CLAP_INVALID_ID`, its preferred dialect is not
    /// one dialect, or a string is not UTF-8.
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants
    /// every readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the
    /// first with `?`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::Direction;
    ///
    /// let ports = plugin.note_ports().ok_or("no note ports")?;
    /// for port in ports.ports(Direction::Output) {
    ///     assert_eq!(port?.name, "notes out");
    /// }
    /// # Ok(())
    /// # }
    /// ```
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
    /// [`ErrorKind::NotFound`] when the plugin has no such port; [`ErrorKind::Malformed`] when the
    /// plugin has no `get`, the port's id is `CLAP_INVALID_ID`, its preferred dialect is not one
    /// dialect, or a string is not UTF-8.
    ///
    /// # Examples
    ///
    /// See [`PluginNotePorts`] for an example.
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

/// The ports of a [`PluginNotePorts`] view in one direction, in index order: see
/// [`PluginNotePorts::ports`].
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

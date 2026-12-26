use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use clap_sys::ext::note_name::{CLAP_EXT_NOTE_NAME, clap_note_name, clap_plugin_note_name};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;

use crate::error::Error;
use crate::events::PortIndex;
use crate::ext::{View, Walk, field};
use crate::plugin::{Main, PluginPtr};
use crate::string_sizes::CLAP_NAME_SIZE;

/// The name a plugin gives a note, such as "Kick" for a drum (`clap_note_name`).
///
/// `None` in `port`, `key` or `channel` is CLAP's `-1`, "every". See [`PluginNoteName`] for an
/// example.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoteName {
    /// The name, under [`CLAP_NAME_SIZE`] bytes.
    pub name: String,
    /// The note port it is for, or every port.
    pub port: Option<PortIndex>,
    /// The key it is for, or every key.
    pub key: Option<NoteNumber>,
    /// The channel it is for, or every channel.
    pub channel: Option<MidiChannel>,
}

/// The names a plugin gives its notes, for a piano roll to print beside each key.
///
/// A drum machine names the key that plays each drum. Ask for this with
/// [`Plugin::note_name`](crate::Plugin::note_name), which answers `None` when the plugin names no
/// notes.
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
/// let names = plugin.note_name().ok_or("no note names")?;
/// let kick = names.note_names().next().ok_or("an empty list")??;
/// assert_eq!(kick.name, "Kick");
/// assert_eq!(kick.key.map(|key| key.get()), Some(36));
/// assert_eq!((kick.port, kick.channel), (None, None), "on every port and channel");
/// # Ok(())
/// # }
/// ```
///
/// The name of a drum key:
///
/// ```no_run
/// use tutti_clap::PortIndex;
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::tutti_midi1::channel_voice::NoteNumber;
///
/// fn kick(plugin: &mut Plugin<Inactive>) -> Result<Option<String>, tutti_clap::Error> {
///     let Some(names) = plugin.note_name() else { return Ok(None) };
///     let key = NoteNumber::new(36);
///     for name in names.note_names() {
///         let name = name?;
///         if name.key == key && name.port.is_none_or(|port| Some(port) == PortIndex::new(0)) {
///             return Ok(Some(name.name));
///         }
///     }
///     Ok(None)
/// }
/// ```
///
/// # Using it
///
/// A [`NoteName`] names a key on a note port and a channel; each of the three may be "every"
/// (`None`, CLAP's `-1`), so one entry can name a key on all channels. The view exists on an
/// [`Inactive`](crate::Inactive) or an [`Active`](crate::Active) plugin and is `[main-thread]`.
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::NOTE_NAME`](crate::HostExtensions::NOTE_NAME) with
/// [`Host::with_extensions`](crate::Host::with_extensions) promises to scan the names again after
/// [`Changed::NOTE_NAME`](crate::Changed::NOTE_NAME) shows in
/// [`Notices::changed`](crate::Notices::changed).
///
/// # Specification
///
/// `note-name.h`.
#[derive(Debug)]
pub struct PluginNoteName<'a, C> {
    view: View<'a, clap_plugin_note_name>,
    _context: PhantomData<C>,
}

/// A CLAP `int16` that is `-1` for "every" or a value `make` accepts; `None` for anything else.
fn wildcard<T>(raw: i16, make: impl FnOnce(i16) -> Option<T>) -> Option<Option<T>> {
    if raw == -1 {
        Some(None)
    } else {
        make(raw).map(Some)
    }
}

impl<'a, C: Main> PluginNoteName<'a, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_NOTE_NAME])?,
            _context: PhantomData,
        })
    }

    /// Returns an iterator over the note names in index order, as owned copies (`[main-thread]`).
    ///
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`),
    /// is fused and clones.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) error when the plugin
    /// has no `get` or answers false for an index below its count, a port, key or channel is
    /// neither `-1` nor in range, or the name is not UTF-8.
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants
    /// every readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the
    /// first with `?`.
    ///
    /// # Examples
    ///
    /// See [`PluginNoteName`] for an example.
    #[must_use]
    pub fn note_names(&self) -> NoteNames<'_, 'a, C> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        });
        NoteNames(Walk::new(self, len, "read a note name"))
    }

    fn read(&self, index: u32) -> Result<NoteName, Error> {
        let malformed = |what| Error::malformed("read a note name", what);
        let get = self
            .view
            .ext()
            .get
            .ok_or_else(|| malformed("the plugin has no get for an index below its count"))?;
        let mut raw = clap_note_name {
            name: [0; CLAP_NAME_SIZE],
            port: -1,
            key: -1,
            channel: -1,
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_note_name`.
        if !unsafe { get(self.view.plugin(), index, &raw mut raw) } {
            return Err(malformed(
                "the plugin has no note name for an index below its count",
            ));
        }
        Ok(NoteName {
            name: field(&raw.name).ok_or_else(|| malformed("a note name is not UTF-8"))?,
            port: wildcard(raw.port, PortIndex::new)
                .ok_or_else(|| malformed("a note name's port is out of range"))?,
            key: wildcard(raw.key, |k| NoteNumber::new(u8::try_from(k).ok()?))
                .ok_or_else(|| malformed("a note name's key is out of range"))?,
            channel: wildcard(raw.channel, |c| MidiChannel::new(u8::try_from(c).ok()?))
                .ok_or_else(|| malformed("a note name's channel is out of range"))?,
        })
    }
}

/// An iterator over a plugin's note names.
///
/// This struct is created by [`PluginNoteName::note_names`].
pub struct NoteNames<'v, 'a, C>(Walk<'v, PluginNoteName<'a, C>>);

impl<C> Clone for NoteNames<'_, '_, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<C> fmt::Debug for NoteNames<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NoteNames").field(&self.0).finish()
    }
}

impl<C: Main> Iterator for NoteNames<'_, '_, C> {
    type Item = Result<NoteName, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.0.step()?;
        Some(index.and_then(|index| view.read(index)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.hint()
    }
}

impl<C: Main> ExactSizeIterator for NoteNames<'_, '_, C> {}

impl<C: Main> FusedIterator for NoteNames<'_, '_, C> {}

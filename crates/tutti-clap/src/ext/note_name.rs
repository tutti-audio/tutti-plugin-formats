//! `note-name.h`: the names a plugin gives to notes, such as a drum map.

use std::marker::PhantomData;

use clap_sys::ext::note_name::{CLAP_EXT_NOTE_NAME, clap_note_name, clap_plugin_note_name};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;

use crate::events::PortIndex;
use crate::ext::{View, field};
use crate::plugin::{Main, PluginPtr};
use crate::string_sizes::NAME_SIZE;

/// The name of a note (`clap_note_name`): `None` is CLAP's `-1`, "every".
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::note_name::NoteName;
///
/// let name = NoteName { name: "Kick".into(), port: None, key: None, channel: None };
/// assert_eq!(name.name, "Kick");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NoteName {
    /// The name, under [`NAME_SIZE`] bytes.
    pub name: String,
    /// The note port it is for, or every port.
    pub port: Option<PortIndex>,
    /// The key it is for, or every key.
    pub key: Option<NoteNumber>,
    /// The channel it is for, or every channel.
    pub channel: Option<MidiChannel>,
}

/// The plugin's note-name hook (`clap_plugin_note_name`).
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

impl<C: Main> PluginNoteName<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_NOTE_NAME])?,
            _context: PhantomData,
        })
    }

    /// The number of note names (`[main-thread]`); 0 when the plugin has no `count`.
    #[must_use]
    pub fn count(&self) -> u32 {
        self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        })
    }

    /// The note name at `index` (`[main-thread]`); `None` when there is none, or the answer breaks a rule: a
    /// port, key or channel that is neither `-1` nor in range, or a name that is not UTF-8.
    #[must_use]
    pub fn get(&self, index: u32) -> Option<NoteName> {
        let get = self.view.ext().get?;
        let mut raw = clap_note_name {
            name: [0; NAME_SIZE],
            port: -1,
            key: -1,
            channel: -1,
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_note_name`.
        if !unsafe { get(self.view.plugin(), index, &raw mut raw) } {
            return None;
        }
        Some(NoteName {
            name: field(&raw.name)?,
            port: wildcard(raw.port, PortIndex::new)?,
            key: wildcard(raw.key, |k| NoteNumber::new(u8::try_from(k).ok()?))?,
            channel: wildcard(raw.channel, |c| MidiChannel::new(u8::try_from(c).ok()?))?,
        })
    }
}

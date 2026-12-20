//! `octave-number.h` (draft, `clap.octave-number/1`): the octave number of MIDI note 60.
//!
//! Hosts disagree on whether MIDI note 60 is "C3", "C4" or "C5". A plugin that prints note names (a piano
//! roll, a key-range field) asks the host's convention so it prints the one the user sees elsewhere. In
//! this extension the host tells the plugin. This is a draft: it may change in any CLAP release.
//!
//! # Using it
//!
//! Take the view with [`Plugin::octave_number`](crate::plugin::Plugin::octave_number) on an inactive or an
//! active plugin (`[main-thread]`; `None` when the plugin has no such extension) and call
//! [`set_note60_octave`](PluginOctaveNumber::set_note60_octave) with the octave number note 60 has in the
//! host. Call it again whenever the user changes the host's convention. The host has no duty: the
//! extension is the plugin's only, and the call returns nothing to act on.
use std::marker::PhantomData;

use clap_sys::ext::draft::octave_number::{CLAP_EXT_OCTAVE_NUMBER, clap_plugin_octave_number};

use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// The plugin's octave-number hook (`clap_plugin_octave_number`); `[main-thread]`, in an inactive or an
/// active plugin.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// // The host names note 60 "C3".
/// fn name_middle_c(plugin: &mut Plugin<Inactive>) {
///     if let Some(mut octave) = plugin.octave_number() {
///         octave.set_note60_octave(3);
///     }
/// }
/// # let _ = name_middle_c;
/// ```
#[derive(Debug)]
pub struct PluginOctaveNumber<'a, C> {
    view: View<'a, clap_plugin_octave_number>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginOctaveNumber<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_OCTAVE_NUMBER])?,
            _context: PhantomData,
        })
    }

    /// Tells the plugin which octave number note 60 has (`[main-thread]`): `3` means note 60 is "C3" and
    /// note 72 is "C4". Does nothing when the plugin has no `set_note60_octave`; CLAP's call returns
    /// nothing, so there is no error to report.
    pub fn set_note60_octave(&mut self, octave: i8) {
        if let Some(set) = self.view.ext().set_note60_octave {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { set(self.view.plugin(), octave) };
        }
    }
}

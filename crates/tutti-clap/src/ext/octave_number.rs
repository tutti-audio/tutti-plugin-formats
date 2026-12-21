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
/// # use tutti_clap::{Inactive, Plugin};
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

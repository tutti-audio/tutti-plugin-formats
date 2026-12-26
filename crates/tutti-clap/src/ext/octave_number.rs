use std::marker::PhantomData;

use clap_sys::ext::draft::octave_number::{CLAP_EXT_OCTAVE_NUMBER, clap_plugin_octave_number};

use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// Makes a plugin's window name notes the way the app does, such as middle C as "C3" or "C4".
///
/// Ask for this with [`Plugin::octave_number`](crate::Plugin::octave_number), which answers `None`
/// when the plugin does not follow the app. This is `clap_plugin_octave_number`, a draft, and it is
/// `[main-thread]`, in an inactive or an active plugin.
///
/// # Examples
///
/// Telling a plugin that note 60 is "C3":
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// let mut octave = plugin.octave_number().ok_or("does not follow the host")?;
/// octave.set_note60_octave(3);
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// Hosts disagree on whether MIDI note 60 is "C3", "C4" or "C5". Call
/// [`set_note60_octave`](Self::set_note60_octave) with the number note 60 has in the host, and call
/// it again whenever the user changes the host's convention. The extension is the plugin's only, so
/// the host has no duty.
///
/// # Specification
///
/// `octave-number.h` (draft, `clap.octave-number/1`).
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

    /// Tells the plugin which octave number note 60 has (`[main-thread]`): `3` means note 60 is
    /// "C3" and note 72 is "C4". Does nothing when the plugin has no `set_note60_octave`; CLAP's
    /// call returns nothing, so there is no error to report.
    ///
    /// # Examples
    ///
    /// See [`PluginOctaveNumber`] for an example.
    pub fn set_note60_octave(&mut self, octave: i8) {
        if let Some(set) = self.view.ext().set_note60_octave {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { set(self.view.plugin(), octave) };
        }
    }
}

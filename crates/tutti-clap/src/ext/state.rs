use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

use clap_sys::ext::state::{CLAP_EXT_STATE, clap_plugin_state};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Main, PluginPtr};
use crate::stream::{InStream, OutStream};

/// The plugin's state hook (`clap_plugin_state`): [`save`](Self::save) and [`load`](Self::load), both
/// `[main-thread]`. The module docs are the guide.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::{Inactive, Plugin};
/// fn snapshot(plugin: &mut Plugin<Inactive>) -> Option<Vec<u8>> {
///     let mut bytes = Vec::new();
///     plugin.state()?.save(&mut bytes).ok()?;
///     Some(bytes)
/// }
/// # let _ = snapshot;
/// ```
pub struct PluginState<'a, C> {
    view: View<'a, clap_plugin_state>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginState<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginState")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginState<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_STATE])?,
            host_state,
            _context: PhantomData,
        })
    }

    /// Writes the plugin state to `out` (`[main-thread]`).
    ///
    /// The plugin writes to `out` while the call runs, so after an error `out` may hold part of a state.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`], with the `io::Error` as its source, when `out` failed (the first failure; the
    /// plugin's answer does not matter then, its state is incomplete); [`ErrorKind::Panicked`] when `out`
    /// panicked; [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has no
    /// `save`, or used the stream wrongly (a null buffer, re-entry from inside the writer, another thread);
    /// with the `unstable-drafts` feature, [`ErrorKind::Busy`] while a background save or load holds the
    /// plugin's state.
    pub fn save(&self, mut out: impl Write) -> Result<(), Error> {
        self.save_to(&mut out)
    }

    fn save_to(&self, out: &mut dyn Write) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.drafts.state_busy.is_held() {
            return Err(Error::new(
                ErrorKind::Busy,
                "save the state",
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(save) = self.view.ext().save else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "save the state",
                "the plugin has no save",
            ));
        };
        let stream = OutStream::new(out, self.host_state);
        let raw = stream.c_stream();
        // SAFETY: the plugin's own function, on the main thread; `raw` and the `stream` it points at outlive
        // the call.
        let accepted = unsafe { save(self.view.plugin(), &raw const raw) };
        stream.finish("save the state", accepted)
    }

    /// Reads the plugin state from `input` (`[main-thread]`).
    ///
    /// The plugin reads as much of `input` as it needs, while the call runs: after an error `input` may be
    /// partly read, and the plugin may have taken part of the state.
    ///
    /// # Errors
    ///
    /// As [`save`](Self::save), for `input` and `load`: [`ErrorKind::Io`] when `input` failed (a short state
    /// is an `UnexpectedEof` the reader or the plugin reports), [`ErrorKind::Panicked`] when it panicked,
    /// [`ErrorKind::Malformed`] when the plugin has no `load` or misused the stream, [`ErrorKind::Refused`]
    /// when it returns false (what a plugin does with a state that ends early: the reader answers 0), and, with
    /// the `unstable-drafts` feature, [`ErrorKind::Busy`] under the same condition.
    pub fn load(&self, mut input: impl Read) -> Result<(), Error> {
        self.load_from(&mut input)
    }

    fn load_from(&self, input: &mut dyn Read) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.drafts.state_busy.is_held() {
            return Err(Error::new(
                ErrorKind::Busy,
                "load the state",
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(load) = self.view.ext().load else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "load the state",
                "the plugin has no load",
            ));
        };
        let stream = InStream::new(input, self.host_state);
        let raw = stream.c_stream();
        self.host_state.mark_used();
        // SAFETY: as `save`.
        let accepted = unsafe { load(self.view.plugin(), &raw const raw) };
        stream.finish("load the state", accepted)
    }
}

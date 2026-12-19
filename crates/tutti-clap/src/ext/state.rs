//! `state.h`: a plugin's state, saved into any [`Write`] and loaded from any [`Read`].
//!
//! The plugin writes and reads through CLAP's streams, which the binding backs with the caller's value: a
//! stream call may transfer fewer bytes than asked (CLAP's streams are partial, stream.h) and the plugin
//! loops. A Rust I/O error becomes CLAP's `-1` and is kept as the [`Error`]'s
//! [source](std::error::Error::source); after one, the stream answers `-1` without reaching the value again.
//! A panic in the `Write` or `Read` is caught, answers `-1` and ends the stream.
//!
//! Every `-1` is a failure of the operation, even if the plugin then returns true. The stream is valid only
//! during the plugin's `save` or `load` call (stream.h gives it no longer lifetime) and only on the main
//! thread: a plugin that uses it from another thread, passes it a null buffer or re-enters it from inside
//! the writer is at fault, and the call is an [`ErrorKind::Malformed`] error (one that kept it past the call
//! finds it dead). The `Read` is given zeroed buffers of at most 64 KiB, never the
//! plugin's uninitialised memory.

use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

use clap_sys::ext::state::{CLAP_EXT_STATE, clap_plugin_state};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;
use crate::stream::{InStream, OutStream};

/// The plugin's state hook (`clap_plugin_state`).
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// fn snapshot(plugin: &mut Plugin<Inactive>) -> Option<Vec<u8>> {
///     let mut bytes = Vec::new();
///     plugin.state()?.save(&mut bytes).ok()?;
///     Some(bytes)
/// }
/// # let _ = snapshot;
/// ```
pub struct PluginState<'a, C> {
    view: View<'a, clap_plugin_state>,
    shared: &'a Shared,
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
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_STATE])?,
            shared,
            _context: PhantomData,
        })
    }

    /// Saves the plugin state into `out` (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`], with the `io::Error` as its source, when `out` failed (the first failure; the
    /// plugin's answer does not matter then, its state is incomplete); [`ErrorKind::Panicked`] when `out`
    /// panicked; [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has no
    /// `save`, or used the stream wrongly (a null buffer, re-entry, another thread); with the
    /// `unstable-drafts` feature, [`ErrorKind::Busy`] while a background save or load holds the plugin's
    /// state.
    pub fn save(&self, out: &mut dyn Write) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self
            .shared
            .state_busy
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Error::new(
                Operation::StateSave,
                ErrorKind::Busy,
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(save) = self.view.ext().save else {
            return Err(Error::new(
                Operation::StateSave,
                ErrorKind::Malformed,
                "the plugin has no save",
            ));
        };
        let stream = OutStream::new(out, self.shared);
        let raw = stream.c_stream();
        // SAFETY: the plugin's own function, on the main thread; `raw` and the `stream` it points at outlive
        // the call.
        let accepted = unsafe { save(self.view.plugin(), &raw const raw) };
        stream.finish(Operation::StateSave, accepted)
    }

    /// Loads the plugin state from `input` (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// As [`save`](Self::save), for `input` and `load`.
    pub fn load(&self, input: &mut dyn Read) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self
            .shared
            .state_busy
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Error::new(
                Operation::StateLoad,
                ErrorKind::Busy,
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(load) = self.view.ext().load else {
            return Err(Error::new(
                Operation::StateLoad,
                ErrorKind::Malformed,
                "the plugin has no load",
            ));
        };
        let stream = InStream::new(input, self.shared);
        let raw = stream.c_stream();
        // SAFETY: as `save`.
        let accepted = unsafe { load(self.view.plugin(), &raw const raw) };
        stream.finish(Operation::StateLoad, accepted)
    }
}

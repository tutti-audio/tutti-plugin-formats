//! `state.h`: a plugin's state, saved into any [`Write`] and loaded from any [`Read`].
//!
//! The state is the plugin's own opaque bytes: everything the plugin needs to come back as it was, including
//! parameter values that are not automation. A host stores the bytes in a project, a preset or a clone; the
//! binding never looks inside them. [`state_context`](crate::ext::state_context) is the same save and load
//! with a purpose named.
//!
//! # Using it
//!
//! 1. [`Plugin::state`](crate::plugin::Plugin::state) gives the view, `None` when the plugin has no
//!    state. It exists on an [`Inactive`](crate::plugin::Inactive) and on an
//!    [`Active`](crate::plugin::Active) plugin, and on the main thread only (every view is `!Send`).
//! 2. [`save`](PluginState::save) writes the state into any [`Write`]: a `Vec<u8>`, a file, a
//!    compressor. The call returns when the plugin has written all of it.
//! 3. [`load`](PluginState::load) reads a state back from any [`Read`]. The plugin reads until it has what
//!    it needs, so a reader that holds more than one state is left positioned after the plugin's part, and a
//!    reader that ends early is a failure of the plugin's `load`.
//!
//! A plugin that is loading a state may change its parameters, latency or tail: after `load`, take
//! [`Plugin::take_notices`](crate::plugin::Plugin::take_notices) and read what it names.
//!
//! # What the host must do
//!
//! A host that offers [`HostExtensions::STATE`](crate::host::HostExtensions::STATE) with
//! [`Host::offer`](crate::host::Host::offer) promises to save the plugin's state again after
//! [`Changed::STATE_DIRTY`](crate::host::Changed::STATE_DIRTY) shows in
//! [`Notices::changed`](crate::host::Notices::changed) (the plugin called `mark_dirty`): it marks its
//! project as modified, or saves at once.
//!
//! # The stream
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
//! the writer or the reader is at fault, and the call is an [`ErrorKind::Malformed`] error. A plugin that
//! keeps the stream past the call has a dangling pointer that the binding cannot detect. The `Read` is
//! given zeroed buffers of at most 64 KiB, never the plugin's uninitialised memory.
//!
//! # Errors
//!
//! Both calls fail with the same kinds, listed at [`save`](PluginState::save): [`ErrorKind::Io`] and
//! [`ErrorKind::Panicked`] are the caller's reader or writer, [`ErrorKind::Refused`] and
//! [`ErrorKind::Malformed`] the plugin's.
//!
//! # Examples
//!
//! Save the state, then load it back into the same plugin:
//!
//! ```no_run
//! use std::io::Cursor;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! fn roundtrip(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, tutti_clap::Error> {
//!     let Some(state) = plugin.state() else { return Ok(Vec::new()) };
//!     let mut bytes = Vec::new();
//!     state.save(&mut bytes)?;
//!     state.load(&mut Cursor::new(&bytes))?;
//!     // A second save of the restored plugin writes a state the plugin accepts again.
//!     let mut again = Vec::new();
//!     state.save(&mut again)?;
//!     assert!(!again.is_empty());
//!     Ok(bytes)
//! }
//! ```

use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

use clap_sys::ext::state::{CLAP_EXT_STATE, clap_plugin_state};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;
use crate::stream::{InStream, OutStream};

/// The plugin's state hook (`clap_plugin_state`): [`save`](Self::save) and [`load`](Self::load), both
/// `[main-thread]`. The module docs are the guide.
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
    /// `save`, or used the stream wrongly (a null buffer, re-entry from inside the writer, another thread);
    /// with the `unstable-drafts` feature, [`ErrorKind::Busy`] while a background save or load holds the
    /// plugin's state.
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
    /// As [`save`](Self::save), for `input` and `load`: [`ErrorKind::Io`] when `input` failed (a short state
    /// is an `UnexpectedEof` the reader or the plugin reports), [`ErrorKind::Panicked`] when it panicked,
    /// [`ErrorKind::Malformed`] when the plugin has no `load` or misused the stream, [`ErrorKind::Refused`]
    /// when it returns false (what a plugin does with a state that ends early: the reader answers 0), and, with
    /// the `unstable-drafts` feature, [`ErrorKind::Busy`] under the same condition.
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

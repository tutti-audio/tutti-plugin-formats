use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

use clap_sys::ext::state::{CLAP_EXT_STATE, clap_plugin_state};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Main, PluginPtr};
use crate::stream::{InStream, OutStream};

/// Saves and loads a plugin's state: the knobs, samples and settings that a project has to
/// remember.
///
/// A plugin's *state* is bytes only the plugin understands. A host keeps them in its project file
/// and hands them back when the project opens. Ask for it with
/// [`Plugin::state`](crate::Plugin::state), which answers `None` for a plugin that cannot save.
/// This is `clap_plugin_state`, and both calls are `[main-thread]`.
///
/// # Examples
///
/// Saving a plugin's state and loading it again:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// let state = plugin.state().ok_or("this plugin cannot save")?;
/// let mut saved = Vec::new();
/// state.save(&mut saved)?;
/// assert!(!saved.is_empty());
///
/// state.load(saved.as_slice())?;
/// # Ok(())
/// # }
/// ```
///
/// Saving, loading and saving again:
///
/// ```no_run
/// use tutti_clap::{Inactive, Plugin};
///
/// fn roundtrip(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, tutti_clap::Error> {
///     let Some(state) = plugin.state() else { return Ok(Vec::new()) };
///     let mut bytes = Vec::new();
///     state.save(&mut bytes)?;
///     state.load(bytes.as_slice())?;
///     // A second save of the restored plugin writes a state the plugin accepts again.
///     let mut again = Vec::new();
///     state.save(&mut again)?;
///     assert!(!again.is_empty());
///     Ok(bytes)
/// }
/// ```
///
/// # Using it
///
/// The state is everything the plugin needs to come back as it was, parameter values that are not
/// automation included. The binding never looks inside the bytes.
///
/// A plugin that is loading a state may change its parameters, latency or tail: after `load`, take
/// [`Plugin::take_notices`](crate::Plugin::take_notices) and read what it names.
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::STATE`](crate::HostExtensions::STATE) with
/// [`Host::with_extensions`](crate::Host::with_extensions) promises to save the plugin's state
/// again after [`Changed::STATE_DIRTY`](crate::Changed::STATE_DIRTY) shows in
/// [`Notices::changed`](crate::Notices::changed) (the plugin called `mark_dirty`): it marks its
/// project as modified, or saves at once.
///
/// # The stream
///
/// The plugin writes and reads through CLAP's streams, which the binding backs with the caller's
/// value. A stream call may transfer fewer bytes than asked (CLAP's streams are partial, stream.h)
/// and the plugin loops. A reader that holds more than one state is left positioned after the
/// plugin's part, and a reader that ends early is a failure of the plugin's `load`.
///
/// A Rust I/O error becomes CLAP's `-1` and is kept as the [`Error`]'s
/// [source](std::error::Error::source); after one, the stream answers `-1` without reaching the
/// value again. A panic in the `Write` or `Read` is caught, answers `-1` and ends the stream. Every
/// `-1` is a failure of the operation, even if the plugin then returns true.
///
/// The stream is valid only during the plugin's `save` or `load` call (stream.h gives it no longer
/// lifetime) and only on the main thread. A plugin that uses it from another thread, passes it a
/// null buffer or re-enters it from inside the writer or the reader is at fault, and the call is an
/// [`ErrorKind::Malformed`] error. A plugin that keeps the stream past
/// the call has a dangling pointer that the binding cannot detect. The `Read` is given zeroed
/// buffers of at most 64 KiB, never the plugin's uninitialised memory.
///
/// # Specification
///
/// `state.h`.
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

    /// Writes the plugin's state to `out` (`[main-thread]`).
    ///
    /// The plugin writes to `out` while the call runs, so after an error `out` may hold part of a
    /// state.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Io`], with the `io::Error` as its source, when `out` failed. The first
    ///   failure counts, and the plugin's answer does not matter then, since its state is
    ///   incomplete.
    /// - [`ErrorKind::Panicked`] when `out` panicked.
    /// - [`ErrorKind::Refused`] when the plugin returns false.
    /// - [`ErrorKind::Malformed`] when it has no `save`, or used the stream wrongly (a null buffer,
    ///   re-entry from inside the writer, another thread).
    /// - With the `unstable-drafts` feature, `ErrorKind::Busy` while a background save or load
    ///   holds the plugin's state.
    ///
    /// # Examples
    ///
    /// See [`PluginState`] for an example.
    pub fn save(&self, mut out: impl Write) -> Result<(), Error> {
        self.save_to(&mut out)
    }

    fn save_to(&self, out: &mut dyn Write) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.jobs.state_busy.is_held() {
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

    /// Restores the plugin's state from `input`, as [`save`](Self::save) wrote it
    /// (`[main-thread]`).
    ///
    /// The plugin reads as much of `input` as it needs, while the call runs. After an error `input`
    /// may be partly read, and the plugin may have taken part of the state.
    ///
    /// # Errors
    ///
    /// The kinds of [`save`](Self::save), for `input` and `load`:
    ///
    /// - [`ErrorKind::Io`] when `input` failed (a short state is an `UnexpectedEof` the reader or
    ///   the plugin reports).
    /// - [`ErrorKind::Panicked`] when `input` panicked.
    /// - [`ErrorKind::Malformed`] when the plugin has no `load` or misused the stream.
    /// - [`ErrorKind::Refused`] when it returns false. That is what a plugin does with a state that
    ///   ends early, since the reader answers 0.
    /// - With the `unstable-drafts` feature, `ErrorKind::Busy` under the same condition.
    ///
    /// # Examples
    ///
    /// See [`PluginState`] for an example.
    pub fn load(&self, mut input: impl Read) -> Result<(), Error> {
        self.load_from(&mut input)
    }

    fn load_from(&self, input: &mut dyn Read) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.jobs.state_busy.is_held() {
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

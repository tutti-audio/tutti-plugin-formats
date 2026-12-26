use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

use clap_sys::ext::state_context::{
    CLAP_EXT_STATE_CONTEXT, CLAP_STATE_CONTEXT_FOR_DUPLICATE, CLAP_STATE_CONTEXT_FOR_PRESET,
    CLAP_STATE_CONTEXT_FOR_PROJECT, clap_plugin_state_context,
};

use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Main, PluginPtr};
use crate::stream::{InStream, OutStream};

/// Why a host is saving or loading a state (`clap_plugin_state_context_type`).
///
/// A plugin may keep less in a preset than in a copy of itself. See [`PluginStateContext`] for an
/// example of saving with one.
///
/// # Examples
///
/// ```
/// use tutti_clap::StateContext;
///
/// assert_eq!(u32::from(StateContext::ForProject), 3);
/// assert_eq!(StateContext::try_from(1), Ok(StateContext::ForPreset));
/// assert_eq!(StateContext::try_from(0).map_err(|e| e.value()), Err(0));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum StateContext {
    /// Storing and loading a state as a preset.
    ForPreset,
    /// Duplicating a plugin instance.
    ForDuplicate,
    /// Storing and loading a state within a project or song.
    ForProject,
}

impl From<StateContext> for u32 {
    fn from(context: StateContext) -> u32 {
        match context {
            StateContext::ForPreset => CLAP_STATE_CONTEXT_FOR_PRESET,
            StateContext::ForDuplicate => CLAP_STATE_CONTEXT_FOR_DUPLICATE,
            StateContext::ForProject => CLAP_STATE_CONTEXT_FOR_PROJECT,
        }
    }
}

impl TryFrom<u32> for StateContext {
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_STATE_CONTEXT_FOR_PRESET => Ok(Self::ForPreset),
            CLAP_STATE_CONTEXT_FOR_DUPLICATE => Ok(Self::ForDuplicate),
            CLAP_STATE_CONTEXT_FOR_PROJECT => Ok(Self::ForProject),
            other => Err(UnknownValue::new("state context", other)),
        }
    }
}

/// Saves and loads a plugin's state for a stated purpose, such as a preset the user keeps.
///
/// A preset need not hold everything a project does: a plugin may leave out what belongs to one
/// project. Ask for this with [`Plugin::state_context`](crate::Plugin::state_context), which
/// answers `None` when the plugin makes no such difference. This is `clap_plugin_state_context` (id
/// `clap.state-context/2`), and both calls are `[main-thread]`.
///
/// # Examples
///
/// Saving a preset and loading it back:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::StateContext;
///
/// let state = plugin.state_context().ok_or("no state contexts")?;
/// let mut preset = Vec::new();
/// state.save(&mut preset, StateContext::ForPreset)?;
/// state.load(preset.as_slice(), StateContext::ForPreset)?;
/// # Ok(())
/// # }
/// ```
///
/// Duplicating one plugin's state into another:
///
/// ```no_run
/// use tutti_clap::StateContext;
/// use tutti_clap::{Inactive, Plugin};
///
/// fn duplicate(from: &mut Plugin<Inactive>, to: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
///     let (Some(source), Some(target)) = (from.state_context(), to.state_context()) else {
///         return Ok(());
///     };
///     let mut bytes = Vec::new();
///     source.save(&mut bytes, StateContext::ForDuplicate)?;
///     target.load(bytes.as_slice(), StateContext::ForDuplicate)
/// }
/// ```
///
/// # Specification
///
/// Its streams are [`PluginState`](crate::PluginState)'s. A plugin that has this extension has
/// `state` too (state-context.h), and a state saved here may be loaded by either.
///
/// # Using it
///
/// A plugin may keep less in a preset than in a project, and more when it is duplicated. The
/// streams, the thread rule and the errors are those of [`PluginState`](crate::PluginState), and so
/// is the host's duty under [`HostExtensions::STATE`](crate::HostExtensions::STATE). An app may
/// fall back to [`Plugin::state`](crate::Plugin::state) for a plugin without this.
pub struct PluginStateContext<'a, C> {
    view: View<'a, clap_plugin_state_context>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginStateContext<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginStateContext")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginStateContext<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_STATE_CONTEXT])?,
            host_state,
            _context: PhantomData,
        })
    }

    /// Writes the plugin's state for `context` to `out` (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// The kinds of [`PluginState::save`](crate::PluginState::save), including `ErrorKind::Busy`
    /// with the `unstable-drafts` feature.
    ///
    /// # Examples
    ///
    /// See [`PluginStateContext`] for an example.
    pub fn save(&self, mut out: impl Write, context: StateContext) -> Result<(), Error> {
        self.save_to(&mut out, context)
    }

    fn save_to(&self, out: &mut dyn Write, context: StateContext) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.jobs.state_busy.is_held() {
            return Err(Error::new(
                ErrorKind::Busy,
                "save the state for a context",
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(save) = self.view.ext().save else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "save the state for a context",
                "the plugin has no save",
            ));
        };
        let stream = OutStream::new(out, self.host_state);
        let raw = stream.c_stream();
        // SAFETY: the plugin's own function, on the main thread; `raw` and the `stream` it points at outlive
        // the call.
        let accepted = unsafe { save(self.view.plugin(), &raw const raw, context.into()) };
        stream.finish("save the state for a context", accepted)
    }

    /// Restores the plugin's state for `context` from `input` (`[main-thread]`).
    ///
    /// The state may have been saved for another context, or by `state`.
    ///
    /// # Errors
    ///
    /// The kinds of [`PluginState::load`](crate::PluginState::load).
    ///
    /// # Examples
    ///
    /// See [`PluginStateContext`] for an example.
    pub fn load(&self, mut input: impl Read, context: StateContext) -> Result<(), Error> {
        self.load_from(&mut input, context)
    }

    fn load_from(&self, input: &mut dyn Read, context: StateContext) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.jobs.state_busy.is_held() {
            return Err(Error::new(
                ErrorKind::Busy,
                "load the state for a context",
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(load) = self.view.ext().load else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "load the state for a context",
                "the plugin has no load",
            ));
        };
        let stream = InStream::new(input, self.host_state);
        let raw = stream.c_stream();
        self.host_state.mark_used();
        // SAFETY: as `save`.
        let accepted = unsafe { load(self.view.plugin(), &raw const raw, context.into()) };
        stream.finish("load the state for a context", accepted)
    }
}

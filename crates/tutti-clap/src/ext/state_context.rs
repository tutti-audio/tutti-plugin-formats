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

/// What a state is saved or loaded for (`clap_plugin_state_context_type`).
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

/// The plugin's contextual state hook (`clap_plugin_state_context`, id `clap.state-context/2`): `save` and
/// `load`, both `[main-thread]`.
///
/// Its streams are [`PluginState`](crate::PluginState)'s. A plugin that has it has `state` too
/// (state-context.h); the state saved here may be loaded by either.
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

    /// Writes the plugin state for `context` to `out` (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// As [`PluginState::save`](crate::PluginState::save), including [`ErrorKind::Busy`] with the
    /// `unstable-drafts` feature.
    pub fn save(&self, mut out: impl Write, context: StateContext) -> Result<(), Error> {
        self.save_to(&mut out, context)
    }

    fn save_to(&self, out: &mut dyn Write, context: StateContext) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.drafts.state_busy.is_held() {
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

    /// Reads the plugin state for `context` from `input` (`[main-thread]`); the state may have been saved
    /// for another context, or by `state`.
    ///
    /// # Errors
    ///
    /// As [`PluginState::load`](crate::PluginState::load).
    pub fn load(&self, mut input: impl Read, context: StateContext) -> Result<(), Error> {
        self.load_from(&mut input, context)
    }

    fn load_from(&self, input: &mut dyn Read, context: StateContext) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self.host_state.drafts.state_busy.is_held() {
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

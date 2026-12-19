//! `state-context.h`: the plugin state saved and loaded for a purpose.

use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

use clap_sys::ext::state_context::{
    CLAP_EXT_STATE_CONTEXT, CLAP_STATE_CONTEXT_FOR_DUPLICATE, CLAP_STATE_CONTEXT_FOR_PRESET,
    CLAP_STATE_CONTEXT_FOR_PROJECT, clap_plugin_state_context,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;
use crate::stream::{InStream, OutStream};

/// What a state is saved or loaded for (`clap_plugin_state_context_type`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::state_context::StateContext;
///
/// assert_eq!(u32::from(StateContext::ForProject), 3);
/// assert_eq!(StateContext::try_from(1), Ok(StateContext::ForPreset));
/// assert_eq!(StateContext::try_from(0), Err(0));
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
    type Error = u32;

    fn try_from(raw: u32) -> Result<Self, u32> {
        match raw {
            CLAP_STATE_CONTEXT_FOR_PRESET => Ok(Self::ForPreset),
            CLAP_STATE_CONTEXT_FOR_DUPLICATE => Ok(Self::ForDuplicate),
            CLAP_STATE_CONTEXT_FOR_PROJECT => Ok(Self::ForProject),
            other => Err(other),
        }
    }
}

/// The plugin's contextual state hook (`clap_plugin_state_context`, id `clap.state-context/2`).
///
/// Its streams are [`PluginState`](crate::ext::state::PluginState)'s. A plugin that has it has `state` too
/// (state-context.h); the state saved here may be loaded by either.
pub struct PluginStateContext<'a, C> {
    view: View<'a, clap_plugin_state_context>,
    shared: &'a Shared,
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
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_STATE_CONTEXT])?,
            shared,
            _context: PhantomData,
        })
    }

    /// Saves the plugin state into `out` for `context` (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// As [`PluginState::save`](crate::ext::state::PluginState::save).
    pub fn save(&self, out: &mut dyn Write, context: StateContext) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self
            .shared
            .state_busy
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Error::new(
                Operation::StateContextSave,
                ErrorKind::Busy,
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(save) = self.view.ext().save else {
            return Err(Error::new(
                Operation::StateContextSave,
                ErrorKind::Malformed,
                "the plugin has no save",
            ));
        };
        let stream = OutStream::new(out, self.shared);
        let raw = stream.c_stream();
        // SAFETY: the plugin's own function, on the main thread; `raw` and the `stream` it points at outlive
        // the call.
        let accepted = unsafe { save(self.view.plugin(), &raw const raw, context.into()) };
        stream.finish(Operation::StateContextSave, accepted)
    }

    /// Loads the plugin state from `input` for `context` (`[main-thread]`); the state may have been saved
    /// for another context, or by `state`.
    ///
    /// # Errors
    ///
    /// As [`PluginState::save`](crate::ext::state::PluginState::save), for `input` and `load`.
    pub fn load(&self, input: &mut dyn Read, context: StateContext) -> Result<(), Error> {
        #[cfg(feature = "unstable-drafts")]
        if self
            .shared
            .state_busy
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Error::new(
                Operation::StateContextLoad,
                ErrorKind::Busy,
                "a background save or load holds the plugin's state",
            ));
        }
        let Some(load) = self.view.ext().load else {
            return Err(Error::new(
                Operation::StateContextLoad,
                ErrorKind::Malformed,
                "the plugin has no load",
            ));
        };
        let stream = InStream::new(input, self.shared);
        let raw = stream.c_stream();
        // SAFETY: as `save`.
        let accepted = unsafe { load(self.view.plugin(), &raw const raw, context.into()) };
        stream.finish(Operation::StateContextLoad, accepted)
    }
}

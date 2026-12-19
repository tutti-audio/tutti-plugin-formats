//! `flush-events.h` (draft, `clap.flush-events/1`): event exchange with a plugin that is not processing.

use std::fmt;
use std::marker::PhantomData;

use clap_sys::ext::draft::flush_events::{CLAP_EXT_FLUSH_EVENTS, clap_plugin_flush_events};
use tutti_events::Events;

use crate::error::{Error, ErrorKind, Operation};
use crate::events::Event;
use crate::ext::View;
use crate::ext::params::Flush;
use crate::plugin::{Audio, Inactive, PluginPtr};
use crate::process::{OutEvents, flush_audio, flush_inactive};
use crate::shared::Shared;

/// The plugin's event flush (`clap_plugin_flush_events`).
///
/// `flush` is `[active ? audio-thread : main-thread]`, as [`PluginParams::flush`]: it exists on the view of
/// an [`Inactive`] plugin and on the [`Audio`] view of an activation. A plugin asks for one with
/// [`Requests::FLUSH_EVENTS`](crate::host::Requests::FLUSH_EVENTS), which the host answers with a flush or a
/// `process`.
///
/// [`PluginParams::flush`]: crate::ext::params::PluginParams
pub struct PluginFlushEvents<'a, C> {
    view: View<'a, clap_plugin_flush_events>,
    shared: &'a Shared,
    flush: Flush<'a>,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginFlushEvents<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginFlushEvents")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a, C> PluginFlushEvents<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared, flush: Flush<'a>) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_FLUSH_EVENTS])?,
            shared,
            flush,
            _context: PhantomData,
        })
    }
}

fn no_flush(kind: ErrorKind, reason: &'static str) -> Error {
    Error::new(Operation::FlushEventsFlush, kind, reason)
}

impl PluginFlushEvents<'_, Inactive> {
    /// Flushes `input` through an inactive plugin (`[main-thread]`); what the plugin pushes goes into
    /// `output`. The input's C events are built in the adapters of
    /// [`Host::with_flush_capacity`](crate::host::Host::with_flush_capacity).
    ///
    /// # Errors
    ///
    /// As [`PluginParams::flush`](crate::ext::params::PluginParams::flush).
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Inactive(flusher) = &mut self.flush else {
            return Err(no_flush(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_inactive(
            self.view.plugin_ptr(),
            flush,
            self.shared,
            flusher,
            Operation::FlushEventsFlush,
            input,
            output,
        )
    }
}

impl PluginFlushEvents<'_, Audio> {
    /// Flushes `input` on the audio thread (`[audio-thread]`), in the activation's scratch. Nothing is
    /// allocated.
    ///
    /// # Errors
    ///
    /// As the inactive [`flush`](PluginFlushEvents::flush).
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Audio { capacity, state } = &mut self.flush else {
            return Err(no_flush(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_audio(
            self.view.plugin_ptr(),
            flush,
            self.shared,
            *capacity,
            state,
            Operation::FlushEventsFlush,
            input,
            output,
        )
    }
}

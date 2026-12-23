use std::fmt;
use std::marker::PhantomData;

use clap_sys::ext::draft::flush_events::{CLAP_EXT_FLUSH_EVENTS, clap_plugin_flush_events};
use tutti_events::Events;

use crate::error::{Error, ErrorKind, static_error};
use crate::events::Event;
use crate::ext::View;
use crate::ext::params::Flush;
use crate::host_state::HostState;
use crate::plugin::{Audio, Inactive, PluginPtr};
use crate::process::{OutEvents, flush_audio, flush_inactive};

/// The plugin's event flush (`clap_plugin_flush_events`); the module page has the how-to.
///
/// `flush` is `[active ? audio-thread : main-thread]`, as [`PluginParams::flush`]: it exists on the view of
/// an [`Inactive`] plugin (main thread) and on the [`Audio`] view of an activation (audio thread), and on
/// no other. A plugin asks for one with
/// [`Requests::FLUSH_EVENTS`](crate::Requests::FLUSH_EVENTS), which the host answers with a flush or a
/// `process`.
///
/// [`PluginParams::flush`]: crate::PluginParams
pub struct PluginFlushEvents<'a, C> {
    view: View<'a, clap_plugin_flush_events>,
    host_state: &'a HostState,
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
    pub(crate) fn new(
        plugin: PluginPtr,
        host_state: &'a HostState,
        flush: Flush<'a>,
    ) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_FLUSH_EVENTS])?,
            host_state,
            flush,
            _context: PhantomData,
        })
    }
}

/// A `flush` that cannot reach the plugin. A macro, so the reason is a literal and the audio thread's
/// error allocates nothing.
macro_rules! no_flush {
    ($kind:expr, $what:literal $(,)?) => {
        static_error!($kind, "flush the events", $what)
    };
}

impl PluginFlushEvents<'_, Inactive> {
    /// Flushes `input` through an inactive plugin (`[main-thread & !active]`); what the plugin pushes goes
    /// into `output`, after its earlier events. The input's C events are built in the adapters of
    /// [`Host::with_flush_capacity`](crate::Host::with_flush_capacity). What `output` refuses is counted
    /// in [`Counts::flush_events_lost`](crate::Counts::flush_events_lost).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when `input` holds more events than the
    /// flush capacity, raw payloads over its bytes, a raw event of the core space, a value outside CLAP's
    /// range, or a block of more than `u32::MAX` frames, or when the view has no flush adapters;
    /// [`ErrorKind::Malformed`] when the plugin has no `flush`.
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush!(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Inactive(flusher) = &mut self.flush else {
            return Err(no_flush!(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_inactive(
            self.view.plugin_ptr(),
            flush,
            self.host_state,
            flusher,
            input,
            output,
        )
    }
}

impl PluginFlushEvents<'_, Audio> {
    /// Flushes `input` on the audio thread (`[audio-thread]`), in the activation's scratch. Nothing is
    /// allocated. What `output` refuses is counted in
    /// [`ProcessorCounts::events_lost`](crate::ProcessorCounts::events_lost).
    ///
    /// # Errors
    ///
    /// The kinds of the inactive [`flush`](PluginFlushEvents::flush), with the activation's
    /// [`EventCapacity`](crate::EventCapacity) as the limit.
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush!(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Audio { capacity, state } = &mut self.flush else {
            return Err(no_flush!(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_audio(
            self.view.plugin_ptr(),
            flush,
            self.host_state,
            *capacity,
            state,
            input,
            output,
        )
    }
}

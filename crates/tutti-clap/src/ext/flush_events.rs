//! `flush-events.h` (draft, `clap.flush-events/1`): event exchange with a plugin that is not processing.
//!
//! A plugin that is asleep or inactive still has events to hear (a note, a parameter change) and events to
//! give (a note it finished). `flush` is the call that moves them without a `process`: the host hands it
//! input events and takes what the plugin pushes. It is the events' counterpart of the parameters' `flush`
//! ([`PluginParams::flush`](crate::ext::params::PluginParams)). This is a draft: it may change in any CLAP
//! release.
//!
//! # Using it
//!
//! 1. Offer the extension with
//!    [`HostExtensions::FLUSH_EVENTS`](crate::host::HostExtensions::FLUSH_EVENTS) in
//!    [`Host::offer`](crate::host::Host::offer). Without it a plugin cannot ask for a flush.
//! 2. Take the view with [`Plugin::flush_events`](crate::plugin::Plugin::flush_events) on an inactive
//!    plugin (`[main-thread & !active]`), or with
//!    [`AudioThread::flush_events`](crate::plugin::AudioThread::flush_events) on the audio thread of an
//!    activation (`[audio-thread & active]`). The view is `None` when the plugin has no such extension.
//! 3. Call [`flush`](PluginFlushEvents::flush) with the input [`Events`] and an
//!    [`OutEvents`] that takes what the plugin pushes.
//!
//! # The host's duty
//!
//! A plugin asks for a flush with `clap_host_flush_events::request_flush`, which the binding raises as
//! [`Requests::FLUSH_EVENTS`](crate::host::Requests::FLUSH_EVENTS) in
//! [`Notices::requests`](crate::host::Notices::requests), which
//! [`Plugin::take_notices`](crate::plugin::Plugin::take_notices) reads.
//! After one the app calls `flush` (on the main thread while the plugin is inactive, on the audio thread
//! while it is active) or runs a `process`; a request is a level, so two requests before a take are one.
//!
//! # Errors
//!
//! [`ErrorKind::InvalidInput`] (without calling the plugin) for input that breaks a limit: more events than
//! the flush capacity, raw payloads over its bytes, a raw event of the core space, a value outside CLAP's
//! range or a block of more than `u32::MAX` frames; [`ErrorKind::Malformed`] when the plugin has no `flush`.
//! The limit of an inactive flush is
//! [`Host::with_flush_capacity`](crate::host::Host::with_flush_capacity); the audio view's is the
//! activation's [`EventCapacity`](crate::events::EventCapacity).
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::plugin::{Inactive, Plugin};
//! use tutti_clap::process::OutEvents;
//! use tutti_clap::tutti_events::Events;
//!
//! // Let an inactive plugin deliver what it queued: no input, and what it pushes is read back.
//! fn drain(plugin: &mut Plugin<Inactive>) -> Result<usize, tutti_clap::Error> {
//!     let Some(mut flush) = plugin.flush_events() else { return Ok(0) };
//!     let mut out = OutEvents::with_capacity(64, 0);
//!     flush.flush(Events::default(), &mut out)?;
//!     Ok(out.iter().count())
//! }
//! # let _ = drain;
//! ```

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

/// The plugin's event flush (`clap_plugin_flush_events`); the module page has the how-to.
///
/// `flush` is `[active ? audio-thread : main-thread]`, as [`PluginParams::flush`]: it exists on the view of
/// an [`Inactive`] plugin (main thread) and on the [`Audio`] view of an activation (audio thread), and on
/// no other. A plugin asks for one with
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
    /// Flushes `input` through an inactive plugin (`[main-thread & !active]`); what the plugin pushes goes
    /// into `output`, after its earlier events. The input's C events are built in the adapters of
    /// [`Host::with_flush_capacity`](crate::host::Host::with_flush_capacity). What `output` refuses is counted
    /// in [`Plugin::refused_events`](crate::plugin::Plugin::refused_events).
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
    /// allocated. What `output` refuses is counted in
    /// [`Processor::refused_events`](crate::plugin::Processor::refused_events).
    ///
    /// # Errors
    ///
    /// The kinds of the inactive [`flush`](PluginFlushEvents::flush), with the activation's
    /// [`EventCapacity`](crate::events::EventCapacity) as the limit.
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

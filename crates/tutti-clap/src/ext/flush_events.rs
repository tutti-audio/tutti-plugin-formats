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

/// Passes a plugin events while no audio runs, so that its window shows a change at once.
///
/// An *event* is a message to the plugin, such as a note or a knob moving. This is for events that
/// are not parameter changes too, which [`PluginParams::flush`] carries. Ask for it with
/// [`Plugin::flush_events`](crate::Plugin::flush_events), which answers `None` when the plugin has
/// no such call. This is `clap_plugin_flush_events`, a draft.
///
/// # Examples
///
/// Flushing an inactive plugin:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{EventCapacity, OutEvents};
/// use tutti_clap::tutti_events::Events;
///
/// let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
/// let mut flusher = plugin.flush_events().ok_or("no flush")?;
/// flusher.flush(Events::default(), &mut out)?; // `Events::new` makes a list with events in it
/// assert!(out.is_empty());
/// # Ok(())
/// # }
/// ```
///
/// Draining what an inactive plugin queued:
///
/// ```no_run
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::EventCapacity;
/// use tutti_clap::OutEvents;
/// use tutti_clap::tutti_events::Events;
///
/// // Let an inactive plugin deliver what it queued: no input, and what it pushes is read back.
/// fn drain(plugin: &mut Plugin<Inactive>) -> Result<usize, tutti_clap::Error> {
///     let Some(mut flush) = plugin.flush_events() else { return Ok(0) };
///     let mut out = OutEvents::with_capacity(EventCapacity::new(64, 0));
///     flush.flush(Events::default(), &mut out)?;
///     Ok(out.iter().count())
/// }
/// # let _ = drain;
/// ```
///
/// # Using it
///
/// A plugin that is asleep or inactive still has events to hear (a note, a parameter change) and
/// events to give (a note it finished). `flush` moves them without a `process`: the host hands it
/// input [`Events`] and an [`OutEvents`] takes what the
/// plugin pushes.
///
/// Offer the extension with [`HostExtensions::FLUSH_EVENTS`](crate::HostExtensions::FLUSH_EVENTS)
/// in [`Host::with_extensions`](crate::Host::with_extensions). Without it a plugin cannot ask for a
/// flush.
///
/// # What the host must do
///
/// A plugin asks for a flush with `clap_host_flush_events::request_flush`, which the binding raises
/// as [`Requests::FLUSH_EVENTS`](crate::Requests::FLUSH_EVENTS) in
/// [`Notices::requests`](crate::Notices::requests), read by
/// [`Plugin::take_notices`](crate::Plugin::take_notices). After one the app calls `flush` (on the
/// main thread while the plugin is inactive, on the audio thread while it is active) or runs a
/// `process`. A request is a level, so two requests before a take are one.
///
/// # Threads
///
/// `flush` is `[active ? audio-thread : main-thread]`, as [`PluginParams::flush`]: it exists on the
/// view of an [`Inactive`] plugin (main thread) and on the [`Audio`] view of an activation (audio
/// thread), and on no other. A plugin asks for one with
/// [`Requests::FLUSH_EVENTS`](crate::Requests::FLUSH_EVENTS), which the host answers with a flush
/// or a `process`.
///
/// [`PluginParams::flush`]: crate::PluginParams
///
/// # Specification
///
/// `flush-events.h` (draft, `clap.flush-events/1`).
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

/// A `flush` that cannot reach the plugin. A macro, so the reason is a literal and the audio
/// thread's error allocates nothing.
macro_rules! no_flush {
    ($kind:expr, $what:literal $(,)?) => {
        static_error!($kind, "flush the events", $what)
    };
}

impl PluginFlushEvents<'_, Inactive> {
    /// Flushes `input` through an inactive plugin (`[main-thread & !active]`); what the plugin
    /// pushes goes into `output`, after its earlier events. The input's C events are built in the
    /// adapters of [`Host::with_flush_capacity`](crate::Host::with_flush_capacity). What `output`
    /// refuses is counted in [`Counts::flush_events_lost`](crate::Counts::flush_events_lost).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when `input` holds more events than
    /// the flush capacity, raw payloads over its bytes, a raw event of the core space, a value
    /// outside CLAP's range, or a block of more than `u32::MAX` frames, or when the view has no
    /// flush adapters; [`ErrorKind::Malformed`] when the plugin has no `flush`.
    ///
    /// # Examples
    ///
    /// See [`PluginFlushEvents`] for an example.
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
    /// Flushes `input` on the audio thread (`[audio-thread]`), in the activation's scratch. Nothing
    /// is allocated. What `output` refuses is counted in
    /// [`ProcessorCounts::events_lost`](crate::ProcessorCounts::events_lost).
    ///
    /// # Errors
    ///
    /// The kinds of the inactive [`flush`](PluginFlushEvents::flush), with the activation's
    /// [`EventCapacity`](crate::EventCapacity) as the limit.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_clap_test_plugin::library_path();
    /// # // The test plugin offers its draft extensions only when told to.
    /// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
    /// # let test = unsafe { libloading::Library::new(&path) }?;
    /// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
    /// # offer(0x7FFF);
    /// # let entry = Entry::open(&path)?;
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// # let (mut plugin, mut processor) = plugin.activate::<f32>(
    /// #     tutti_clap::tutti_units::SampleRate::new(48_000.0).ok_or("rate")?,
    /// #     tutti_clap::tutti_units::Samples::new(1),
    /// #     tutti_clap::tutti_buffers::MaxBlock::new(tutti_clap::tutti_units::Samples::new(256))
    /// #         .ok_or("block")?,
    /// #     tutti_clap::EventCapacity::new(16, 256),
    /// # )?;
    /// use tutti_clap::{EventCapacity, OutEvents};
    /// use tutti_clap::tutti_events::Events;
    ///
    /// let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256)); // before the first block
    /// let (mut audio, _main) = plugin.enter_on_main_thread(&mut processor)?;
    /// audio.flush_events().ok_or("no flush")?.flush(Events::default(), &mut out)?;
    /// # Ok(())
    /// # }
    /// ```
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

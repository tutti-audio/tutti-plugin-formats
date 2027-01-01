//! What the plugin counted and raised: [`Counts`], notices, host events and edits.

use std::marker::PhantomData;

use tutti_param::ParamId;
use tutti_units::{Losses, Normalized};

use crate::host::{HostEvent, Notices};

use super::Plugin;
use super::states::State;

impl<S: State> Plugin<S> {
    /// Returns what the plugin had refused or lost, in one value. See [`Counts`].
    #[must_use]
    pub fn counts(&self) -> Counts {
        let host_state = &self.inner.host_state;
        Counts {
            wrong_thread_calls: host_state.refused.wrong_thread.off_realtime.reader().get(),
            panics: host_state.panics.counts.off_realtime.reader().get(),
            busy_calls: host_state.refused.busy.reader().get(),
            host_events_lost: host_state.lost.commands.reader().get(),
            menus_lost: host_state.lost.menus.reader().get(),
            edits_lost: host_state.lost.edits.reader().get(),
            view_resizes_lost: host_state
                .notices
                .view_resizes_lost
                .off_realtime
                .reader()
                .get(),
            data_requests_lost: Losses::refused(host_state.data_exchange.refused.reader().get()),
            data_blocks_lost: host_state.data_exchange.full.reader().get(),
            malformed_data_calls: host_state.data_exchange.malformed.reader().get(),
            parked_objects: host_state.lot.len() as u64,
        }
    }

    /// Returns what the plugin asked for since the last call, and clears it.
    ///
    /// It never waits. What to do with each notice is under [`Notices`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Active, Plugin};
    ///
    /// fn after_a_call(plugin: &mut Plugin<Active>) -> bool {
    ///     // True when the plugin is to be deactivated and activated again.
    ///     plugin.take_notices().needs_reactivation()
    /// }
    /// # let _ = after_a_call;
    /// ```
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.host_state.notices.take()
    }

    /// Returns the commands the plugin queued, oldest first, removing each as it is read.
    ///
    /// Read these before [`take_edits`](Self::take_edits). The iterator is lazy, as
    /// [`mpsc::Receiver::try_iter`](std::sync::mpsc::Receiver::try_iter) is: a command not yet read
    /// stays queued when the iterator is dropped, and one raised while it is read is read by it. A
    /// command made while the queue was full is counted in [`Counts::host_events_lost`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{HostEvent, Plugin, State};
    ///
    /// fn drain<S: State>(plugin: &mut Plugin<S>) {
    ///     for event in plugin.host_events() {
    ///         if let HostEvent::OpenEditor { name } = event {
    ///             println!("the plugin asks for its {name} view");
    ///         }
    ///     }
    /// }
    /// # let _ = drain::<tutti_vst3::Inactive>;
    /// ```
    pub fn host_events(&mut self) -> impl Iterator<Item = HostEvent> + '_ {
        let inner = &self.inner;
        inner.host_state.notices.begin_queue_drain();
        std::iter::from_fn(move || {
            if !inner.host_state.notices.queued() {
                return None;
            }
            inner
                .state
                .with_main(&inner.host_state, inner.main, |_| {
                    inner.handler.raised.lock().pop_command(&inner.host_state)
                })
                .flatten()
        })
    }

    /// Returns the parameters the plugin's editor changed since the last call, each with its latest
    /// value.
    ///
    /// Several values of one parameter count as the last one. Send each to the plugin's processor
    /// as a parameter change of the next block, as [`Notices`] explains.
    ///
    /// Unlike [`host_events`](Self::host_events), this takes a snapshot: an edit raised while you
    /// read it waits for the next call, and dropping the value drops what is left. It returns
    /// [`Edits`], which keeps the plugin borrowed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Plugin, State};
    /// use tutti_vst3::tutti_param::ParamId;
    /// use tutti_vst3::tutti_units::Normalized;
    ///
    /// /// The edits as `(id, value)` pairs, for a queue to the audio thread.
    /// fn forward<S: State>(plugin: &mut Plugin<S>, queue: &mut Vec<(ParamId, Normalized)>) {
    ///     queue.extend(plugin.take_edits());
    /// }
    /// # let _ = forward::<tutti_vst3::Inactive>;
    /// ```
    pub fn take_edits(&mut self) -> Edits<'_> {
        let inner = &self.inner;
        let mut items = Vec::new();
        if inner.host_state.notices.begin_queue_drain() {
            items = inner
                .state
                .with_main(&inner.host_state, inner.main, |_| {
                    inner.handler.raised.lock().take_edits(&inner.host_state)
                })
                .unwrap_or_default();
        }
        Edits {
            items: items.into_iter(),
            _plugin: PhantomData,
        }
    }
}

/// What one plugin refused or lost, read with [`Plugin::counts`].
///
/// Everything the binding refuses, drops or survives is counted here, never lost without a trace
/// and never a panic. Each count adds up over the plugin's life and is never reset by a read,
/// except [`parked_objects`](Self::parked_objects). A count of items lost is a [`Losses`] (its
/// `lost` field is what a full queue dropped, `refused` what the binding declined). Every other
/// count is a `u64`.
///
/// Each event is counted once, where it happens. What happened on a realtime thread (a plugin's
/// call from `process`) is in [`ProcessorCounts`], and everything else is here.
///
/// # Objects lent to a plugin
///
/// A plugin may keep a pointer to an object it was lent, `addRef` it and keep it, release it once
/// too often, or call it from any thread long after the call it was lent in. So the binding never
/// frees an object it lent while the plugin's module has a user, and never one the plugin holds a
/// count on. The objects are a state stream and its
/// attribute list, a message and its attribute list, the event and parameter-change lists of a
/// block, the editor's frame and a context menu.
///
/// At the end of its life such an object is *parked*: inert (every call answers a refusal), and
/// kept. If its reference count is back at the host's own, the next request of its kind takes it
/// back and uses it again, so these count once per kind (the process
/// lists once per distinct capacity). If the count is higher, the plugin still
/// has it, and it is never used again: one is parked for each object the plugin keeps,
/// so their number is bounded by what the plugin itself keeps. When the plugin's [`Module`] has no
/// user left, after its exit hook has run and the library is unloaded, the parked objects the plugin
/// holds no count on are freed.
///
/// One it still holds a count on is never freed: a counted reference means alive, and a library
/// often stays loaded after it is unloaded, where a static smart pointer of the plugin's releases as
/// the app exits. It is leaked, also if the plugin releases it later, and with it the plugin's
/// counters and your [`with_notify`](crate::Host::with_notify) and
/// [`with_edit_stamp`](crate::Host::with_edit_stamp) functions, which are no longer called. Nothing
/// else is leaked with it. For the block's lists, which take the most, that is the objects and the
/// input arena of the known limit below.
///
/// # Known limit
///
/// While another instance of the module lives, what an ended instance parked stays. The process
/// lists are parked without their arrays, so little of them is left: the objects, and the input
/// events' payload arena, which is twice [`EventCapacity::raw_bytes`] and a plugin may hold a
/// pointer into. That is about 150 KiB for each ended instance with 64 KiB of payload, and an app
/// that keeps one instance and reloads others of its module keeps that much for each reload.
///
/// [`parked_objects`](Self::parked_objects) says how many are parked now. A plugin that keeps
/// objects, or calls them late, makes the number grow, and is worth quarantining. A use after the
/// plugin's end of an object it holds a count on reaches a live, inert object, whenever it comes. A
/// pointer kept without a count is good while the module has a user, and not after. The count is
/// evidence, not proof: a stray `release` that cancelled a real reference makes a held object look
/// free. While the module has a user it is then only used again, which is memory-safe; at the
/// module's end it is freed. The objects that live as long as the plugin (the host context, the
/// component handler, the connection proxies) are ordinary
/// counted objects. A plugin that releases one more than it took frees the host's own reference,
/// which is an accepted risk of VST 3's COM model.
///
/// [`ProcessorCounts`]: super::audio::ProcessorCounts
/// [`Module`]: crate::module::Module
/// [`EventCapacity::raw_bytes`]: crate::EventCapacity::raw_bytes
///
/// Read the counts between blocks, off the audio thread.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    /// Host callbacks refused for the thread they came from, off the realtime threads.
    ///
    /// A plugin that makes such a call has a bug, since the header marks each callback's thread.
    /// Nothing was acted on. Calls from realtime threads are in
    /// [`ProcessorCounts::wrong_thread_calls`].
    ///
    /// [`ProcessorCounts::wrong_thread_calls`]: super::audio::ProcessorCounts::wrong_thread_calls
    pub wrong_thread_calls: u64,
    /// Host callbacks that panicked, off the realtime threads: a bug in your `notify`,
    /// [`HostGui`](crate::HostGui) or [`HostContextMenu`](crate::HostContextMenu). The panic never
    /// reached C.
    ///
    /// Panics on realtime threads are in [`ProcessorCounts::panics`].
    ///
    /// [`ProcessorCounts::panics`]: super::audio::ProcessorCounts::panics
    pub panics: u64,
    /// Calls refused because your app was using the state they need, or because they called back
    /// in.
    ///
    /// The call answered the interface's refusal. A plugin called back from inside one of your
    /// calls, or a host trait was running.
    pub busy_calls: u64,
    /// Commands the queue could not take: you read too rarely, or
    /// [`command_capacity`](crate::Host::command_capacity) is too small.
    ///
    /// An end ([`EndEdit`](crate::HostEvent::EndEdit),
    /// [`FinishGroupEdit`](crate::HostEvent::FinishGroupEdit),
    /// [`ProgressFinish`](crate::HostEvent::ProgressFinish)) is lost only with its start. Context
    /// menus have a count of their own ([`menus_lost`](Self::menus_lost)).
    pub host_events_lost: Losses,
    /// Context menus and menu items refused at the caps ([`MAX_MENUS`](crate::MAX_MENUS) and
    /// [`MAX_ITEMS`](crate::MAX_ITEMS)), and your own items cut to the cap.
    pub menus_lost: Losses,
    /// Edits that found no room, or that the plugin sent out of range: an unknown parameter id past
    /// the spare slots ([`edit_capacity`](crate::Host::edit_capacity)), or a bad value.
    ///
    /// A `performEdit` that the controller sends while your own `set_value` runs (the controller
    /// echoing it) is not an edit and is not counted.
    pub edits_lost: Losses,
    /// Editor sizes asked for off the main thread and dropped, because the place to keep them was
    /// in use at that moment ([`Notices::view_resize`](crate::Notices::view_resize)).
    ///
    /// Those made on a realtime thread are [`ProcessorCounts::view_resizes_lost`].
    ///
    /// [`ProcessorCounts::view_resizes_lost`]: super::audio::ProcessorCounts::view_resizes_lost
    pub view_resizes_lost: Losses,
    /// Well-formed data-exchange calls the binding declined.
    ///
    /// That is: a queue opened or closed while the plugin is active, one over the host's
    /// [limit](crate::DataExchangeLimit), one the plugin's controller cannot receive, and a
    /// `closeQueue` from inside that queue's own receiver (answered `kResultFalse`, since closing
    /// under the delivery would wait for itself). See
    /// [`DataExchangeLimit`](crate::DataExchangeLimit).
    pub data_requests_lost: Losses,
    /// Times the plugin asked for a block (`lockBlock`) and every block of its queue was taken:
    /// your receiver is slower than the processor.
    pub data_blocks_lost: Losses,
    /// Data-exchange calls that broke the header, such as a size of 0 or above the caps, a null or
    /// misaligned argument, an unknown queue or block, or a block freed twice.
    ///
    /// A call from the wrong thread is in [`wrong_thread_calls`](Self::wrong_thread_calls).
    pub malformed_data_calls: u64,
    /// **Not cumulative**: the objects lent to this plugin that are parked now. See
    /// [Objects lent to a plugin](Self#objects-lent-to-a-plugin).
    pub parked_objects: u64,
}

/// The parameters a plugin's editor changed, as `(id, value)` pairs, from
/// [`Plugin::take_edits`].
#[derive(Clone)]
pub struct Edits<'a> {
    items: std::vec::IntoIter<(u32, f64, Option<u64>)>,
    _plugin: PhantomData<&'a mut ()>,
}

impl<'a> Edits<'a> {
    /// Returns the edits as `(id, value, stamp)`. The stamp is what the function given to
    /// [`Host::with_edit_stamp`](crate::Host::with_edit_stamp) returned as the plugin made the
    /// edit, and `None` where the host has no such function.
    pub fn stamped(self) -> impl ExactSizeIterator<Item = (ParamId, Normalized, Option<u64>)> + 'a {
        // A value out of range is refused when it is made, so the clamp changes nothing.
        self.items
            .map(|(id, value, stamp)| (ParamId::new(id), Normalized::clamped(value), stamp))
    }
}

impl Iterator for Edits<'_> {
    type Item = (ParamId, Normalized);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, value, _) = self.items.next()?;
        Some((ParamId::new(id), Normalized::new(value)?))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl ExactSizeIterator for Edits<'_> {}
impl std::iter::FusedIterator for Edits<'_> {}

impl std::fmt::Debug for Edits<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edits")
            .field("left", &self.items.len())
            .finish_non_exhaustive()
    }
}

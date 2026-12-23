//! What the plugin counted and raised: [`Counts`], notices, host events and edits.

use std::marker::PhantomData;

use tutti_param::ParamId;
use tutti_units::{Losses, Normalized};

use crate::host::{HostEvent, Notices};

use super::Plugin;
use super::states::State;

impl<S: State> Plugin<S> {
    /// Every count of the plugin in one value: cumulative except [`Counts::parked_objects`]. See [`Counts`].
    #[must_use]
    pub fn counts(&self) -> Counts {
        let host_state = &self.inner.host_state;
        Counts {
            wrong_thread_calls: host_state.refused.wrong_thread.off_realtime.get(),
            panics: host_state.panics.counts.off_realtime.get(),
            busy_calls: host_state.refused.busy.get(),
            host_events_lost: host_state.lost.commands.get(),
            menus_lost: host_state.lost.menus.get(),
            edits_lost: host_state.lost.edits.get(),
            view_resizes_lost: host_state.notices.view_resizes_lost.off_realtime.get(),
            data_requests_lost: Losses::refused(host_state.data_exchange.refused.get()),
            data_blocks_lost: host_state.data_exchange.full.get(),
            malformed_data_calls: host_state.data_exchange.malformed.get(),
            parked_objects: host_state.lot.len() as u64,
        }
    }

    /// What the plugin raised since the last take, cleared: wait-free, callable from any thread that has the
    /// plugin (it is `!Send`, so the thread that made it). What the app does for each notice is in the crate
    /// guide ("Acting on notices").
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

    /// The ordered commands the plugin queued, oldest first, each removed from the queue as it is read: read
    /// these before [`take_edits`](Self::take_edits). The iterator is lazy, as
    /// [`mpsc::Receiver::try_iter`](std::sync::mpsc::Receiver::try_iter) is: a command not yet read stays queued
    /// when the iterator is dropped, and one raised while it is read is read by it. A command made while the
    /// queue was full is counted in [`Counts::host_events_lost`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::HostEvent;
    /// use tutti_vst3::{Plugin, State};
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

    /// The parameters the plugin edited since the last take, with their latest value; intermediate values of
    /// one id collapse to the last. The host carries each to the plugin's processor as a parameter change.
    ///
    /// Unlike [`host_events`](Self::host_events), which is lazy, this is a snapshot taken by the call and removed
    /// from the plugin: an edit raised while it is read waits for the next call, and dropping it unread drops
    /// what is left. It names its type, [`Edits`], because it keeps
    /// the plugin borrowed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Plugin, State};
    /// use tutti_vst3::tutti_units::Normalized;
    /// use tutti_vst3::tutti_param::ParamId;
    ///
    /// /// The edits as the `(id, value)` pairs a queue to the audio thread carries.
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

/// The counts of one [`Plugin`], read with [`Plugin::counts`]: each cumulative and never reset, except
/// [`parked_objects`](Self::parked_objects).
///
/// A count of items the binding refused or lost is a [`Losses`]; every other count is a `u64`.
///
/// Each event is counted once, where it happens. What happened on a realtime thread (a plugin's call from
/// `process`) is in [`ProcessorCounts`], and what happened anywhere else is here, so adding the two
/// readings never counts a call twice.
///
/// [`ProcessorCounts`]: super::audio::ProcessorCounts
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    /// Host callbacks refused for the thread they came from, made off the realtime threads (those are
    /// [`ProcessorCounts::wrong_thread_calls`]). A plugin that makes such a call has a bug (the header marks
    /// each callback's thread): nothing was acted on.
    ///
    /// [`ProcessorCounts::wrong_thread_calls`]: super::audio::ProcessorCounts::wrong_thread_calls
    pub wrong_thread_calls: u64,
    /// Host callbacks that panicked (in app code the callback ran) off the realtime threads (those are
    /// [`ProcessorCounts::panics`]). The panic never reached C.
    ///
    /// [`ProcessorCounts::panics`]: super::audio::ProcessorCounts::panics
    pub panics: u64,
    /// Calls refused because the app held the state they need, or because they were re-entrant: the call
    /// answered the interface's refusal.
    pub busy_calls: u64,
    /// The commands the queue could not take: an end ([`EndEdit`](crate::HostEvent::EndEdit),
    /// [`FinishGroupEdit`](crate::HostEvent::FinishGroupEdit), [`ProgressFinish`](crate::HostEvent::ProgressFinish))
    /// is lost only with its start. Context menus have a count of their own
    /// ([`menus_lost`](Self::menus_lost)).
    pub host_events_lost: Losses,
    /// The context menus and menu items refused at the caps ([`MAX_MENUS`](crate::MAX_MENUS)
    /// and [`MAX_ITEMS`](crate::MAX_ITEMS)), and the host's items cut to the cap.
    pub menus_lost: Losses,
    /// The edits the carrier could not take, or the plugin sent out of range. A `performEdit` the controller
    /// sends while the app's own `set_value` is running (the controller echoing it) is not an edit and is not counted.
    pub edits_lost: Losses,
    /// The sizes an editor asked for off the main thread ([`Notices::view_resize`](Notices::view_resize))
    /// that were dropped because the cell was held at that moment: the carrier never waits. Those made on a
    /// realtime thread are [`ProcessorCounts::view_resizes_lost`].
    ///
    /// [`ProcessorCounts::view_resizes_lost`]: super::audio::ProcessorCounts::view_resizes_lost
    pub view_resizes_lost: Losses,
    /// The data-exchange calls the binding declined though they were well formed (`refused`): an `openQueue`
    /// or `closeQueue` while the plugin is active, one over the host's
    /// [limit](crate::DataExchangeLimit), one the plugin's controller cannot receive, and a
    /// `closeQueue` of a queue from inside its own receiver's delivery (answered `kResultFalse`: the delivery
    /// is on the stack, and closing under it would wait for itself). See
    /// [Data exchange](#data-exchange).
    pub data_requests_lost: Losses,
    /// The times the plugin asked for a block (`lockBlock`) and every block of its queue was taken.
    pub data_blocks_lost: Losses,
    /// The data-exchange calls that broke the header: a queue size or count of 0 or above the caps, a
    /// misaligned or null argument, an unknown queue or block, a block freed twice. (A call from the wrong
    /// thread is counted in [`wrong_thread_calls`](Self::wrong_thread_calls).)
    pub malformed_data_calls: u64,
    /// **Not cumulative**: the objects lent to this plugin that are parked now (a state stream or its
    /// attribute list, a message, or the event and parameter-change lists of a block).
    ///
    /// A plugin may call an object it is lent from any thread, keep its pointer, or `addRef` it and keep it.
    /// Nothing lent to a plugin is freed while its module lives: at the end of its life the object is parked,
    /// inert (every call answers a refusal), and then
    /// - if the count is at the host's own (the plugin never touched it, or its references look balanced) the
    ///   next request of its kind takes it back and arms it again, so such objects count once per kind (the
    ///   block's lists, one set per distinct capacity). The count is evidence, not proof: a stray `release`
    ///   that cancelled a real reference makes a held object look balanced, and that stays memory-safe,
    ///   because the object is never freed, only armed again;
    /// - if the count is above it (the plugin still holds the object) it is never reused: one is parked per
    ///   object the plugin keeps, so what this adds up to is bounded by what the plugin itself keeps.
    ///
    /// The parked objects are freed when the plugin's [`Module`] has no holder left, after its exit hook has
    /// run and the library is unloaded.
    ///
    /// [`Module`]: crate::module::Module
    pub parked_objects: u64,
}

/// The edited parameters: `(id, latest value)`.
#[derive(Clone)]
pub struct Edits<'a> {
    items: std::vec::IntoIter<(u32, f64)>,
    _plugin: PhantomData<&'a mut ()>,
}

impl Iterator for Edits<'_> {
    type Item = (ParamId, Normalized);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, value) = self.items.next()?;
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

//! The audio-thread half of an activated plugin: the [`Processor`] and the [`AudioThread`] it hands out.

use std::fmt;
use std::mem::ManuallyDrop;
use std::sync::{Arc, MutexGuard, OnceLock};

use tutti_buffers::{Float, FloatWidth};
use tutti_rt_scope::ControlDrop;
use tutti_units::{Losses, Samples};
use tutti_vst3_sys::Steinberg::Vst::{IAudioProcessorTrait, ProcessContext, ProcessData};
use tutti_vst3_sys::Steinberg::tresult;

use crate::audio_buffer::{AudioInput, SilenceFlags};
use crate::error::{Call, Error, ErrorKind};
use crate::host_state::{HostState, RealtimeTotals};
use crate::objects::Fit;
use crate::process::{OutChanges, OutEvents, Process, ProcessMode};
use crate::tresult::{Reading, read, refusal};

use super::activation::{Activation, ActivationState, Tables};
use super::buses::Layout;

/// The audio-thread half of an activated plugin: `Send` and `Sync`, holds nothing of the app's and nothing
/// main-thread. `Sync` so the counters ([`counts`](Self::counts)) read from any thread through `&self`; the role itself is taken with `&mut self`
/// ([`enter`](Self::enter)), so one holder at a time. See the crate docs' [Threads](crate#threads) section.
///
/// A `Processor` that outlives its [`Plugin`] answers [`ErrorKind::Gone`]. Dropping it while the [`Plugin`]
/// lives frees nothing and runs no app code. When it is the last holder (the `Plugin` is gone) dropping it
/// frees the activation and the app's `notify` closure on the dropping thread, so the app drops it off the
/// audio thread.
///
/// [`Plugin`]: super::Plugin
pub struct Processor {
    pub(super) activation: Arc<Activation>,
    _control: ControlDrop<Processor>,
}

impl fmt::Debug for Processor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processor")
            .field("plugin", &self.activation.host_state.id)
            .finish_non_exhaustive()
    }
}

impl Processor {
    pub(super) fn new(activation: Arc<Activation>) -> Self {
        Self {
            _control: ControlDrop::new(),
            activation,
        }
    }

    /// Takes the audio-thread role for one block, without waiting.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Gone`] when the activation has ended, [`ErrorKind::Busy`] when the role is held,
    /// [`ErrorKind::WrongThread`] when this is the plugin's own main thread: not transient, so a caller that
    /// gets it never gets anything else on that thread. A thread that is both main and audio thread (an offline
    /// bounce) takes the role there with `Plugin::enter_on_main_thread(&mut processor)`, whose [`AudioThread`] also keeps
    /// the plugin borrowed; an app whose audio callback runs on the plugin's own thread has the other remedy,
    /// to run the callback on another thread.
    pub fn enter(&mut self) -> Result<AudioThread<'_>, Error> {
        let guard = self.take(Thread::Audio)?;
        Ok(AudioThread {
            activation: &self.activation,
            guard: ManuallyDrop::new(guard),
            here: false,
        })
    }

    /// Takes the role's lock and records the holder, for a thread of the given kind.
    pub(super) fn take(&self, thread: Thread) -> Result<MutexGuard<'_, ActivationState>, Error> {
        let activation = &*self.activation;
        let Some(guard) = activation.state.try_lock() else {
            return Err(Error::new(
                Call::Enter,
                ErrorKind::Busy,
                "the audio-thread role is held",
            ));
        };
        if guard.gone {
            return Err(Error::new(
                Call::Enter,
                ErrorKind::Gone,
                "the plugin was deactivated",
            ));
        }
        if thread == Thread::Audio && activation.host_state.threads.main.is_current() {
            return Err(Error::new(
                Call::Enter,
                ErrorKind::WrongThread,
                "this is the plugin's own thread, so take the role here with Plugin::enter_on_main_thread(&mut processor) or run the audio callback on another thread",
            ));
        }
        activation.host_state.threads.hold(true);
        Ok(guard)
    }

    /// Every count of the activation in one value, readable from any thread. See [`ProcessorCounts`].
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts()
    }
}

/// The counts of one activation, read with [`Processor::counts`] or [`AudioThread::counts`]: each cumulative
/// from [`activate`] to the deactivation, never reset, and final from then on. A call made
/// while no activation lives is in [`Counts`].
///
/// [`Counts`]: super::reads::Counts
/// [`activate`]: super::Plugin::activate
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProcessorCounts {
    /// Host callbacks refused for the thread they came from, made from a realtime thread (the plugin called
    /// a main-thread callback from `process`). [`Counts::wrong_thread_calls`]
    /// counts the others, so the two never add a call twice.
    ///
    /// [`Counts::wrong_thread_calls`]: super::reads::Counts::wrong_thread_calls
    pub wrong_thread_calls: u64,
    /// Host callbacks that panicked on a realtime thread (an app trait the plugin called from `process`; the
    /// panic never reached C). [`Counts::panics`] counts the others.
    ///
    /// [`Counts::panics`]: super::reads::Counts::panics
    pub panics: u64,
    /// The sizes an editor asked for from a realtime thread that were dropped because the cell was held: the
    /// carrier never waits. [`Counts::view_resizes_lost`] counts the others.
    ///
    /// [`Counts::view_resizes_lost`]: super::reads::Counts::view_resizes_lost
    pub view_resizes_lost: Losses,
    /// The events the plugin wrote that the process lists refused.
    pub events_lost: Losses,
    /// The parameter points the plugin wrote that the process lists refused.
    pub changes_lost: Losses,
}

/// One activation's part of the instance's realtime totals: from the totals at activation to those at
/// deactivation.
#[derive(Debug)]
pub(super) struct Span {
    from: RealtimeTotals,
    to: OnceLock<RealtimeTotals>,
}

impl Span {
    pub(super) fn open(totals: RealtimeTotals) -> Self {
        Self {
            from: totals,
            to: OnceLock::new(),
        }
    }

    /// Ends the span at `totals`; only the first end counts.
    pub(super) fn close(&self, totals: RealtimeTotals) {
        let _ = self.to.set(totals);
    }

    /// What was counted inside the span, when the totals are `now`.
    fn within(&self, now: impl FnOnce() -> RealtimeTotals) -> RealtimeTotals {
        let from = self.from;
        let to = self.to.get().copied().unwrap_or_else(now);
        RealtimeTotals {
            wrong_thread_calls: to
                .wrong_thread_calls
                .saturating_sub(from.wrong_thread_calls),
            panics: to.panics.saturating_sub(from.panics),
            view_resizes_lost: since(to.view_resizes_lost, from.view_resizes_lost),
        }
    }
}

fn since(to: Losses, from: Losses) -> Losses {
    let mut lost = Losses::lost(to.lost.saturating_sub(from.lost));
    lost += Losses::refused(to.refused.saturating_sub(from.refused));
    lost
}

impl Activation {
    pub(super) fn counts(&self) -> ProcessorCounts {
        let within = self.span.within(|| self.host_state.realtime_totals());
        ProcessorCounts {
            wrong_thread_calls: within.wrong_thread_calls,
            panics: within.panics,
            view_resizes_lost: within.view_resizes_lost,
            events_lost: self.refused_events.get(),
            changes_lost: self.refused_changes.get(),
        }
    }
}

/// The audio-thread role, held: `[processing-thread]` calls.
///
/// Made by [`Processor::enter`] (on another thread than the plugin's) or [`Plugin::enter_on_main_thread`] (on the
/// plugin's own, borrowing it), released when dropped. Forgetting it leaves the role held for good (a
/// deadlock, not undefined behaviour). It is `!Send`.
///
/// [`Plugin::enter_on_main_thread`]: super::Plugin::enter_on_main_thread
pub struct AudioThread<'a> {
    pub(super) activation: &'a Activation,
    pub(super) guard: ManuallyDrop<MutexGuard<'a, ActivationState>>,
    /// Made by `enter_on_main_thread`, on the plugin's own thread.
    pub(super) here: bool,
}

/// What kind of thread takes the role: another one than the plugin's, or the plugin's own.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Thread {
    Audio,
    Plugin,
}

/// Marks the calling thread as inside an audio-thread call into the plugin, for the call's duration: it enters a
/// [`RealtimeScope`](tutti_rt_scope::RealtimeScope) (nested in the app's own, if it entered one) unless the setup is
/// offline, and on the
/// plugin's own thread (`enter_on_main_thread`) it also marks that a host callback the plugin makes there is the
/// audio thread's, not the main thread's.
struct AudioCall<'a> {
    here: Option<&'a HostState>,
    _scope: Option<tutti_rt_scope::RealtimeScope>,
}

impl<'a> AudioCall<'a> {
    #[inline]
    fn begin(activation: &'a Activation, here: bool) -> Self {
        let host_state = &*activation.host_state;
        if here {
            host_state.threads.set_audio_call(true);
        }
        Self {
            here: here.then_some(host_state),
            _scope: (activation.setup.mode == ProcessMode::Realtime)
                .then(tutti_rt_scope::RealtimeScope::enter),
        }
    }
}

impl Drop for AudioCall<'_> {
    #[inline]
    fn drop(&mut self) {
        if let Some(host_state) = self.here {
            host_state.threads.set_audio_call(false);
        }
    }
}

impl fmt::Debug for AudioThread<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioThread")
            .field("processing", &self.guard.processing)
            .finish_non_exhaustive()
    }
}

impl Drop for AudioThread<'_> {
    fn drop(&mut self) {
        self.activation.host_state.threads.release();
        // SAFETY: dropped once, here, and `self.guard` is not used again.
        unsafe { ManuallyDrop::drop(&mut self.guard) };
        // A plugin dropped on this thread while it held the role (one taken out of the `&mut Plugin` that
        // `enter_on_main_thread` returned) waits here: the role is free, and this is the plugin's own thread, so its
        // teardown runs now, in the order a drop runs it.
        if self.here
            && let Some(inner) = self.activation.parked.take()
        {
            let _ = inner.finish(true);
        }
    }
}

impl<'a> AudioThread<'a> {
    /// Whether the plugin is processing.
    #[must_use]
    pub fn is_processing(&self) -> bool {
        self.guard.processing
    }

    /// Every count of the activation, as [`Processor::counts`] reads them.
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts()
    }

    /// Starts processing (`setProcessing(true)`) unless the plugin is processing already, and gives the
    /// handle that processes blocks.
    ///
    /// The plugin keeps processing after the [`Processing`] drops, and across role holders, until
    /// [`stop_processing`](Self::stop_processing) or deactivation: a callback calls this once per block, and
    /// only the first call reaches the plugin.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin answers anything but `kResultOk` or `kNotImplemented`.
    pub fn start_processing(&mut self) -> Result<Processing<'_, 'a>, Error> {
        if !self.guard.processing {
            let _call = AudioCall::begin(self.activation, self.here);
            // SAFETY: the role is held and not gone: the pointer is valid.
            let r = unsafe { self.activation.plugin.com().setProcessing(1) };
            crate::tresult::ok_or_not_implemented(
                Call::StartProcessing,
                r,
                "the plugin refused setProcessing(true)",
            )?;
            self.guard.processing = true;
        }
        Ok(Processing { audio: self })
    }

    /// Stops processing (`setProcessing(false)`); nothing when the plugin is not processing. Allowed without
    /// a `process` between the two.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] as for `start_processing`; the plugin then counts as processing still.
    pub fn stop_processing(&mut self) -> Result<(), Error> {
        if !self.guard.processing {
            return Ok(());
        }
        let _call = AudioCall::begin(self.activation, self.here);
        // SAFETY: as in `start_processing`.
        let r = unsafe { self.activation.plugin.com().setProcessing(0) };
        crate::tresult::ok_or_not_implemented(
            Call::StopProcessing,
            r,
            "the plugin refused setProcessing(false)",
        )?;
        self.guard.processing = false;
        Ok(())
    }

    /// Clears the plugin's audio state (its delay lines and tails): `setProcessing(false)` then
    /// `setProcessing(true)`, which ivstaudioprocessor.h names for this ("this could be used to reset some
    /// buffers (like Delay line or Reverb)"). The plugin is processing afterwards, as before the call.
    ///
    /// Nothing is called when the plugin is not processing: it was told so when it stopped, or never started.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when either call is refused. A refused stop leaves the plugin processing and
    /// nothing cleared; after a refused start it is not processing, and the next
    /// [`start_processing`](Self::start_processing) asks again.
    pub fn reset(&mut self) -> Result<(), Error> {
        if !self.guard.processing {
            return Ok(());
        }
        self.stop_processing()?;
        self.start_processing().map(drop)
    }
}

/// The audio thread's handle while the plugin is processing, from
/// [`AudioThread::start_processing`]: the only way to [`process`](Self::process) or
/// [`flush`](Self::flush).
///
/// It borrows the [`AudioThread`], so nothing stops the plugin while it lives. Dropping it leaves the plugin
/// processing: [`AudioThread::stop_processing`] stops it.
pub struct Processing<'t, 'a> {
    audio: &'t mut AudioThread<'a>,
}

impl fmt::Debug for Processing<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processing").finish_non_exhaustive()
    }
}

impl Processing<'_, '_> {
    /// Processes one block.
    ///
    /// # Errors
    ///
    /// "process a block". [`ErrorKind::InvalidInput`], the plugin not called: a frame count above the largest block; a number
    /// of buffers that is not the number of active audio buses (an inactive bus is given the binding's own
    /// silent buffer), or channel counts that differ from `getBusInfo`; a buffer that does not hold `frames`; a sample type other
    /// than the configured one; input events for another block length, more than the activation's capacity,
    /// unsorted, or with a bus, channel, note id or value the plugin cannot be given; queues unsorted,
    /// repeated by id, with an id the plugin does not export, an offset at or past `frames` or more points
    /// than the capacity; a transport whose sample rate differs from the setup's or whose system time does not
    /// increase; prefetch under an offline setup. [`ErrorKind::Refused`] when `process` answers anything but
    /// `kResultOk`.
    pub fn process<F: Float>(&mut self, block: Process<'_, '_, '_, F>) -> Result<(), Error> {
        let audio = &mut *self.audio;
        let _call = AudioCall::begin(audio.activation, audio.here);
        run_process(audio.activation, &mut audio.guard, block, false)
    }

    /// Flushes parameters without audio (`numChannels` 0 on every bus), whatever sample type the plugin is configured
    /// for.
    ///
    /// # Errors
    ///
    /// As [`process`](Self::process).
    pub fn flush(
        &mut self,
        in_changes: &[crate::param_changes::ParamQueue<'_>],
        out_changes: &mut OutChanges,
    ) -> Result<(), Error> {
        match self.audio.activation.width {
            FloatWidth::F32 => self.flush_as::<f32>(in_changes, out_changes),
            FloatWidth::F64 => self.flush_as::<f64>(in_changes, out_changes),
        }
    }

    fn flush_as<F: Float>(
        &mut self,
        in_changes: &[crate::param_changes::ParamQueue<'_>],
        out_changes: &mut OutChanges,
    ) -> Result<(), Error> {
        let block = Process::<F>::new(Samples::ZERO)
            .in_changes(in_changes)
            .out_changes(out_changes);
        let audio = &mut *self.audio;
        let _call = AudioCall::begin(audio.activation, audio.here);
        run_process(audio.activation, &mut audio.guard, block, true)
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::new(Call::Process, ErrorKind::InvalidInput, reason)
}

fn fit_error(fit: Fit) -> Error {
    match fit {
        Fit::Events => invalid("more input events than the activation's capacity"),
        Fit::Event(_) => invalid(
            "an input event names a bus, a channel, a note id or a value the plugin cannot be given",
        ),
        Fit::Changes => invalid("more parameter queues or points than the activation's capacity"),
    }
}

/// One `process` call.
fn run_process<F: Float>(
    activation: &Activation,
    state: &mut ActivationState,
    mut block: Process<'_, '_, '_, F>,
    flush: bool,
) -> Result<(), Error> {
    check_block(activation, &block, flush)?;
    let frames = block.frames.get();
    let layout = &activation.layout;
    if flush {
        fill_flush_buses(&mut state.tables);
    } else {
        fill_inactive_buses(layout, &mut state.tables);
        // Outputs before inputs: an in-place input copies the pointers of its output bus.
        if let Some(outputs) = block.audio_outputs.as_deref_mut() {
            fill_outputs(layout, &mut state.tables, outputs, frames)?;
        }
        fill_inputs(layout, &mut state.tables, block.audio_inputs, frames)?;
    }
    fill_lists(state, &mut block)?;
    let mut context = block_context(activation, &mut state.last_system_time, &block)?;
    let result = call_plugin(activation, state, frames, block.prefetch, &mut context);
    copy_results(layout, state, &mut block, flush);
    if read(result) != Reading::Ok {
        return Err(refusal(
            Call::Process,
            result,
            "the plugin's process did not answer kResultOk",
        ));
    }
    Ok(())
}

/// Refuses a block the activation cannot take, before anything is written for it. The buffers of each bus are
/// checked as they are filled in.
fn check_block<F: Float>(
    activation: &Activation,
    block: &Process<'_, '_, '_, F>,
    flush: bool,
) -> Result<(), Error> {
    let Process {
        frames,
        audio_inputs,
        audio_outputs,
        in_events,
        in_changes,
        prefetch,
        ..
    } = block;
    let (frames, prefetch) = (*frames, *prefetch);
    if F::WIDTH != activation.width {
        return Err(invalid("the block's sample type is not the configured one"));
    }
    let n = frames.get();
    if n > activation.setup.max_block.get() {
        return Err(invalid("the block is longer than the largest block"));
    }
    if prefetch && activation.setup.mode == ProcessMode::Offline {
        return Err(invalid("a prefetch block under an offline setup"));
    }
    if let Some(events) = &in_events
        && events.frames() != frames
    {
        return Err(invalid(
            "the input events were made for another block length",
        ));
    }
    if in_changes.len() > activation.input.changes.queues {
        return Err(invalid(
            "more parameter queues than the activation's capacity",
        ));
    }
    // Ids that only rise so far cannot repeat, so the queues before are searched only once one does not.
    let mut ascending = true;
    for (i, queue) in in_changes.iter().enumerate() {
        ascending &= i == 0 || in_changes[i - 1].id.get() < queue.id.get();
        if activation.params.binary_search(&queue.id.get()).is_err() {
            return Err(invalid(
                "a parameter queue names an id the plugin does not export",
            ));
        }
        if !ascending && in_changes[..i].iter().any(|q| q.id == queue.id) {
            return Err(invalid("a parameter id has more than one queue"));
        }
        if queue.points.len() > activation.input.changes.points
            || queue.points.windows(2).any(|w| w[0].offset > w[1].offset)
            || queue.points.iter().any(|p| p.offset.get() >= n.max(1))
        {
            return Err(invalid(
                "a parameter queue is unsorted, outside the block or over capacity",
            ));
        }
    }
    let layout = &activation.layout;
    if !flush {
        if audio_inputs.len() != layout.idx_in.len() {
            return Err(invalid(
                "the block's input buffers differ from the plugin's active input buses",
            ));
        }
        if audio_outputs.as_ref().map_or(0, |o| o.len()) != layout.idx_out.len() {
            return Err(invalid(
                "the block's output buffers differ from the plugin's active output buses",
            ));
        }
    }
    Ok(())
}

/// A flush carries no audio: every bus is given no channels.
fn fill_flush_buses(tables: &mut Tables) {
    for (buf, ptrs) in tables.inputs.iter_mut().zip(tables.in_ptrs.iter_mut()) {
        buf.numChannels = 0;
        buf.silenceFlags = 0;
        buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
    }
    for (buf, ptrs) in tables.outputs.iter_mut().zip(tables.out_ptrs.iter_mut()) {
        buf.numChannels = 0;
        buf.silenceFlags = 0;
        buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
    }
}

fn fill_inactive_buses(layout: &Layout, tables: &mut Tables) {
    // An inactive bus is given the binding's own zeroed buffers: a shared one for inputs (marked silent),
    // channels of its own for outputs.
    for (i, _) in layout.active_out.iter().enumerate().filter(|(_, a)| !**a) {
        let channels = layout.audio_out[i] as usize;
        let ptrs = &mut tables.out_ptrs[i];
        for (c, slot) in ptrs.iter_mut().enumerate().take(channels) {
            *slot = tables.silent_out[i][c].as_mut_ptr().cast();
        }
        let buf = &mut tables.outputs[i];
        buf.numChannels = channels as i32;
        buf.silenceFlags = 0;
        buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
    }
    for (i, _) in layout.active_in.iter().enumerate().filter(|(_, a)| !**a) {
        let channels = layout.audio_in[i] as usize;
        let ptrs = &mut tables.in_ptrs[i];
        for slot in ptrs.iter_mut().take(channels) {
            *slot = tables.silent_in.as_ptr().cast_mut().cast();
        }
        let buf = &mut tables.inputs[i];
        buf.numChannels = channels as i32;
        buf.silenceFlags = SilenceFlags::first_n(channels).bits();
        buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
    }
}

/// Points each active output bus at the app's buffers, which the caller keeps borrowed until `process` has
/// returned.
fn fill_outputs<F: Float>(
    layout: &Layout,
    tables: &mut Tables,
    outputs: &mut [crate::audio_buffer::AudioBufferMut<'_, F>],
    n: usize,
) -> Result<(), Error> {
    for (output, &i) in outputs.iter_mut().zip(&layout.idx_out) {
        let ptrs = &mut tables.out_ptrs[i];
        let channels = output.planes.channels().count();
        // A bus of no channels has no samples, so its view has no frame count to check.
        if channels != layout.audio_out[i] as usize
            || (channels != 0 && output.planes.frames().get() != n)
        {
            return Err(invalid(
                "an output buffer differs from its bus in channels or frames",
            ));
        }
        for (c, slot) in ptrs.iter_mut().enumerate().take(channels) {
            *slot = output.planes.plane_mut(c).as_mut_ptr().cast();
        }
        let buf = &mut tables.outputs[i];
        buf.numChannels = channels as i32;
        buf.silenceFlags = 0;
        buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
    }
    Ok(())
}

/// Points each active input bus at the app's buffers, or at its output bus's for an in-place one, after
/// [`fill_outputs`].
fn fill_inputs<F: Float>(
    layout: &Layout,
    tables: &mut Tables,
    audio_inputs: &[AudioInput<'_, F>],
    n: usize,
) -> Result<(), Error> {
    for (input, &i) in audio_inputs.iter().zip(&layout.idx_in) {
        let (channels, silence) = match input {
            AudioInput::Buffer(b) => {
                let ptrs = &mut tables.in_ptrs[i];
                let channels = b.planes.channels().count();
                if channels != layout.audio_in[i] as usize
                    || (channels != 0 && b.planes.frames().get() != n)
                {
                    return Err(invalid(
                        "an input buffer differs from its bus in channels or frames",
                    ));
                }
                for (c, slot) in ptrs.iter_mut().enumerate().take(channels) {
                    *slot = b.planes.plane(c).as_ptr().cast_mut().cast();
                }
                (channels, b.silence.bits())
            }
            AudioInput::InPlace => {
                let channels = layout.audio_in[i] as usize;
                if !layout.active_out.get(i).copied().unwrap_or(false)
                    || layout.audio_out.get(i).copied() != Some(channels as u32)
                {
                    return Err(invalid(
                        "an in-place input needs an active output bus of the same index and width",
                    ));
                }
                let out = &tables.out_ptrs[i];
                tables.in_ptrs[i][..channels].copy_from_slice(&out[..channels]);
                (channels, 0)
            }
        };
        let buf = &mut tables.inputs[i];
        buf.numChannels = channels as i32;
        buf.silenceFlags = silence;
        buf.__field0.channelBuffers32 = tables.in_ptrs[i].as_mut_ptr().cast();
    }
    Ok(())
}

/// Writes the block's events and parameter changes into the plugin's input lists, and empties the app's
/// output lists.
fn fill_lists<F: Float>(
    state: &mut ActivationState,
    block: &mut Process<'_, '_, '_, F>,
) -> Result<(), Error> {
    state
        .scratch
        .fill(
            block.in_events.as_ref(),
            block.in_changes,
            u32::try_from(block.frames.get()).unwrap_or(u32::MAX),
            block.out_events.is_some(),
            block.out_changes.is_some(),
        )
        .map_err(fit_error)?;
    if let Some(e) = block.out_events.as_deref_mut() {
        e.clear();
    }
    if let Some(c) = block.out_changes.as_deref_mut() {
        c.clear();
    }
    Ok(())
}

/// The block's `ProcessContext`.
fn block_context<F: Float>(
    activation: &Activation,
    last_system_time: &mut Option<i64>,
    block: &Process<'_, '_, '_, F>,
) -> Result<ProcessContext, Error> {
    // Strictly increasing from block to block, on the clock `IComponentHandlerSystemTime` answers; the clock is
    // not read for a plugin that does not ask for it.
    let system_time = activation.sends_system_time.then(|| {
        let now = crate::host::system_time().max(last_system_time.map_or(i64::MIN, |t| t + 1));
        *last_system_time = Some(now);
        now
    });
    let steady = match block.steady_time {
        None => None,
        Some(time) => Some(
            i64::try_from(time.get()).map_err(|_| invalid("the steady time does not fit i64"))?,
        ),
    };
    crate::events::codec::context(
        block.transport.unwrap_or(&crate::events::Transport::new()),
        activation.setup.sample_rate.get(),
        system_time,
        steady,
    )
    .ok_or_else(|| invalid("the transport has a position that is not finite"))
}

/// Calls `process` over the filled tables and lists. Every pointer the plugin is given is taken here, after
/// the last write to what it points at.
fn call_plugin(
    activation: &Activation,
    state: &mut ActivationState,
    n: usize,
    prefetch: bool,
    context: &mut ProcessContext,
) -> tresult {
    let tables = &mut state.tables;
    let mut data = ProcessData {
        processMode: if activation.setup.mode == ProcessMode::Offline {
            2
        } else {
            i32::from(prefetch)
        },
        symbolicSampleSize: match activation.width {
            FloatWidth::F32 => 0,
            FloatWidth::F64 => 1,
        },
        numSamples: n as i32,
        numInputs: tables.inputs.len() as i32,
        numOutputs: tables.outputs.len() as i32,
        inputs: tables.inputs.as_mut_ptr(),
        outputs: tables.outputs.as_mut_ptr(),
        inputParameterChanges: state.scratch.in_changes_ptr(),
        outputParameterChanges: state.scratch.out_changes_ptr(),
        inputEvents: state.scratch.in_events_ptr(),
        outputEvents: state.scratch.out_events_ptr(),
        processContext: context,
    };
    state.scratch.begin();
    // SAFETY: the role is held and the plugin not gone; every pointer of `data` is valid for the call and
    // owned by `state`, the app's buffers (borrowed for the call by `run_process`) or `context`.
    let result = unsafe { activation.plugin.com().process(&mut data) };
    state.scratch.end();
    result
}

/// Gives the app what the plugin wrote beside the audio: the outputs' silence flags and the output lists.
fn copy_results<F: Float>(
    layout: &Layout,
    state: &mut ActivationState,
    block: &mut Process<'_, '_, '_, F>,
    flush: bool,
) {
    // Read back the silence flags the plugin left on the outputs.
    if !flush && let Some(outputs) = block.audio_outputs.as_mut() {
        for (output, &i) in outputs.iter_mut().zip(&layout.idx_out) {
            output.silence = SilenceFlags::from_bits(state.tables.outputs[i].silenceFlags);
        }
    }
    match (block.out_events.as_mut(), block.out_changes.as_mut()) {
        (Some(e), Some(c)) => state.scratch.copy_out(e, c),
        (Some(e), None) => state.scratch.copy_out(
            e,
            &mut OutChanges::with_capacity(crate::ChangeCapacity::new(0, 0)),
        ),
        (None, Some(c)) => state.scratch.copy_out(
            &mut OutEvents::with_capacity(crate::EventCapacity::new(0, 0)),
            c,
        ),
        (None, None) => {}
    }
}

#[cfg(test)]
mod span_tests {
    use super::*;

    fn totals(calls: u64, panics: u64, resizes: u64) -> RealtimeTotals {
        RealtimeTotals {
            wrong_thread_calls: calls,
            panics,
            view_resizes_lost: Losses::lost(resizes),
        }
    }

    #[test]
    fn every_total_is_counted_from_the_activation_to_its_end() {
        let span = Span::open(totals(1, 2, 3));
        let read = |now| {
            let within = span.within(|| now);
            (
                within.wrong_thread_calls,
                within.panics,
                within.view_resizes_lost,
            )
        };
        assert_eq!(read(totals(11, 22, 33)), (10, 20, Losses::lost(30)));
        span.close(totals(5, 7, 9));
        assert_eq!(read(totals(11, 22, 33)), (4, 5, Losses::lost(6)));
    }
}

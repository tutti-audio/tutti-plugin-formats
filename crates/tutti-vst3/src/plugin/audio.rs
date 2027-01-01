//! The audio-thread half of an activated plugin: the [`Processor`] and the [`AudioThread`] it hands
//! out.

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
use crate::process::{OutChanges, Process, ProcessMode};
use crate::tresult::{Reading, read, refusal};

use super::activation::{Activation, ActivationState, Tables};
use super::buses::Layout;

/// The half of an active plugin that goes to the audio thread and processes blocks.
///
/// The *audio thread* is the thread your sound driver calls, which must never wait. You get a
/// `Processor` from [`Plugin::activate`](crate::Plugin::activate). It is `Send` and `Sync`, so you
/// can move it into the audio callback. It contains nothing of your app's and nothing that belongs
/// to the main thread.
///
/// Call [`enter`](Self::enter) once per block to get an [`AudioThread`], and drop that at the end
/// of the block. [`deactivate`](crate::Plugin::deactivate) and dropping the plugin wait for the
/// block in progress, so keeping the `AudioThread` longer makes them wait longer.
///
/// Nothing in `enter`, `process`, `start_processing` or the other audio-thread calls allocates,
/// frees, locks or waits. The lists are allocated at activation, and a full list is counted, never
/// waited on ([`counts`](Self::counts)).
///
/// A `Processor` whose plugin is gone answers [`ErrorKind::Gone`]. Drop it on a control thread,
/// after the audio stream has stopped: when it is the last user, dropping it frees the activation
/// and your `notify` function on the dropping thread.
///
/// # Examples
///
/// Processing a block on a second thread:
///
/// ```
/// use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
/// use tutti_vst3::tutti_param::ParamId;
/// use tutti_vst3::tutti_units::{Normalized, SampleRate, Samples};
/// use tutti_vst3::{AudioBufferMut, AudioInput, BlockCapacity, ChangeCapacity, Error, ErrorKind};
/// use tutti_vst3::{OutChanges, ParamPoint, ParamQueue, Process, ProcessSetup};
/// # use tutti_vst3::{Host, Module};
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.filter_map(Result::ok)
/// #     .find(|c| c.is_effect()).ok_or("none")?;
/// # let plugin = factory.create_plugin(&Host::new(main, "docs")?, &class.id)?;
/// # let setup = ProcessSetup::new(
/// #     MaxBlock::new(Samples::new(64)).ok_or("block")?,
/// #     SampleRate::new(48_000.0).ok_or("rate")?,
/// # );
/// # let mut plugin = plugin.setup_processing::<f32>(setup)?;
/// # plugin.activate_default_buses()?;
/// let (plugin, mut processor) =
///     plugin.activate(BlockCapacity::default(), BlockCapacity::default())?;
///
/// // This is the plugin's main thread, so `enter` refuses here.
/// assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::WrongThread);
///
/// std::thread::scope(|scope| {
///     scope.spawn(|| -> Result<(), Error> {
///         let mut audio = processor.enter()?;
///         assert!(!audio.is_processing());
///
///         let input = [0.5f32; 2 * 64];
///         let mut output = [0.0f32; 2 * 64];
///         let inputs = [AudioInput::from(
///             Planes::new(&input, ChannelCount::STEREO).expect("two planes"),
///         )];
///         let mut outputs = [AudioBufferMut::from(
///             PlanesMut::new(&mut output, ChannelCount::STEREO).expect("two planes"),
///         )];
///
///         // The list takes the parameter changes the plugin writes (the test plugin has a meter).
///         let mut changes = OutChanges::with_capacity(ChangeCapacity::default());
///         let mut processing = audio.start_processing()?;
///         processing.process(
///             Process::<f32>::new(Samples::new(64))
///                 .audio_inputs(&inputs)
///                 .audio_outputs(&mut outputs)
///                 .out_changes(&mut changes),
///         )?;
///
///         // Change a parameter without processing any audio.
///         let points = [ParamPoint::new(Samples::new(0), Normalized::new(0.25).expect("0..=1"))];
///         processing.flush(&[ParamQueue::new(ParamId::new(7), &points)], &mut changes)?;
///
///         assert!(audio.is_processing());
///         audio.reset()?; // clears delay lines and tails
///         audio.stop_processing()?;
///         assert_eq!(audio.counts(), Default::default());
///         // The test plugin's gain starts at 1.0.
///         assert_eq!(output, input);
///         Ok(())
///     })
///     .join()
///     .expect("the audio thread did not panic")
/// })?;
/// assert_eq!(processor.counts().events_lost, Default::default());
/// drop(plugin);
/// # Ok(())
/// # }
/// ```
///
/// # In a real-time host
///
/// The arrangement, which
/// [`examples/vst3_realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/vst3_realtime_host.rs)
/// runs end to end against any `.vst3` module:
///
/// 1. The main thread makes the [`Host`](crate::Host) with a
///    [`with_notify`](crate::Host::with_notify) function, creates the plugin, sets it up, chooses
///    its buses and activates it. It keeps the `Plugin<Active>`, which is `!Send`.
/// 2. It moves the `Processor` into the audio thread's closure. The closure calls `enter` once per
///    block and, at its end, *returns the `Processor`* (through `JoinHandle::join`), so it is
///    dropped on a control thread.
/// 3. The main thread [reads the notices](crate::Notices) on the wake or after a short timeout.
///    It may do anything to the plugin meanwhile that
///    [`Plugin`](crate::Plugin#while-the-audio-thread-is-processing) lists.
/// 4. To stop, it tells the audio thread to end, joins it to get the `Processor` back, then
///    deactivates and closes. `deactivate` stops processing itself.
///
/// The callback itself looks like this:
///
/// ```no_run
/// use tutti_vst3::{AudioBufferMut, ErrorKind, Process, Processor};
/// use tutti_vst3::tutti_buffers::{ChannelCount, PlanesMut};
/// use tutti_vst3::tutti_units::Samples;
///
/// // One planar stereo block (the left channel first) for a plugin with a stereo output and no input.
/// fn callback(processor: &mut Processor, block: &mut [f32]) {
///     let frames = block.len() / 2;
///     let mut audio = match processor.enter() {
///         Ok(audio) => audio,
///         Err(error) => {
///             // `Gone` or `Busy` passes (the main thread is deactivating): silence for the block.
///             // `WrongThread` never clears: it is a setup error, so report it.
///             debug_assert!(error.kind() != ErrorKind::WrongThread, "{error}");
///             block.fill(0.0);
///             return;
///         }
///     };
///     // Reaches the plugin only when it is not processing already.
///     let Ok(mut processing) = audio.start_processing() else {
///         block.fill(0.0);
///         return;
///     };
///     let Ok(planes) = PlanesMut::new(block, ChannelCount::STEREO) else { return };
///     let mut out = [AudioBufferMut::from(planes)];
///     let _ = processing.process(Process::<f32>::new(Samples::new(frames)).audio_outputs(&mut out));
/// }   // `audio` drops here: the role is released at the end of the block
/// ```
///
/// # Sending notes and parameter changes
///
/// The events of a block borrow a slice of [`Timed<Event>`](tutti_events::Timed), and the parameter
/// changes are a slice of [`ParamQueue`](crate::ParamQueue)s over slices of
/// [`ParamPoint`](crate::ParamPoint)s. So the audio thread keeps one `Vec` of each, sized when it
/// starts to the activation's input [`BlockCapacity`](crate::BlockCapacity). It clears them at the
/// start of a block and pushes below the capacity, which never allocates.
///
/// A change made on the main thread (the app's own, or an edit from
/// [`Plugin::take_edits`](crate::Plugin::take_edits)) travels in a bounded queue whose `try_send`
/// refuses when full.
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
    /// The *role* is the right to process, which one thread has at a time.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Gone`] if the activation has ended.
    /// - [`ErrorKind::Busy`] if the role is in use.
    /// - [`ErrorKind::WrongThread`] if this is the plugin's own main thread. This does not pass:
    ///   every call from that thread gets it. A thread that is both main and audio thread (an
    ///   offline render) takes the role with
    ///   [`Plugin::enter_on_main_thread`](crate::Plugin::enter_on_main_thread). An app whose audio
    ///   callback runs on the plugin's thread may instead run the callback on another thread.
    ///
    /// See [`Processor`] for an example.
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

    /// Returns what this activation refused or lost, from any thread. See [`ProcessorCounts`].
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts()
    }
}

/// What one activation refused or lost, on a realtime thread.
///
/// Read it with [`Processor::counts`] or [`AudioThread::counts`]. Each count runs from
/// [`activate`] to the deactivation, is never reset, and is final from then on. Calls made while
/// no activation lives are in [`Counts`]. Each event is counted once, where it happens, so adding
/// the two readings never counts anything twice. A block that `process` refuses is not counted: its
/// error is the report.
///
/// [`Counts`]: super::reads::Counts
/// [`activate`]: super::Plugin::activate
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProcessorCounts {
    /// The plugin called the host from `process` through a callback that belongs to another thread,
    /// and was refused.
    ///
    /// [`Counts::wrong_thread_calls`] counts the calls from other threads.
    ///
    /// [`Counts::wrong_thread_calls`]: super::reads::Counts::wrong_thread_calls
    pub wrong_thread_calls: u64,
    /// Host callbacks that panicked on a realtime thread (your code, called by the plugin from
    /// `process`). The panic never reached C.
    ///
    /// [`Counts::panics`] counts the others.
    ///
    /// [`Counts::panics`]: super::reads::Counts::panics
    pub panics: u64,
    /// Editor sizes asked for from a realtime thread and dropped, because the place to keep them
    /// was in use.
    ///
    /// [`Counts::view_resizes_lost`] counts the others.
    ///
    /// [`Counts::view_resizes_lost`]: super::reads::Counts::view_resizes_lost
    pub view_resizes_lost: Losses,
    /// Events the plugin wrote that the lists refused: more than the activation's capacity, or
    /// something VST 3 does not allow. Those of a block without
    /// [`out_events`](Process::out_events) are not counted, but those of a flush are.
    pub events_lost: Losses,
    /// Parameter points the plugin wrote that the lists refused. Those of a block without
    /// [`out_changes`](Process::out_changes) are not counted.
    pub changes_lost: Losses,
}

/// One activation's part of the instance's realtime totals: from the totals at activation to those
/// at deactivation.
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
            events_lost: since(self.refused_events.get(), self.refused_events_before),
            changes_lost: since(self.refused_changes.get(), self.refused_changes_before),
        }
    }
}

/// The right to process blocks, for one block.
///
/// Each of its calls is one VST 3 marks `[processing-thread]`. You get it from [`Processor::enter`]
/// (on another thread than the plugin's) or [`Plugin::enter_on_main_thread`] (on the plugin's own).
/// Dropping it releases the role. Forgetting it (`mem::forget`) leaves the role in use for good,
/// which is a deadlock and not undefined behavior. It is `!Send`.
///
/// # Marked as real-time
///
/// Every audio-thread call into the plugin runs inside a
/// [`RealtimeScope`](tutti_rt_scope::RealtimeScope), nested in your own if you entered one. So a
/// blocking `tutti_rt_lock` lock or a freed `ControlDrop` there panics in a debug build. Calls
/// under [`ProcessMode::Offline`] enter none, since an offline plugin
/// may block. Main-thread calls enter none either.
///
/// See [`Processor`] for an example.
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

/// Marks the calling thread as inside an audio-thread call into the plugin, for the call's
/// duration: it enters a [`RealtimeScope`](tutti_rt_scope::RealtimeScope) (nested in the app's own,
/// if it entered one) unless the setup is offline, and on the plugin's own thread
/// (`enter_on_main_thread`) it also marks that a host callback the plugin makes there is the audio
/// thread's, not the main thread's.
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
    /// Returns `true` if the plugin is processing. See [`Processor`] for an example.
    #[must_use]
    pub fn is_processing(&self) -> bool {
        self.guard.processing
    }

    /// Returns the counts of this activation, as [`Processor::counts`] reads them.
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts()
    }

    /// Tells the plugin that blocks are coming (`setProcessing(true)`), and returns the handle that
    /// processes them.
    ///
    /// The plugin stays processing after the [`Processing`] drops, and from one `AudioThread` to
    /// the next, until [`stop_processing`](Self::stop_processing) or deactivation. So a callback
    /// calls this once per block, and only the first call reaches the plugin.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] if the plugin answers anything but `kResultOk` or `kNotImplemented`.
    ///
    /// See [`Processor`] for an example.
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

    /// Tells the plugin that no more blocks are coming (`setProcessing(false)`).
    ///
    /// It does nothing if the plugin is not processing, and needs no `process` in between.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] as for [`start_processing`](Self::start_processing). The plugin then
    /// counts as processing still.
    ///
    /// See [`Processor`] for an example.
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

    /// Clears the plugin's audio state, such as delay lines and reverb tails.
    ///
    /// It calls `setProcessing(false)` and then `setProcessing(true)`, which `ivstaudioprocessor.h`
    /// names for this ("this could be used to reset some buffers (like Delay line or Reverb)"). The
    /// plugin is processing afterwards, as before. Nothing is called if the plugin is not
    /// processing.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] if either call is refused. A refused stop leaves the plugin
    /// processing and nothing cleared. After a refused start it is not processing, and the next
    /// [`start_processing`](Self::start_processing) asks again.
    ///
    /// See [`Processor`] for an example.
    pub fn reset(&mut self) -> Result<(), Error> {
        if !self.guard.processing {
            return Ok(());
        }
        self.stop_processing()?;
        self.start_processing().map(drop)
    }
}

/// The handle that processes blocks while the plugin is processing.
///
/// It comes from [`AudioThread::start_processing`], and is the only way to
/// [`process`](Self::process) or [`flush`](Self::flush). It borrows the [`AudioThread`], so nothing
/// stops the plugin while it lives. Dropping it leaves the plugin processing:
/// [`AudioThread::stop_processing`] stops it.
pub struct Processing<'t, 'a> {
    audio: &'t mut AudioThread<'a>,
}

impl fmt::Debug for Processing<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processing").finish_non_exhaustive()
    }
}

impl Processing<'_, '_> {
    /// Processes one block: the plugin reads the inputs, events and changes and writes its outputs.
    ///
    /// # Errors
    ///
    /// The reason starts "process a block".
    ///
    /// [`ErrorKind::InvalidInput`], with the plugin not called, if:
    ///
    /// - the block is longer than the largest block;
    /// - the number of buffers is not the number of active audio buses, or a channel count differs
    ///   from `getBusInfo`, or a buffer does not contain `frames` frames;
    /// - the sample type is not the configured one;
    /// - the input events are for another block length, over the activation's capacity, unsorted,
    ///   or have a bus, channel, note id or value the plugin cannot be given;
    /// - the parameter queues are unsorted, repeat an id, name an id the plugin does not export,
    ///   have an offset at or past `frames`, or have more points than the capacity;
    /// - the transport's sample rate differs from the setup's, or its system time does not
    ///   increase;
    /// - the block is prefetch under an offline setup.
    ///
    /// [`ErrorKind::Refused`] if `process` answers anything but `kResultOk`.
    ///
    /// See [`Processor`] for an example.
    ///
    /// The error is the report: no counter repeats it.
    pub fn process<F: Float>(&mut self, block: Process<'_, '_, '_, F>) -> Result<(), Error> {
        let audio = &mut *self.audio;
        let _call = AudioCall::begin(audio.activation, audio.here);
        run_process(audio.activation, &mut audio.guard, block, false)
    }

    /// Applies parameter changes without processing audio, whatever sample type is configured.
    ///
    /// Every bus is sent with 0 channels. A flush takes no events: one the plugin writes meanwhile is
    /// refused and counted in [`events_lost`](ProcessorCounts::events_lost).
    ///
    /// # Errors
    ///
    /// As [`process`](Self::process).
    ///
    /// See [`Processor`] for an example.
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
    fill_lists(state, &mut block, flush)?;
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

/// Refuses a block the activation cannot take, before anything is written for it. The buffers of
/// each bus are checked as they are filled in.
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

/// Points each active output bus at the app's buffers, which the caller keeps borrowed until
/// `process` has returned.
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

/// Points each active input bus at the app's buffers, or at its output bus's for an in-place one,
/// after [`fill_outputs`].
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

/// Writes the block's events and parameter changes into the plugin's input lists, and empties the
/// app's output lists.
fn fill_lists<F: Float>(
    state: &mut ActivationState,
    block: &mut Process<'_, '_, '_, F>,
    flush: bool,
) -> Result<(), Error> {
    state
        .scratch
        .fill(
            block.in_events.as_ref(),
            block.in_changes,
            u32::try_from(block.frames.get()).unwrap_or(u32::MAX),
            block.out_events.is_some(),
            block.out_changes.is_some(),
            flush,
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

/// Calls `process` over the filled tables and lists. Every pointer the plugin is given is taken
/// here, after the last write to what it points at.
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

/// Gives the app what the plugin wrote beside the audio: the outputs' silence flags and the output
/// lists.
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
    if let Some(events) = block.out_events.as_mut() {
        state.scratch.copy_events(events);
    }
    if let Some(changes) = block.out_changes.as_mut() {
        state.scratch.copy_changes(changes);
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

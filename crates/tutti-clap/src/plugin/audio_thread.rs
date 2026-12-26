//! The audio-thread role: the [`Processor`], the [`AudioThread`] it enters and its [`Processing`].

use super::Plugin;
use super::activation::{Activation, ActivationState};
use super::counts::ProcessorCounts;
use super::states::{Active, Audio};
use super::views::RawInterface;
use super::views::raw_extension;
use crate::error::{Error, ErrorKind, static_error};
use crate::ext::audio_ports_activation::{PluginAudioPortsActivation, Record};
use crate::ext::params::{Flush, PluginParams};
use crate::ext::tail::PluginTail;
use crate::process::run_process;
use std::ffi::CStr;
use std::fmt;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::MutexGuard;
use tutti_rt_metrics::Counter;
use tutti_rt_scope::ControlDrop;
use tutti_units::Losses;

impl Plugin<Active> {
    /// Takes the audio-thread role on the plugin's own thread, which CLAP calls the main thread.
    ///
    /// Use it when one thread does both jobs, as in an offline render (a bounce). A processor on
    /// another thread uses [`Processor::enter`], which refuses on the plugin's thread.
    ///
    /// It returns the [`AudioThread`] and the plugin, as `split_at_mut` returns two halves. The
    /// plugin stays mutably borrowed while the [`AudioThread`] is used, so it cannot be dropped,
    /// closed, deactivated or moved by name. Make your main-thread calls through the returned
    /// `&mut Plugin`. Keep the [`AudioThread`] for one block, as with [`Processor::enter`].
    ///
    /// A plugin swapped out of that borrow (`mem::replace`, `mem::swap`) and dropped meanwhile is
    /// torn down when this [`AudioThread`] ends.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidInput`] if `processor` is not from this plugin's current
    /// activation (an ended activation's included), and [`ErrorKind::Busy`] if the role is taken.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Active, Plugin, Processor};
    ///
    /// fn block(plugin: &mut Plugin<Active>, processor: &mut Processor) -> Result<(), tutti_clap::Error> {
    ///     let (mut audio, plugin) = plugin.enter_on_main_thread(processor)?;
    ///     let processing = audio.start_processing()?;
    ///     // processing.process(..)?;
    ///     let _notices = plugin.take_notices(); // a main-thread call, through the returned borrow
    ///     Ok(())
    /// }
    ///
    /// # let _ = block;
    /// ```
    pub fn enter_on_main_thread<'a>(
        &'a mut self,
        processor: &'a mut Processor,
    ) -> Result<(AudioThread<'a>, &'a mut Plugin<Active>), Error> {
        let own = matches!(&self.inner.activation, Some(activation) if Arc::ptr_eq(activation, &processor.activation));
        if !own {
            return Err(static_error!(
                ErrorKind::InvalidInput,
                "take the audio-thread role",
                "the processor belongs to another plugin or activation"
            ));
        }
        let guard = processor.take(Thread::Plugin)?;
        Ok((
            AudioThread {
                activation: &processor.activation,
                refused: &processor.refused,
                guard: ManuallyDrop::new(guard),
                here: true,
            },
            self,
        ))
    }
}

/// The audio thread's half of an activated plugin.
///
/// [`Plugin::activate`] makes one. It is `Send + Sync`, so you move it to the thread that runs the
/// audio callback, and call [`enter`](Self::enter) once per block.
///
/// Drop it on a control thread (not the audio thread), after the stream has stopped.
///
/// # Examples
///
/// A `Processor` can move to another thread:
///
/// ```
/// use tutti_clap::Processor;
///
/// fn is_send<T: Send + Sync>() {}
/// is_send::<Processor>();
/// ```
///
/// # A real-time host
///
/// Keep the [`AudioThread`] for **one block**, never across blocks:
/// [`deactivate`](Plugin::deactivate) and the drop of the plugin wait for the block in flight, and
/// wait longer if the guard is kept. When `enter` returns an error, output silence.
///
/// One audio callback, for a stereo output:
///
/// ```no_run
/// use tutti_clap::AudioBufferMut;
/// use tutti_clap::Processor;
/// use tutti_clap::Process;
/// use tutti_clap::tutti_buffers::{ChannelCount, PlanesMut};
/// use tutti_clap::tutti_units::Samples;
///
/// // The body of an audio callback that owns `processor` and fills one planar stereo block (the first half is the left channel).
/// fn callback(processor: &mut Processor, block: &mut [f32]) {
///     let frames = block.len() / 2;
///     let mut audio = match processor.enter() {
///         Ok(audio) => audio,
///         Err(error) => {
///             // `Gone` or `Busy` is transient (the main thread is deactivating): silence for the block.
///             // `WrongThread` is a setup error that never clears: this callback runs on the plugin's own
///             // thread, so the app must take the role there with `Plugin::enter_on_main_thread` or run the callback
///             // on another thread. Report it, never swallow it.
///             debug_assert!(error.kind() != tutti_clap::ErrorKind::WrongThread, "{error}");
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
/// `enter`, `process`, `start_processing` and the other [`AudioThread`] calls do not allocate,
/// free, lock or wait. What the C event structs need is reserved at [`activate`](Plugin::activate)
/// from its [`EventCapacity`](crate::EventCapacity), and a full list is counted, never waited on.
///
/// ## Two threads
///
/// The whole arrangement, which `clap_realtime_host` runs end to end:
///
/// 1. The main thread makes the [`Host`](crate::Host) with a
///    [`with_notify`](crate::Host::with_notify) wake that neither allocates, locks nor waits (a
///    bounded channel's `try_send`), because the audio thread may call it. It creates the plugin,
///    reads its ports and [`activate`](Plugin::activate)s it.
/// 2. It moves the [`Processor`] into the audio thread's closure. The closure calls
///    [`enter`](Processor::enter) once per block and, when it ends, returns the `Processor` through
///    `JoinHandle::join`, so that it is dropped on a control thread.
/// 3. The main thread polls ([the loop](crate::Host#reading-what-plugins-tell-you)) on the wake or
///    on a short timeout. See [what may run meanwhile](Plugin#while-the-audio-thread-is-running).
/// 4. To stop, it tells the audio thread to end, joins it to get the `Processor` back, then
///    [`deactivate`](Plugin::deactivate)s and [`close`](Plugin::close)s. `deactivate` stops
///    processing itself.
///
/// Parameter changes and notes reach the audio thread through a queue allocated before the first
/// block: see [Building a block's events without
/// allocating](crate::Event#building-a-blocks-events-without-allocating).
///
/// # Memory
///
/// It has the activation and the memory reserved at [`activate`](Plugin::activate), and nothing of
/// yours: dropping it runs none of your code. `process` builds CLAP's C event structs in that
/// memory. Whichever of the [`Plugin`] and the `Processor` is dropped last frees it.
///
/// # Panics
///
/// Dropping it inside an audio block (`tutti_rt_scope::RtScope`) panics in a debug build and is not
/// checked in a release build.
pub struct Processor {
    pub(super) activation: Arc<Activation>,
    pub(super) refused: Counter<Losses>,
    pub(super) _control: ControlDrop<Processor>,
}

impl fmt::Debug for Processor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processor").finish_non_exhaustive()
    }
}

impl Processor {
    /// Takes the audio-thread role for one block, without waiting.
    ///
    /// Keep the [`AudioThread`] for one block: keeping it across blocks makes
    /// [`deactivate`](Plugin::deactivate) and the drop of the plugin wait that long.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Gone`] if the activation has ended.
    /// - [`ErrorKind::Busy`] if the role is taken (the main thread is deactivating).
    /// - [`ErrorKind::WrongThread`] on the plugin's own main thread. This never changes, so every
    ///   later call on that thread fails too. Use `Plugin::enter_on_main_thread(&mut processor)`
    ///   there, or run the audio callback on another thread.
    ///
    /// # Examples
    ///
    /// Output silence when the role cannot be taken:
    ///
    /// ```
    /// use tutti_clap::ErrorKind;
    /// use tutti_clap::Processor;
    ///
    /// fn block(processor: &mut Processor) -> bool {
    ///     match processor.enter() {
    ///         Ok(mut audio) => {
    ///             let _ = audio.start_processing(); // then `process` the block
    ///             true
    ///         } // the role is released here
    ///         Err(e) if matches!(e.kind(), ErrorKind::Gone | ErrorKind::Busy) => false, // output silence
    ///         Err(_) => false,
    ///     }
    /// }
    ///
    /// # let _ = block;
    /// ```
    pub fn enter(&mut self) -> Result<AudioThread<'_>, Error> {
        let guard = self.take(Thread::Audio)?;
        Ok(AudioThread {
            activation: &self.activation,
            refused: &self.refused,
            guard: ManuallyDrop::new(guard),
            here: false,
        })
    }

    /// Takes the role's lock and records the holder, for a thread of the given kind.
    fn take(&self, thread: Thread) -> Result<MutexGuard<'_, ActivationState>, Error> {
        let activation = &*self.activation;
        let Some(guard) = activation.state.try_lock() else {
            return Err(static_error!(
                ErrorKind::Busy,
                "take the audio-thread role",
                "the audio-thread role is held"
            ));
        };
        if guard.gone {
            return Err(static_error!(
                ErrorKind::Gone,
                "take the audio-thread role",
                "the plugin was deactivated"
            ));
        }
        if thread == Thread::Audio && activation.host_state.threads.main.is_current() {
            return Err(static_error!(
                ErrorKind::WrongThread,
                "take the audio-thread role",
                "this is the plugin's own thread; take the role here with Plugin::enter_on_main_thread(&mut processor), or run the audio callback on another thread"
            ));
        }
        activation.host_state.threads.hold(true);
        Ok(guard)
    }

    /// Returns the counters of this activation: cumulative, never reset on read.
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts(&self.refused)
    }
}

/// The right to make CLAP's audio-thread calls, for one block.
///
/// [`Processor::enter`] makes one on a thread other than the plugin's, and
/// [`Plugin::enter_on_main_thread`] makes one on the plugin's own thread. Dropping it releases the
/// role.
///
/// # Examples
///
/// ```
/// use tutti_clap::Processor;
///
/// fn one_block(processor: &mut Processor) -> Result<(), tutti_clap::Error> {
///     let mut audio = processor.enter()?; // takes the role (not on the plugin's main thread)
///     let processing = audio.start_processing()?; // reaches the plugin only when it is not processing
///     // processing.process(..)?;
///     Ok(()) // `audio` drops: the role is free for `deactivate`
/// }
///
/// # let _ = one_block;
/// ```
///
/// # Leaking it
///
/// Forgetting it (`mem::forget`, a leaked `Rc` cycle) leaves the role taken for good, as forgetting
/// a `std::sync::MutexGuard` leaves its lock locked. Every later [`Processor::enter`] returns
/// [`ErrorKind::Busy`] and the drop of the [`Plugin`] waits forever. That is a deadlock, not
/// undefined behavior. [`Plugin::close`] never waits and returns the plugin instead.
///
/// It is `!Send` and `!Sync`, and so is every extension view taken from it.
///
/// # The realtime scope
///
/// Every audio-thread call into the plugin runs inside a
/// [`RealtimeScope`](tutti_rt_scope::RealtimeScope), for exactly that call. That covers
/// [`start_processing`](AudioThread::start_processing), [`process`](Processing::process),
/// [`stop_processing`](AudioThread::stop_processing), [`reset`](AudioThread::reset) and the
/// `[audio-thread]` calls of the views an [`AudioThread`] hands out.
///
/// The scope nests inside your own, if you entered one, so `RealtimeScope::is_inside()` is true in
/// the plugin's processing.
///
/// So a blocking `tutti_rt_lock` lock, or a freed `ControlDrop`, inside the plugin's processing
/// panics in a debug build. Main-thread calls enter no scope, and neither does a plugin that took
/// [`RenderMode::Offline`](crate::RenderMode::Offline), which may block. A call through
/// [`raw_extension`](AudioThread::raw_extension) is yours: enter a scope yourself.
///
/// # One thread only
///
/// An `AudioThread` cannot be sent or shared, and neither can a view taken from it:
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_clap::PluginParams<'static, tutti_clap::Audio>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_clap::AudioThread<'static>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_sync<T: Sync>() {}
/// is_sync::<tutti_clap::AudioThread<'static>>();
/// ```
///
/// # Panics
///
/// Dropping it never panics. A [`Plugin`] dropped on the thread that has an
/// [`enter_on_main_thread`](Plugin::enter_on_main_thread) one is set aside, and this drop tears it
/// down (see [`Plugin`]).
pub struct AudioThread<'a> {
    activation: &'a Activation,
    refused: &'a Counter<Losses>,
    guard: ManuallyDrop<MutexGuard<'a, ActivationState>>,
    /// Made by `enter_on_main_thread`, on the plugin's own thread.
    here: bool,
}

/// What kind of thread takes the role: another one than the plugin's, or the plugin's own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Thread {
    Audio,
    Plugin,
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
    /// Starts processing, and returns the handle that processes blocks.
    ///
    /// This calls CLAP's `start_processing` (`[audio-thread & active & !processing]`) unless the
    /// plugin is processing already.
    ///
    /// The plugin keeps processing after the [`Processing`] drops, and from one [`AudioThread`] to
    /// the next, until [`stop_processing`](Self::stop_processing) or deactivation. So a callback
    /// calls this once per block, and only the first call reaches the plugin.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Refused`] if the plugin returns false, and [`ErrorKind::Malformed`] if
    /// it has no `start_processing`.
    ///
    /// # Examples
    ///
    /// See the [type's example](AudioThread#examples).
    pub fn start_processing(&mut self) -> Result<Processing<'_, 'a>, Error> {
        if !self.guard.processing {
            let _call = self.activation.host_state.threads.audio_call();
            let plugin = self.activation.plugin;
            let Some(start) = plugin.get().start_processing else {
                return Err(static_error!(
                    ErrorKind::Malformed,
                    "start processing",
                    "the plugin has no start_processing"
                ));
            };
            // SAFETY: the plugin's own call; this thread holds the audio-thread role.
            if !unsafe { start(plugin.0.as_ptr()) } {
                return Err(static_error!(
                    ErrorKind::Refused,
                    "start processing",
                    "the plugin returned false"
                ));
            }
            self.guard.processing = true;
        }
        Ok(Processing { audio: self })
    }

    /// Stops processing.
    ///
    /// This calls CLAP's `stop_processing` (`[audio-thread & active & processing]`), or nothing
    /// when the plugin is not processing.
    pub fn stop_processing(&mut self) {
        if !self.guard.processing {
            return;
        }
        let _call = self.activation.host_state.threads.audio_call();
        let plugin = self.activation.plugin;
        if let Some(stop) = plugin.get().stop_processing {
            // SAFETY: the plugin's own call; this thread holds the audio-thread role.
            unsafe { stop(plugin.0.as_ptr()) };
        }
        self.guard.processing = false;
    }

    /// Clears the plugin's state, such as the echoes still sounding.
    ///
    /// This calls CLAP's `reset` (`[audio-thread & active]`). It also lets the next block's steady
    /// time go backward (plugin.h:87).
    pub fn reset(&mut self) {
        let _call = self.activation.host_state.threads.audio_call();
        let plugin = self.activation.plugin;
        if let Some(reset) = plugin.get().reset {
            // SAFETY: the plugin's own call; this thread holds the audio-thread role.
            unsafe { reset(plugin.0.as_ptr()) };
        }
        self.guard.next_steady = None;
    }

    /// Returns `true` if the plugin is processing.
    #[must_use]
    pub fn is_processing(&self) -> bool {
        self.guard.processing
    }

    /// Returns the counters of the [`Processor`] this borrows, as [`Processor::counts`] does.
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts(self.refused)
    }

    /// Returns the pointer to an extension this crate does not know.
    ///
    /// This is what `get_extension` gives for `id`, under the contract of
    /// [`Plugin::raw_extension`], which has an example. The extension's `[audio-thread]` functions
    /// may be called while this thread has the role.
    pub fn raw_extension(&mut self, id: &CStr) -> Option<RawInterface<'_>> {
        raw_extension(self.activation.plugin, id)
    }

    /// Returns the plugin's parameters in the audio context (`clap.params`), if it has them:
    /// `flush` is `[audio-thread]` here, in the activation's scratch.
    pub fn params(&mut self) -> Option<PluginParams<'_, Audio>> {
        let activation = self.activation;
        let state: &mut ActivationState = &mut self.guard;
        PluginParams::new(
            activation.plugin,
            activation.extensions.params,
            &activation.host_state,
            Flush::Audio {
                capacity: activation.capacity,
                state,
            },
        )
    }

    /// Returns the plugin's tail in the audio context (`clap.tail`), if it has it: `get` is
    /// `[audio-thread]` here.
    pub fn tail(&mut self) -> Option<PluginTail<'_, Audio>> {
        PluginTail::new(
            self.activation.plugin,
            self.activation.extensions.tail,
            &self.activation.host_state,
        )
    }

    /// Returns the plugin's port activation in the audio context, if it has it: `set_active` is
    /// `[audio-thread]` here, and refused unless the plugin said it can activate ports while
    /// processing.
    pub fn audio_ports_activation(&mut self) -> Option<PluginAudioPortsActivation<'_, Audio>> {
        let activation = self.activation;
        PluginAudioPortsActivation::new(
            activation.plugin,
            activation.can_activate_while_processing,
            Record::Activation {
                host_state: &activation.host_state,
                layout: &activation.layout,
                flags: &self.guard.ports,
                f64: activation.f64,
            },
        )
    }

    /// Returns the plugin's flush events in the audio context (`clap.flush-events/1`), if it has
    /// them: `flush` is `[audio-thread & active]` here, in the activation's scratch.
    #[cfg(feature = "unstable-drafts")]
    pub fn flush_events(
        &mut self,
    ) -> Option<crate::ext::flush_events::PluginFlushEvents<'_, Audio>> {
        let activation = self.activation;
        let state: &mut ActivationState = &mut self.guard;
        crate::ext::flush_events::PluginFlushEvents::new(
            activation.plugin,
            &activation.host_state,
            Flush::Audio {
                capacity: activation.capacity,
                state,
            },
        )
    }

    /// Returns the plugin's gain adjustment metering (`clap.gain-adjustment-metering/0`), if it has
    /// it: `get` is `[audio-thread]`.
    #[cfg(feature = "unstable-drafts")]
    pub fn gain_adjustment_metering(
        &mut self,
    ) -> Option<crate::ext::gain_adjustment_metering::PluginGainAdjustmentMetering<'_, Audio>> {
        crate::ext::gain_adjustment_metering::PluginGainAdjustmentMetering::new(
            self.activation.plugin,
            &self.activation.host_state,
        )
    }
}

/// The handle that processes blocks while the plugin is processing.
///
/// [`AudioThread::start_processing`] returns it, and it is the only way to
/// [`process`](Self::process) a block. It borrows the [`AudioThread`], so nothing stops the plugin
/// while it lives. Dropping it leaves the plugin processing: [`AudioThread::stop_processing`] stops
/// it.
pub struct Processing<'t, 'a> {
    audio: &'t mut AudioThread<'a>,
}

impl fmt::Debug for Processing<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processing").finish_non_exhaustive()
    }
}

impl Processing<'_, '_> {
    /// Processes one block of audio (`[audio-thread & active & processing]`).
    ///
    /// Nothing is allocated. A block carries the active ports only (see
    /// [`PluginAudioPortsActivation`]); the binding gives an
    /// inactive one zeros of its own.
    ///
    /// # Errors
    ///
    /// The arguments are checked against what the plugin declared at activation, before the plugin
    /// is called. Returns [`ErrorKind::InvalidInput`] if:
    ///
    /// - the frame count is outside the activation's `[min, max]`;
    /// - the buffers differ in number from the active ports, or a buffer from its port in channel
    ///   count;
    /// - a buffer does not have exactly `frames` frames, or its latency does not fit a `u32`;
    /// - `F` is `f64` in an activation for 32-bit audio;
    /// - an `InPlace` input is not a declared pair of an active output of this call;
    /// - the input events are for another block length, number more than the activation's capacity,
    ///   have a value outside CLAP's range, or are a raw event of CLAP's core space (with the
    ///   drafts, one of a draft's space);
    /// - the steady time does not fit an `i64` or goes backward (it may only after
    ///   [`reset`](AudioThread::reset) and at a new activation).
    ///
    /// Returns [`ErrorKind::Refused`] if the plugin returns `CLAP_PROCESS_ERROR`. The output
    /// buffers then have what the plugin wrote before it failed, and you must discard them
    /// (process.h gives them no meaning).
    ///
    /// # Examples
    ///
    /// One block of stereo output, with the list the plugin's events go to:
    ///
    /// ```
    /// use tutti_clap::AudioBufferMut;
    /// use tutti_clap::AudioThread;
    /// use tutti_clap::{OutEvents, Process, ProcessStatus};
    /// use tutti_clap::tutti_buffers::{ChannelCount, PlanesMut};
    /// use tutti_clap::tutti_units::{Frame, Samples};
    ///
    /// fn run(
    ///     audio: &mut AudioThread<'_>,
    ///     out_events: &mut OutEvents,
    ///     start: u64,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let mut data = [0.0f32; 2 * 64]; // planar: 64 frames of channel 0, then of channel 1
    ///     let mut out = [AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?)];
    ///     let status = audio.start_processing()?.process(
    ///         Process::<f32>::new(Samples::new(64))
    ///             .steady_time(Frame::new(start))
    ///             .audio_outputs(&mut out)
    ///             .out_events(out_events),
    ///     )?;
    ///     if status == ProcessStatus::Sleep {
    ///         // the plugin has nothing to do until it gets input or asks with `Requests::PROCESS`
    ///     }
    ///     for event in out_events.iter() {
    ///         let _ = event; // read before the next block empties the list
    ///     }
    ///     Ok(())
    /// }
    ///
    /// # let _ = run;
    /// ```
    pub fn process<F: tutti_buffers::Float>(
        &mut self,
        process: crate::process::Process<'_, '_, '_, F>,
    ) -> Result<crate::process::ProcessStatus, Error> {
        let audio = &mut *self.audio;
        let _call = audio.activation.host_state.threads.audio_call();
        run_process(audio.activation, &mut audio.guard, process)
    }
}

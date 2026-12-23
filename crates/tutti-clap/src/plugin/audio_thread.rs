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
    /// Takes the audio-thread role on the plugin's own thread, which CLAP calls the main thread (an offline
    /// bounce), for as long as the [`AudioThread`] lives.
    ///
    /// Returns the [`AudioThread`] and the plugin, as `split_at_mut` returns two halves: one lifetime ties both
    /// borrows to the [`AudioThread`], so the plugin stays mutably borrowed while the [`AudioThread`] is used
    /// (it drops after the last use of either), whether or not the returned `&mut Plugin` is. The borrow keeps
    /// the plugin from being dropped, closed, deactivated or moved by name meanwhile, and the main-thread
    /// calls the app makes go through the returned `&mut Plugin`. A plugin swapped out of that borrow
    /// (`mem::replace`, `mem::swap`) and dropped meanwhile is torn down when this [`AudioThread`] ends. Hold the [`AudioThread`] for one block, as with [`Processor::enter`]. A
    /// processor on another thread uses [`Processor::enter`], which refuses on the plugin's thread.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `processor` is not this plugin's current activation's (an ended
    /// activation's included), [`ErrorKind::Busy`] when the role is held.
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

/// The audio-thread half of an activated plugin: `Send + Sync`, so it moves to the audio callback.
///
/// It holds the activation and the scratch reserved at [`activate`](Plugin::activate), and nothing of
/// the app's: dropping it on the audio thread, at a stream's teardown, runs no app code. Dropping it inside a
/// realtime scope is a debug-build panic.
///
/// The last owner of the activation frees its scratch (the memory `process` builds the C events in), which
/// is the [`Plugin`]'s drop or this one's, whichever is later. Send it out of the audio callback, and drop it
/// on a control thread after the stream has stopped.
///
/// # Panics
///
/// Dropping it inside an audio block (`tutti_rt_scope::RtScope`) panics in a debug build and is not checked in
/// a release build.
///
/// # Examples
///
/// ```
/// use tutti_clap::Processor;
///
/// // A `Processor` is `Send + Sync`: it moves to the thread that runs the audio callback.
/// fn is_send<T: Send + Sync>() {}
/// is_send::<Processor>();
/// ```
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
    /// Hold the [`AudioThread`] for one block: a caller that keeps it across blocks makes
    /// [`deactivate`](Plugin::deactivate) and the drop of the plugin wait that long.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Gone`] when the activation has ended, [`ErrorKind::Busy`] when the role is held (the main
    /// thread is deactivating), [`ErrorKind::WrongThread`] when this is the plugin's own main thread: not
    /// transient, so a caller that gets it never gets anything else on that thread. A thread that is both
    /// main and audio thread (an offline bounce) takes the role there with
    /// `Plugin::enter_on_main_thread(&mut processor)`, whose [`AudioThread`] also keeps the plugin borrowed; an app
    /// whose audio callback runs on the plugin's own thread has the other remedy, to run the callback on
    /// another thread.
    ///
    /// # Examples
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

    /// The counters of this activation: cumulative, never reset on read.
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts(&self.refused)
    }
}

/// The audio-thread role, held: CLAP's `[audio-thread]` calls.
///
/// It is made by [`Processor::enter`] (on another thread than the plugin's) or [`Plugin::enter_on_main_thread`] (on
/// the plugin's own, borrowing it) and releases the role when dropped.
///
/// Forgetting it (`mem::forget`, a leaked `Rc` cycle) leaves the role held for good, as forgetting a
/// `std::sync::MutexGuard` leaves its lock held: every later [`Processor::enter`] answers
/// [`ErrorKind::Busy`] and the drop of the [`Plugin`] waits forever. That is a deadlock, not undefined
/// behaviour; [`Plugin::close`] never waits and gives the plugin back instead.
///
/// It is `!Send` and `!Sync` (it holds the role's lock guard), and so is every extension view taken from it.
///
/// # Panics
///
/// Dropping it never panics. A [`Plugin`] dropped on the thread that holds an [`enter_on_main_thread`](Plugin::enter_on_main_thread)
/// one is parked, and this drop tears it down (see [`Plugin`]).
///
/// # Examples
///
/// ```
/// use tutti_clap::Processor;
///
/// fn one_block(processor: &mut Processor) -> Result<(), tutti_clap::Error> {
///     let mut audio = processor.enter()?; // takes the role (on a thread that is not the plugin's main thread)
///     let processing = audio.start_processing()?; // reaches the plugin only when it is not processing
///     // processing.process(..)?;
///     Ok(()) // `audio` drops: the role is free for `deactivate`
/// }
/// # let _ = one_block;
/// ```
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
    /// Starts processing (`start_processing`, `[audio-thread & active & !processing]`) unless the plugin is
    /// processing already, and gives the handle that processes blocks.
    ///
    /// The plugin keeps processing after the [`Processing`] drops, and across role holders, until
    /// [`stop_processing`](Self::stop_processing) or deactivation: a callback calls this once per block, and
    /// only the first call reaches the plugin.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false, [`ErrorKind::Malformed`] when it has no
    /// `start_processing`.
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

    /// Stops processing (`stop_processing`, `[audio-thread & active & processing]`); nothing when the plugin
    /// is not processing.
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

    /// `reset` (`[audio-thread & active]`): clears the plugin's state, and lets the next block's steady time
    /// go backward (plugin.h:87).
    pub fn reset(&mut self) {
        let _call = self.activation.host_state.threads.audio_call();
        let plugin = self.activation.plugin;
        if let Some(reset) = plugin.get().reset {
            // SAFETY: the plugin's own call; this thread holds the audio-thread role.
            unsafe { reset(plugin.0.as_ptr()) };
        }
        self.guard.next_steady = None;
    }

    /// Whether the plugin is processing.
    #[must_use]
    pub fn is_processing(&self) -> bool {
        self.guard.processing
    }

    /// The counters of the [`Processor`] this guard borrows, as [`Processor::counts`].
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.activation.counts(self.refused)
    }

    /// What `get_extension` gives for `id`, with the contract of [`Plugin::raw_extension`]; the extension's
    /// `[audio-thread]` functions may be called while this thread holds the role.
    pub fn raw_extension(&mut self, id: &CStr) -> Option<RawInterface<'_>> {
        raw_extension(self.activation.plugin, id)
    }

    /// The plugin's parameters in the audio context (`clap.params`), if it has them: `flush` is
    /// `[audio-thread]` here, in the activation's scratch.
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

    /// The plugin's tail in the audio context (`clap.tail`), if it has it: `get` is `[audio-thread]` here.
    pub fn tail(&mut self) -> Option<PluginTail<'_, Audio>> {
        PluginTail::new(
            self.activation.plugin,
            self.activation.extensions.tail,
            &self.activation.host_state,
        )
    }

    /// The plugin's port activation in the audio context, if it has it: `set_active` is `[audio-thread]`
    /// here, and refused unless the plugin said it can activate ports while processing.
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

    /// The plugin's flush events in the audio context (`clap.flush-events/1`), if it has them: `flush` is
    /// `[audio-thread & active]` here, in the activation's scratch.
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

    /// The plugin's gain adjustment metering (`clap.gain-adjustment-metering/0`), if it has it: `get` is
    /// `[audio-thread]`.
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

/// The audio thread's handle while the plugin is processing, from
/// [`AudioThread::start_processing`]: the only way to [`process`](Self::process) a block.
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
    /// Processes one block (`[audio-thread & active & processing]`).
    ///
    /// Nothing is allocated. A block carries the active ports only (see
    /// [`PluginAudioPortsActivation`](crate::PluginAudioPortsActivation)); the binding gives an inactive one
    /// zeros of its own. Before the plugin is called, the arguments are checked against what the plugin
    /// declared at activation, and the call is refused with [`ErrorKind::InvalidInput`] when: the frame
    /// count is outside the activation's `[min, max]`; the buffers differ in number from the active ports, or
    /// a buffer from its port in channel count; a buffer does not hold exactly `frames`, or its latency does
    /// not fit a `u32`; `F` is `f64` in an activation for 32-bit audio; an `InPlace` input is not a declared
    /// pair of an active output of this call; the input events are for another block length, number more than
    /// the activation's capacity, hold a value outside CLAP's range, or are a raw event of CLAP's core space
    /// (with the drafts, one of a draft's space); or the steady time does not fit an `i64` or goes backward
    /// (it may only after [`reset`](AudioThread::reset) and at a new activation).
    ///
    /// # Errors
    ///
    /// The refusals above, and [`ErrorKind::Refused`] when the plugin returns `CLAP_PROCESS_ERROR`: the output buffers then hold what
    /// the plugin wrote before it failed, and the caller must discard them (process.h gives them no meaning).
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

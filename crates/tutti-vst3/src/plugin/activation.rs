//! One activation: what `setupProcessing` and `activate` read and reserve, and how it ends.

use std::ptr::NonNull;
use std::sync::{Arc, MutexGuard};

use tutti_buffers::FloatWidth;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadCell;
use tutti_rt_metrics::SharedCounter;
use tutti_units::{Latency, Losses, Samples};
use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, IAudioProcessor, IAudioProcessorTrait,
    IComponentTrait, IProcessContextRequirements, IProcessContextRequirementsTrait,
    ProcessSetup as RawSetup,
};

use crate::error::{Call, Error, ErrorKind};
use crate::events::{BlockCapacity, ContextRequirements};
use crate::host_state::HostState;
use crate::objects::Scratch;
use crate::process::{ProcessMode, ProcessSetup, Tail};
use crate::tresult::{Reading, only_ok, read, refusal};

use super::buses::Layout;
use super::create::read_param_ids;
use super::{Inner, audio};

/// A borrowed pointer to the plugin's `IAudioProcessor`, owned by the `Inner` that outlives the
/// role's use of it.
#[derive(Clone, Copy)]
pub(super) struct PluginPtr(pub(super) NonNull<IAudioProcessor>);

impl PluginPtr {
    /// The processor as a borrowed interface pointer.
    ///
    /// # Safety
    ///
    /// The plugin object must be alive (its role not gone).
    pub(super) unsafe fn com(&self) -> ComRef<'_, IAudioProcessor> {
        // SAFETY: the pointer is non-null by construction; the caller keeps the object alive.
        unsafe { ComRef::from_raw_unchecked(self.0.as_ptr()) }
    }
}

// SAFETY: the pointer is dereferenced only under the role's lock after seeing `!gone`, and `Inner::deactivate`
// sets `gone` under that lock before the plugin's object is released. The plugin's `process` is the one call
// made from the audio thread; VST 3 makes the processor callable from any one thread at a time.
unsafe impl Send for PluginPtr {}
// SAFETY: as above.
unsafe impl Sync for PluginPtr {}

/// A `getTailSamples` answer as a [`Tail`].
pub(super) fn tail_of(raw: u32) -> Tail {
    match raw {
        0 => Tail::None,
        u32::MAX => Tail::Unbounded,
        n => Tail::Finite(Samples::new(n as usize)),
    }
}

/// The zeroed channels of one inactive output bus.
pub(super) type SilentChannels = Box<[Box<[u64]>]>;

pub(super) struct Tables {
    pub(super) inputs: Box<[AudioBusBuffers]>,
    pub(super) outputs: Box<[AudioBusBuffers]>,
    pub(super) in_ptrs: Box<[Box<[*mut std::ffi::c_void]>]>,
    pub(super) out_ptrs: Box<[Box<[*mut std::ffi::c_void]>]>,
    /// What an inactive bus is given: one zeroed channel shared by every inactive input, and zeroed
    /// channels of their own for each inactive output (a plugin may write to what it is given).
    pub(super) silent_in: Box<[u64]>,
    pub(super) silent_out: Box<[SilentChannels]>,
}

/// What the audio-thread role's lock protects.
pub(crate) struct ActivationState {
    pub(super) gone: bool,
    pub(super) processing: bool,
    pub(super) last_system_time: Option<i64>,
    pub(super) scratch: Scratch,
    pub(super) tables: Tables,
}

// SAFETY: the raw pointers of `Tables` point into the tables' own boxes; the state is touched only under the
// role's lock.
unsafe impl Send for ActivationState {}

/// The audio-thread half of one activation: shared by the `Plugin` and its `Processor`.
pub(crate) struct Activation {
    pub(super) plugin: PluginPtr,
    pub(super) host_state: Arc<HostState>,
    pub(super) layout: Layout,
    pub(super) setup: ProcessSetup,
    pub(super) width: FloatWidth,
    pub(super) params: Box<[u32]>,
    /// Whether a block's context carries the system time: the plugin asks for it, or says nothing
    /// of what it asks for.
    pub(super) sends_system_time: bool,
    /// What one block's input lists hold.
    pub(super) input: BlockCapacity,
    pub(super) span: audio::Span,
    pub(super) refused_events: SharedCounter<Losses>,
    pub(super) refused_changes: SharedCounter<Losses>,
    /// What the two counters read when the activation began: a set taken back has counted for the
    /// one before.
    pub(super) refused_events_before: Losses,
    pub(super) refused_changes_before: Losses,
    pub(super) state: Mutex<ActivationState>,
    /// A plugin dropped on its own thread while that thread holds the role through
    /// `enter_on_main_thread`, until the `AudioThread` that holds it ends.
    pub(super) parked: MainThreadCell<Box<Inner>>,
}

#[derive(Clone, Copy)]
pub(super) struct Configured {
    pub(super) setup: ProcessSetup,
    pub(super) f32_ok: bool,
    pub(super) f64_ok: bool,
    pub(super) width: FloatWidth,
}

/// Refuses a capacity beyond what the binding reserves.
fn check_capacity(capacity: BlockCapacity) -> Result<(), Error> {
    if capacity.events.count > (1 << 20)
        || capacity.events.raw_bytes > (1 << 30)
        || capacity.changes.queues > (1 << 16)
        || capacity.changes.points > (1 << 20)
    {
        return Err(Error::new(
            Call::Activate,
            ErrorKind::InvalidInput,
            "a capacity is beyond what the binding reserves",
        ));
    }
    Ok(())
}

impl Tables {
    /// The tables for the buses of `layout` and blocks of up to `block` frames.
    fn new(layout: &Layout, block: usize) -> Self {
        type Ptrs = Box<[Box<[*mut std::ffi::c_void]>]>;
        let table = |channels: &[u32]| -> (Box<[AudioBusBuffers]>, Ptrs) {
            let ptrs: Ptrs = channels
                .iter()
                .map(|&c| vec![std::ptr::null_mut(); (c as usize).max(1)].into_boxed_slice())
                .collect();
            let buffers = ptrs
                .iter()
                .map(|p| AudioBusBuffers {
                    numChannels: 0,
                    silenceFlags: 0,
                    __field0: AudioBusBuffers__type0 {
                        channelBuffers32: p.as_ptr().cast_mut().cast(),
                    },
                })
                .collect();
            (buffers, ptrs)
        };
        let (inputs, in_ptrs) = table(&layout.audio_in);
        let (outputs, out_ptrs) = table(&layout.audio_out);
        // The buffers of the inactive buses: zeroed, sized for the largest block of either sample type.
        let any_inactive_in = layout.active_in.iter().any(|a| !a);
        let silent_in = vec![0u64; if any_inactive_in { block } else { 0 }].into_boxed_slice();
        let silent_out = layout
            .audio_out
            .iter()
            .zip(&layout.active_out)
            .map(|(&channels, &active)| {
                (0..if active { 0 } else { channels })
                    .map(|_| vec![0u64; block].into_boxed_slice())
                    .collect::<Box<[_]>>()
            })
            .collect::<Box<[_]>>();
        Self {
            inputs,
            outputs,
            in_ptrs,
            out_ptrs,
            silent_in,
            silent_out,
        }
    }
}

impl Inner {
    pub(super) fn can_process(&self, width: FloatWidth) -> bool {
        let size = match width {
            FloatWidth::F32 => 0,
            FloatWidth::F64 => 1,
        };
        // SAFETY: `(Initialized | Connected)`.
        read(unsafe { self.processor().canProcessSampleSize(size) }) == Reading::Ok
    }

    pub(super) fn setup(
        &mut self,
        setup: ProcessSetup,
        width: FloatWidth,
        f32_ok: bool,
        f64_ok: bool,
    ) -> Result<(), Error> {
        let supported = match width {
            FloatWidth::F32 => f32_ok,
            FloatWidth::F64 => f64_ok,
        };
        if !supported {
            return Err(Error::new(
                Call::SetupProcessing,
                ErrorKind::Unsupported,
                "the plugin does not process samples of this type",
            ));
        }
        let mut raw = RawSetup {
            processMode: match setup.mode {
                ProcessMode::Realtime => 0,
                ProcessMode::Offline => 2,
            },
            symbolicSampleSize: match width {
                FloatWidth::F32 => 0,
                FloatWidth::F64 => 1,
            },
            maxSamplesPerBlock: i32::try_from(setup.max_block.get()).map_err(|_| {
                Error::new(
                    Call::SetupProcessing,
                    ErrorKind::InvalidInput,
                    "the largest block is above i32::MAX",
                )
            })?,
            sampleRate: setup.sample_rate.get(),
        };
        self.host_state.mark_used();
        // SAFETY: `raw` is valid for the call.
        let r = unsafe { self.processor().setupProcessing(&mut raw) };
        only_ok(
            Call::SetupProcessing,
            r,
            "the plugin refused setupProcessing",
        )?;
        self.configured = Some(Configured {
            setup,
            f32_ok,
            f64_ok,
            width,
        });
        Ok(())
    }

    /// `getProcessContextRequirements`, `None` without the interface.
    pub(super) fn context_requirements(&self) -> Option<ContextRequirements> {
        let p = self.component().cast::<IProcessContextRequirements>()?;
        // SAFETY: `[UI-thread & Setup Done]`.
        Some(ContextRequirements::from_bits_retain(unsafe {
            p.getProcessContextRequirements()
        }))
    }

    pub(super) fn latency(&self) -> Result<Latency, Error> {
        // SAFETY: `[UI-thread & Setup Done]`.
        let n = unsafe { self.processor().getLatencySamples() };
        Latency::new(Samples::new(n as usize))
            .ok_or_else(|| Error::malformed(Call::Latency, "the latency is not a latency"))
    }

    pub(super) fn activate(
        &mut self,
        input: BlockCapacity,
        output: BlockCapacity,
    ) -> Result<Arc<Activation>, Error> {
        let op = Call::Activate;
        // `activate` is a method of `Plugin<SetUp>`, which only `setup_processing` makes, after storing this.
        let configured = self
            .configured
            .expect("a set up plugin has its configuration");
        check_capacity(input)?;
        check_capacity(output)?;
        let layout = self.read_layout()?;
        let params = match &self.controller {
            Some(c) => read_param_ids(&c.ptr)?,
            None => Vec::new(),
        };
        let scratch = Scratch::new(
            Arc::clone(&self.host_state),
            input,
            output,
            &layout.event_in,
            &layout.event_out,
        );
        let tables = Tables::new(&layout, configured.setup.max_block.get());
        let sends_system_time = self
            .context_requirements()
            .is_none_or(|needs| needs.contains(ContextRequirements::SYSTEM_TIME));
        // SAFETY: `[UI-thread & Setup Done]`.
        let r = unsafe { self.component().setActive(1) };
        only_ok(op, r, "the plugin refused setActive(true)")?;
        // From here the plugin may not open or close a queue; what it opened inside `setActive(true)` stays.
        self.exchange.set_active(true);
        self.host_state.threads.set_processor_live(true);
        let activation = Arc::new(Activation {
            plugin: PluginPtr(
                NonNull::new(self.processor().as_ptr()).expect("a ComPtr is non-null"),
            ),
            host_state: Arc::clone(&self.host_state),
            setup: configured.setup,
            width: configured.width,
            params: params.into_boxed_slice(),
            sends_system_time,
            input,
            span: audio::Span::open(self.host_state.realtime_totals()),
            refused_events: scratch.refused_events.reader().clone(),
            refused_changes: scratch.refused_changes.reader().clone(),
            refused_events_before: scratch.refused_events.reader().get(),
            refused_changes_before: scratch.refused_changes.reader().get(),
            state: Mutex::new_initialized(ActivationState {
                gone: false,
                processing: false,
                last_system_time: None,
                scratch,
                tables,
            }),
            layout: layout.clone(),
            parked: MainThreadCell::new(self.host_state.threads.main),
        });
        self.layout = Some(layout.public);
        self.activation = Some(Arc::clone(&activation));
        Ok(activation)
    }

    pub(super) fn deactivate(
        &mut self,
        wait: bool,
        held: Option<MutexGuard<'_, ActivationState>>,
    ) -> Result<Option<Error>, Error> {
        let Some(activation) = self.activation.clone() else {
            return Ok(None);
        };
        let busy = || {
            Error::new(
                Call::Deactivate,
                ErrorKind::Busy,
                "the audio-thread role is held",
            )
        };
        if self.host_state.threads.holds_via_enter() {
            // This thread forgot an `AudioThread`: waiting for it could never end.
            return Err(busy());
        }
        let mut state = match held {
            Some(held) => held,
            None if wait => activation.state.lock(),
            None => activation.state.try_lock().ok_or_else(busy)?,
        };
        // `gone` first: no `enter` gets in from here on. The role is held only to stop processing, which is
        // `[processing-thread]`; `setActive(false)` is `[UI-thread]` and runs with none held.
        state.gone = true;
        self.host_state.threads.set_processor_live(false);
        if state.processing {
            self.host_state.threads.hold(false);
            // SAFETY: the plugin's own call; this thread holds the role, so it is the processing thread.
            unsafe { activation.plugin.com().setProcessing(0) };
            state.processing = false;
            self.host_state.threads.release();
        }
        drop(state);
        activation.span.close(self.host_state.realtime_totals());
        // "The host guarantees that all blocks are send before the plug-in is deactivated": no block is
        // running (the role was taken), so what the plugin sent is delivered now, on this thread, and
        // the plugin may close its queues from here on, `setActive(false)` included.
        self.exchange.set_active(false);
        self.exchange.flush();
        // SAFETY: `[UI-thread & Setup Done]` with the role released.
        let result = unsafe { self.component().setActive(0) };
        self.activation = None;
        self.layout = None;
        Ok((read(result) != Reading::Ok).then(|| {
            refusal(
                Call::Deactivate,
                result,
                "the plugin refused setActive(false)",
            )
        }))
    }
}

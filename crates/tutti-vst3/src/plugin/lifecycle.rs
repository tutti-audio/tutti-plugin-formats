//! The calls that move a [`Plugin`] from one state to the next, and take the audio-thread role.

use std::any::Any;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use tutti_buffers::{Float, FloatWidth};
use tutti_units::Latency;
use tutti_vst3_sys::Steinberg::Vst::{
    IAudioPresentationLatency, IAudioPresentationLatencyTrait, IAudioProcessorTrait,
};

use crate::bus::{BusFlags, BusInfo, BusLayout, Direction, MediaType};
use crate::error::{Call, Error, ErrorKind, Failed};
use crate::events::{BlockCapacity, ContextRequirements};
use crate::id::SpeakerMask;
use crate::process::{ProcessSetup, Tail};
use crate::tresult::{Reading, read, refusal};

use super::activation::tail_of;
use super::audio::{AudioThread, Processor};
use super::buses::{bus_index, direction_raw};
use super::states::{Active, Inactive, SetUp};
use super::{Plugin, audio};

/// What [`Plugin::deactivate`] gives back.
#[derive(Debug)]
pub struct Deactivated {
    /// The plugin, set up again.
    pub plugin: Plugin<SetUp>,
    /// The plugin's refusal of `setActive(false)`, which ended the activation all the same.
    pub refused: Option<Error>,
}

impl Plugin<Inactive> {
    /// Keeps `value` until the plugin is destroyed: the app's own value, one per plugin, which the binding
    /// never looks inside.
    ///
    /// The value is dropped after the plugin objects are terminated and released and before the host context,
    /// the data-exchange state and the module, on the plugin's thread, as part of the teardown of
    /// [`close`](Plugin::close), of a drop and of the deferred teardown of a plugin swapped out under
    /// [`enter_on_main_thread`](Plugin::enter_on_main_thread). It is dropped exactly once.
    ///
    /// The value must be given before the plugin is used. The calls that make it (`createInstance`,
    /// `initialize`, the controller, the connection, and the component's state given to a separate controller)
    /// do not count. A plugin is used by a call that the header of a companion API forbids before its bind: a state load ([`load_component`](crate::PluginState::load_component), [`load_controller`](crate::PluginState::load_controller)),
    /// the editor's `createView` ([`create_editor`]), and
    /// [`setup_processing`](Plugin::setup_processing) (`setupProcessing`): a refused `setup_processing` hands the plugin back used,
    /// and so does [`into_inactive`](Plugin::into_inactive) on a plugin that was set up. `setActive` and `getProcessContextRequirements`
    /// need a configured plugin, so it has been used by their types. [`activate_bus`](Plugin::activate_bus)
    /// and the reads of a bus or a parameter do not count. The plugin is used once the call reaches it, not when
    /// it succeeds, and stays used; a call refused before it reaches the plugin does not count.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the plugin has been used, or when it holds a value already.
    /// `value` is dropped on this thread in both cases.
    ///
    /// [`create_editor`]: crate::PluginGui::create_editor
    pub fn keep_until_destroyed(&mut self, value: Box<dyn Any + Send>) -> Result<(), Error> {
        const SET: Call = Call::KeepUntilDestroyed;
        if self.inner.host_state.is_used() {
            return Err(Error::new(
                SET,
                ErrorKind::InvalidInput,
                "the plugin has already been used",
            ));
        }
        if self.inner.kept.is_some() {
            return Err(Error::new(
                SET,
                ErrorKind::InvalidInput,
                "the plugin holds a value already",
            ));
        }
        self.inner.kept = Some(value);
        Ok(())
    }

    /// Whether the plugin processes samples of type `F` (`canProcessSampleSize`): only here.
    #[must_use]
    pub fn can_process<F: Float>(&self) -> bool {
        self.inner.can_process(F::WIDTH)
    }

    /// Sets the plugin up (`setupProcessing`) for samples of type `F`; asks `canProcessSampleSize` for both
    /// sample types and keeps the answers.
    ///
    /// # Errors
    ///
    /// "set up processing": [`ErrorKind::Unsupported`] when the plugin cannot process `F`;
    /// [`ErrorKind::Refused`] when `setupProcessing` does not answer `kResultOk`. The plugin comes back in
    /// the [`Failed`].
    pub fn setup_processing<F: Float>(
        self,
        setup: ProcessSetup,
    ) -> Result<Plugin<SetUp>, Failed<Inactive>> {
        let mut this = self;
        let f32_ok = this.inner.can_process(FloatWidth::F32);
        let f64_ok = this.inner.can_process(FloatWidth::F64);
        match this.inner.setup(setup, F::WIDTH, f32_ok, f64_ok) {
            Ok(()) => Ok(this.cast()),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not configured",
            }),
        }
    }
}

impl Plugin<SetUp> {
    /// Marks the plugin [`Inactive`] again, without calling it: the plugin is initialized, connected and not
    /// active, and `setupProcessing` has to run ([`setup_processing`](Plugin::setup_processing)) before it is activated.
    ///
    /// VST 3 lets a host call `setupProcessing` again before activation, which is what
    /// [`Inactive`] to [`SetUp`] does, so every call of an `Inactive` plugin is valid after a setup. The
    /// binding's records stay as they were: the plugin stays used for
    /// [`keep_until_destroyed`](Plugin::keep_until_destroyed), the sample widths
    /// `canProcessSampleSize` answered are asked again by the next `setup_processing`, and the last setup is replaced
    /// by the next one that succeeds (activation is reached only through a successful `setup_processing`).
    #[must_use]
    pub fn into_inactive(self) -> Plugin<Inactive> {
        self.cast()
    }

    /// Sets the plugin up again (`setupProcessing`): the SDK's own host calls it after `setActive(false)`.
    ///
    /// # Errors
    ///
    /// As for `Plugin<Inactive>::setup_processing`, with the answers `canProcessSampleSize` gave then.
    pub fn setup_processing<F: Float>(
        self,
        setup: ProcessSetup,
    ) -> Result<Plugin<SetUp>, Failed<SetUp>> {
        let mut this = self;
        let (f32_ok, f64_ok) = this
            .inner
            .configured
            .map_or((true, true), |c| (c.f32_ok, c.f64_ok));
        match this.inner.setup(setup, F::WIDTH, f32_ok, f64_ok) {
            Ok(()) => Ok(this),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not configured",
            }),
        }
    }

    /// The plugin's latency in samples (`getLatencySamples`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] for a latency no `Latency` holds.
    pub fn latency(&self) -> Result<Latency, Error> {
        self.inner.latency()
    }

    /// The plugin's tail (`getTailSamples`): `0` is none, `u32::MAX` is unbounded.
    #[must_use]
    pub fn tail(&self) -> Tail {
        // SAFETY: `[UI-thread & Setup Done]`.
        tail_of(unsafe { self.inner.processor().getTailSamples() })
    }

    /// What the plugin needs of the process context, `None` when it has no `IProcessContextRequirements`: a
    /// plugin without it (any plugin before VST 3.7) is sent the whole context, so the app fills in everything it
    /// has.
    #[must_use]
    pub fn context_requirements(&self) -> Option<ContextRequirements> {
        self.inner.context_requirements()
    }

    /// Activates every bus the plugin flags `kDefaultActive`: policy the app opts into.
    ///
    /// # Errors
    ///
    /// The first bus that cannot be read or activated.
    pub fn activate_default_buses(&mut self) -> Result<(), Error> {
        for media in [MediaType::Audio, MediaType::Event] {
            for direction in [Direction::Input, Direction::Output] {
                let infos: Vec<BusInfo> =
                    self.buses(media, direction)?.collect::<Result<_, _>>()?;
                for (index, info) in infos.iter().enumerate() {
                    if info.flags.contains(BusFlags::DEFAULT_ACTIVE) {
                        self.activate_bus(media, direction, index)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Activates the plugin (`setActive(true)`) and splits it into the main-thread `Plugin<Active>` and the
    /// [`Processor`].
    ///
    /// Reserves, before `setActive(true)`, everything `process` needs, so the audio thread allocates
    /// nothing: lists for blocks of `input` from the app and of `output` from the plugin. No bus is activated here ([`activate_default_buses`](Self::activate_default_buses) does).
    ///
    /// # Errors
    ///
    /// "activate": [`ErrorKind::InvalidInput`] for a capacity the memory cannot hold,
    /// [`ErrorKind::Refused`] when `setActive(true)` does not answer `kResultOk`, [`ErrorKind::Malformed`]
    /// for a bus or parameter the plugin described badly. The plugin comes back as [`SetUp`].
    pub fn activate(
        self,
        input: BlockCapacity,
        output: BlockCapacity,
    ) -> Result<(Plugin<Active>, Processor), Failed<SetUp>> {
        let mut this = self;
        match this.inner.activate(input, output) {
            Ok(activation) => Ok((this.cast(), Processor::new(activation))),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not activated",
            }),
        }
    }
}

impl Plugin<Active> {
    /// Takes the audio-thread role on this thread, which is also the plugin's main thread (an offline bounce),
    /// for as long as the [`AudioThread`] lives.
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
    /// use tutti_vst3::{Active, Plugin, Processor};
    ///
    /// fn block(plugin: &mut Plugin<Active>, processor: &mut Processor) -> Result<(), tutti_vst3::Error> {
    ///     let (mut audio, plugin) = plugin.enter_on_main_thread(processor)?;
    ///     let processing = audio.start_processing()?;
    ///     // processing.process(..)?;
    ///     plugin.host_events().for_each(drop); // a main-thread call, through the returned borrow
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
            return Err(Error::new(
                Call::Enter,
                ErrorKind::InvalidInput,
                "the processor belongs to another plugin or activation",
            ));
        }
        let guard = processor.take(audio::Thread::Plugin)?;
        Ok((
            AudioThread {
                activation: &processor.activation,
                guard: ManuallyDrop::new(guard),
                here: true,
            },
            self,
        ))
    }

    /// Deactivates the plugin: takes the role itself, so no block is running, stops processing if it is on
    /// and calls `setActive(false)`.
    ///
    /// A plugin that refuses `setActive(false)` is deactivated all the same: it comes back set up in
    /// [`Deactivated::plugin`], and [`Deactivated::refused`] holds its answer.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Busy`] when the calling thread forgot (`mem::forget`) an [`AudioThread`] of this plugin: one of
    /// [`enter_on_main_thread`](Self::enter_on_main_thread) keeps the plugin borrowed, so the call does not compile while it lives.
    pub fn deactivate(self) -> Result<Deactivated, Failed<Active>> {
        let mut this = self;
        match this.inner.deactivate(true, None) {
            Ok(refused) => Ok(Deactivated {
                plugin: this.cast(),
                refused,
            }),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not deactivated",
            }),
        }
    }

    /// The buses read at activation: no call into the plugin.
    ///
    /// # Panics
    ///
    /// Never: an active plugin has read its layout.
    #[must_use]
    pub fn bus_layout(&self) -> &BusLayout {
        self.inner
            .layout
            .as_ref()
            .expect("an active plugin has a layout")
    }

    /// The latency, to read after each activation.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] for a latency no `Latency` holds.
    pub fn latency(&self) -> Result<Latency, Error> {
        self.inner.latency()
    }

    /// The plugin's tail (`getTailSamples`): `0` is none, `u32::MAX` is unbounded. It can change with the
    /// parameters: read it again after a change.
    #[must_use]
    pub fn tail(&self) -> Tail {
        // SAFETY: `[UI-thread & Setup Done]`.
        tail_of(unsafe { self.inner.processor().getTailSamples() })
    }

    /// The arrangement of an audio bus, from the layout read at activation.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for a bus the plugin does not have, [`ErrorKind::Refused`] for one whose
    /// arrangement it declined to give.
    pub fn bus_arrangement(
        &self,
        direction: Direction,
        index: usize,
    ) -> Result<SpeakerMask, Error> {
        let error = |kind, what| Error::new(Call::SetBusArrangements, kind, what);
        self.bus_layout()
            .audio(direction)
            .get(index)
            .ok_or_else(|| error(ErrorKind::NotFound, "the plugin has no such bus"))?
            .arrangement()
            .ok_or_else(|| {
                error(
                    ErrorKind::Refused,
                    "the plugin declined to give a bus arrangement",
                )
            })
    }

    /// Tells the plugin the latency from the bus to the interface; `0` is none or unknown.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin has no `IAudioPresentationLatency`;
    /// [`ErrorKind::Refused`] otherwise.
    pub fn set_presentation_latency(
        &mut self,
        direction: Direction,
        bus: usize,
        latency: Latency,
    ) -> Result<(), Error> {
        let op = Call::SetPresentationLatency;
        let Some(p) = self.inner.component().cast::<IAudioPresentationLatency>() else {
            return Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the plugin has no IAudioPresentationLatency",
            ));
        };
        let bus = bus_index(op, bus)?;
        // SAFETY: `[UI-thread & Activated]`.
        let r = unsafe {
            p.setAudioPresentationLatencySamples(
                direction_raw(direction),
                bus,
                latency.get().get() as u32,
            )
        };
        match read(r) {
            Reading::Ok => Ok(()),
            Reading::NotImplemented => Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the plugin does not take a presentation latency",
            )
            .with_tresult(r)),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused the presentation latency",
            )),
        }
    }
}

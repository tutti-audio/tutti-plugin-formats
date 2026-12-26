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

/// What [`Plugin::deactivate`] returns: the plugin, and whether it refused.
#[derive(Debug)]
pub struct Deactivated {
    /// The plugin, set up again and ready to be activated.
    pub plugin: Plugin<SetUp>,
    /// The plugin's refusal of `setActive(false)`. The activation ended all the same.
    pub refused: Option<Error>,
}

impl Plugin<Inactive> {
    /// Stores a value of your own with the plugin, to be dropped when the plugin is destroyed.
    ///
    /// There is one per plugin, and the binding never looks inside it. It is dropped exactly once,
    /// on the plugin's thread: after the plugin's objects are released, and before the host
    /// context, the data-exchange state and the module. That is true for [`close`](Plugin::close),
    /// for a drop, and for a teardown delayed by
    /// [`enter_on_main_thread`](Plugin::enter_on_main_thread).
    ///
    /// It must be given before the plugin is used. The calls that create the plugin do not count
    /// (`createInstance`, `initialize`, the controller, the connection, and the state given to a
    /// separate controller). These make it used, and it stays used:
    ///
    /// - a state load ([`load_component`](crate::PluginState::load_component),
    ///   [`load_controller`](crate::PluginState::load_controller));
    /// - the editor's `createView` ([`create_editor`]);
    /// - [`setup_processing`](Plugin::setup_processing) (`setupProcessing`), also when refused;
    /// - anything that needs a set-up plugin.
    ///
    /// A call refused before it reaches the plugin does not count. So do
    /// [`activate_bus`](Plugin::activate_bus) and reading a bus or a parameter.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] if the plugin has been used, or already has a value. `value` is
    /// dropped on this thread in both cases.
    ///
    /// # Examples
    ///
    /// The value is dropped when the plugin is:
    ///
    /// ```
    /// use std::sync::Arc;
    /// # use tutti_vst3::{Host, Module};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.filter_map(Result::ok)
    /// #     .find(|c| c.is_effect()).ok_or("none")?;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "docs")?, &class.id)?;
    ///
    /// let value = Arc::new(());
    /// plugin.keep_until_destroyed(Box::new(value.clone()))?;
    /// assert_eq!(Arc::strong_count(&value), 2);
    /// // Only one value per plugin.
    /// assert!(plugin.keep_until_destroyed(Box::new(())).is_err());
    ///
    /// plugin.close()?;
    /// assert_eq!(Arc::strong_count(&value), 1);
    /// # Ok(())
    /// # }
    /// ```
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

    /// Returns `true` if the plugin can process samples of type `F`, `f32` or `f64`
    /// (`canProcessSampleSize`).
    ///
    /// See [`Plugin`] for an example.
    #[must_use]
    pub fn can_process<F: Float>(&self) -> bool {
        self.inner.can_process(F::WIDTH)
    }

    /// Tells the plugin the sample type, rate and largest block (`setupProcessing`), and returns it
    /// set up.
    ///
    /// `canProcessSampleSize` is asked for both sample types, and the answers are kept.
    ///
    /// # Errors
    ///
    /// The plugin comes back in the [`Failed`], and the reason starts "set up processing".
    ///
    /// - [`ErrorKind::Unsupported`] if the plugin cannot process `F`.
    /// - [`ErrorKind::Refused`] if `setupProcessing` does not answer `kResultOk`.
    ///
    /// See [`Plugin`] for an example.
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
    /// Returns the plugin as [`Inactive`] again, without calling it.
    ///
    /// The plugin is initialized, connected and not active, and
    /// [`setup_processing`](Plugin::setup_processing) must run before it is activated. VST 3 lets a
    /// host call `setupProcessing` again before activation, so every call of an `Inactive` plugin
    /// is valid after a setup.
    ///
    /// The binding's records stay: the plugin still counts as used for
    /// [`keep_until_destroyed`](Plugin::keep_until_destroyed), and the last setup is replaced by
    /// the next one that succeeds.
    ///
    /// See [`Plugin`] for an example.
    #[must_use]
    pub fn into_inactive(self) -> Plugin<Inactive> {
        self.cast()
    }

    /// Sets the plugin up again, with a new rate or block size (`setupProcessing`).
    ///
    /// The SDK's own host does this after `setActive(false)`.
    ///
    /// # Errors
    ///
    /// As for the first [`setup_processing`](Plugin::setup_processing), with the answers
    /// `canProcessSampleSize` gave then.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Failed, Plugin, ProcessSetup, SetUp};
    ///
    /// fn change_rate(plugin: Plugin<SetUp>, setup: ProcessSetup) -> Result<Plugin<SetUp>, Failed<SetUp>> {
    ///     plugin.setup_processing::<f32>(setup)
    /// }
    /// ```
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

    /// Returns how late the plugin's output is, in frames (`getLatencySamples`). This is its
    /// *latency*.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] for a latency no `Latency` can contain.
    ///
    /// See [`Plugin`] for an example.
    pub fn latency(&self) -> Result<Latency, Error> {
        self.inner.latency()
    }

    /// Returns how long the plugin keeps sounding after its input stops (`getTailSamples`).
    ///
    /// This is its *tail*. `0` is none, and `u32::MAX` is unbounded.
    #[must_use]
    pub fn tail(&self) -> Tail {
        // SAFETY: `[UI-thread & Setup Done]`.
        tail_of(unsafe { self.inner.processor().getTailSamples() })
    }

    /// Returns which parts of the transport the plugin says it needs.
    ///
    /// `None` for a plugin without `IProcessContextRequirements` (any plugin before VST 3.7). Such
    /// a plugin is sent everything, so fill in everything you have.
    #[must_use]
    pub fn context_requirements(&self) -> Option<ContextRequirements> {
        self.inner.context_requirements()
    }

    /// Switches on every bus that the plugin marks as active by default (`kDefaultActive`).
    ///
    /// All buses start switched off, so this is the usual step before
    /// [`activate`](Plugin::activate). It is a choice of your app's: you may instead call
    /// [`activate_bus`](Plugin::activate_bus) yourself.
    ///
    /// # Errors
    ///
    /// The first bus that cannot be read or switched on.
    ///
    /// See [`Plugin`] for an example.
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

    /// Activates the plugin (`setActive(true)`) and splits it into the main-thread handle and the
    /// [`Processor`] for the audio thread.
    ///
    /// Before `setActive(true)`, everything `process` needs is allocated, so the audio thread
    /// allocates nothing. `input` sizes the lists for what the app sends and `output` the lists for
    /// what the plugin writes. No bus is switched on here
    /// ([`activate_default_buses`](Self::activate_default_buses) does that).
    ///
    /// # Errors
    ///
    /// The plugin comes back as [`SetUp`], and the reason starts "activate".
    ///
    /// - [`ErrorKind::InvalidInput`] for a capacity the memory cannot hold.
    /// - [`ErrorKind::Refused`] if `setActive(true)` does not answer `kResultOk`.
    /// - [`ErrorKind::Malformed`] for a bus or parameter the plugin described badly.
    ///
    /// See [`Plugin`] for an example.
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
    /// Takes the audio-thread role on this thread, which is also the plugin's main thread.
    ///
    /// Use it when one thread does both, as when rendering to a file. A processor on another thread
    /// uses [`Processor::enter`] instead, which refuses on the plugin's thread.
    ///
    /// You get the [`AudioThread`] and the plugin back together, as `split_at_mut` gives two
    /// halves. So the plugin stays mutably borrowed while the `AudioThread` is used: it cannot be
    /// dropped, closed, deactivated or moved meanwhile, and you make main-thread calls through the
    /// returned `&mut Plugin`. Keep the `AudioThread` for one block.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`] if `processor` is not the one of this plugin's current
    ///   activation.
    /// - [`ErrorKind::Busy`] if the role is in use.
    ///
    /// The `AudioThread` keeps the plugin borrowed, so the plugin cannot be dropped by name while
    /// the role is in use:
    ///
    /// ```compile_fail,E0505
    /// use tutti_vst3::{Active, Plugin, Processor};
    ///
    /// fn drop_while_in_use(mut plugin: Plugin<Active>, mut processor: Processor) {
    ///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    ///     drop(plugin); // error[E0505]: the `AudioThread` keeps the plugin borrowed
    ///     drop(audio);
    /// }
    /// ```
    ///
    /// Letting go of the returned `&mut Plugin` early does not free the plugin:
    ///
    /// ```compile_fail,E0505
    /// use tutti_vst3::{Active, Plugin, Processor};
    ///
    /// fn drop_after_the_half_is_dropped(mut plugin: Plugin<Active>, mut processor: Processor) {
    ///     let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    ///     let _ = half;
    ///     drop(plugin); // error[E0505]: the `AudioThread` still lives
    ///     drop(audio);
    /// }
    /// ```
    ///
    /// Nor can it be closed or moved:
    ///
    /// ```compile_fail,E0505
    /// use tutti_vst3::{Active, Plugin, Processor};
    ///
    /// fn close_while_in_use(mut plugin: Plugin<Active>, mut processor: Processor) {
    ///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    ///     let _ = plugin.close(); // error[E0505]
    ///     drop(audio);
    /// }
    /// ```
    ///
    /// ```compile_fail,E0505
    /// use tutti_vst3::{Active, Plugin, Processor};
    ///
    /// fn move_while_in_use(mut plugin: Plugin<Active>, mut processor: Processor) {
    ///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    ///     let moved = plugin; // error[E0505]
    ///     drop(audio);
    ///     drop(moved);
    /// }
    /// ```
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

    /// Deactivates the plugin, and returns it set up.
    ///
    /// It takes the audio-thread role itself, so no block is running (it waits for one in
    /// progress). It stops processing if that is on, then calls `setActive(false)`.
    ///
    /// A plugin that refuses `setActive(false)` is deactivated all the same. It comes back in
    /// [`Deactivated::plugin`], and [`Deactivated::refused`] has its answer.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Busy`] if this thread forgot (`mem::forget`) an [`AudioThread`] of this plugin,
    /// so the wait could never end.
    ///
    /// See [`Plugin`] for an example.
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

    /// Returns the buses that were read at activation. The plugin is not called.
    ///
    /// See [`BusLayout`] for an example.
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

    /// Returns the latency in frames. Read it again after each activation.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] for a latency no `Latency` can contain.
    ///
    /// See [`Plugin`] for an example.
    pub fn latency(&self) -> Result<Latency, Error> {
        self.inner.latency()
    }

    /// Returns the tail (`getTailSamples`): `0` is none, `u32::MAX` is unbounded.
    ///
    /// It can change with the parameters, so read it again after a change.
    #[must_use]
    pub fn tail(&self) -> Tail {
        // SAFETY: `[UI-thread & Setup Done]`.
        tail_of(unsafe { self.inner.processor().getTailSamples() })
    }

    /// Returns which speakers an audio bus feeds, as read at activation.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`] for a bus the plugin does not have.
    /// - [`ErrorKind::Refused`] for one whose arrangement it declined to give.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Active, Direction, Error, Plugin, SpeakerMask};
    ///
    /// fn is_stereo_out(plugin: &Plugin<Active>) -> Result<bool, Error> {
    ///     Ok(plugin.bus_arrangement(Direction::Output, 0)? == SpeakerMask::STEREO)
    /// }
    /// ```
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

    /// Tells the plugin the latency from a bus to the audio interface. `0` is none or unknown.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Unsupported`] if the plugin has no `IAudioPresentationLatency`.
    /// - [`ErrorKind::Refused`] otherwise.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Active, Direction, Error, ErrorKind, Plugin};
    /// use tutti_vst3::tutti_units::{Latency, Samples};
    ///
    /// fn report(plugin: &mut Plugin<Active>) -> Result<(), Error> {
    ///     let Some(latency) = Latency::new(Samples::new(256)) else {
    ///         return Ok(());
    ///     };
    ///     match plugin.set_presentation_latency(Direction::Output, 0, latency) {
    ///         // Many plugins take no presentation latency.
    ///         Err(error) if error.kind() == ErrorKind::Unsupported => Ok(()),
    ///         other => other,
    ///     }
    /// }
    /// ```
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

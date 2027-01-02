use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use objc2::msg_send;
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2_audio_toolbox::AUAudioUnit;
use objc2_foundation::{NSArray, NSNumber, NSObjectNSKeyValueCoding, NSString, ns_string};
use tutti_buffers::MaxBlock;
use tutti_units::{SampleRate, Seconds};

use crate::bus::{Buses, Direction, set_rate};
use crate::component::{Component, component_type};
use crate::error::{Error, ErrorKind, Failed};
use crate::host::{InstanceId, Notify};
use crate::notices::{Notices, Observation, ParameterEdit};
use crate::process::{Processor, Rendering, Slot};
use crate::render_quality::RenderQuality;
use crate::shared_unit::SharedUnit;
use crate::v2::V2;

mod sealed {
    pub trait Sealed {}
}

/// The state of a [`Plugin`], as a type: [`Inactive`] or [`Active`].
///
/// A method that only one state allows exists only on a plugin of that state. Only these two types
/// implement the trait.
pub trait State: sealed::Sealed {}

/// The state of a plugin that cannot render yet: its buses can be changed.
#[derive(Debug)]
pub struct Inactive;

/// The state of a plugin that is ready to render, through its [`Processor`].
#[derive(Debug)]
pub struct Active;

impl sealed::Sealed for Inactive {}
impl sealed::Sealed for Active {}
impl State for Inactive {}
impl State for Active {}

/// How many MIDI cables there can be each way: a cable's number is a `UInt8`.
const MAX_CABLES: usize = 256;

/// Counts of what went wrong with a plugin, returned by [`Plugin::counts`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Counts {
    /// How often the app's [`Host::with_notify`](crate::Host::with_notify) call panicked.
    ///
    /// Each panic ended before it reached Apple's code.
    pub panics: u64,
}

/// A number of input channels and a number of output channels that a unit can have together.
///
/// It is one pair of Apple's `channelCapabilities`, returned by [`Plugin::channel_capabilities`].
/// One or more is that many channels, and zero is a side with no buses.
///
/// A negative number is Apple's own rule:
///
/// - -1 on both sides is any number, the same on both.
/// - -1 and -2 is any number on either.
/// - Below that, up to so many in total over all the side's buses.
///
/// # Examples
///
/// Looking for a unit that takes any number of channels, as long as input and output match:
///
/// ```no_run
/// use tutti_au::{ChannelCapability, Plugin};
///
/// fn any_matched(plugin: &Plugin) -> bool {
///     let pairs = plugin.channel_capabilities();
///     pairs.is_empty() || pairs.contains(&ChannelCapability { inputs: -1, outputs: -1 })
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChannelCapability {
    /// The channels of the input.
    pub inputs: isize,
    /// The channels of the output.
    pub outputs: isize,
}

/// The unit, with what the processor shares with it.
struct Inner {
    id: InstanceId,
    component: Component,
    observation: Observation,
    rendering: Option<Arc<Slot>>,
    /// Whether a call has reached the unit that ends the time for [`Plugin::keep_until_destroyed`].
    used: Cell<bool>,
    /// Last, as [`SharedUnit`] asks.
    unit: SharedUnit,
}

impl Inner {
    /// Takes the render blocks back from the processor, waiting for a block in flight, and frees
    /// the unit's render resources.
    fn deactivate(&mut self) {
        let Some(slot) = self.rendering.take() else {
            return;
        };
        let rendering = slot.take();
        // SAFETY: the resources are allocated and no render call runs: the slot was locked by any that did, and
        // is empty now.
        unsafe { self.unit.deallocateRenderResources() };
        drop(rendering);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.deactivate();
    }
}

/// One loaded Audio Unit, version 2 or 3 (`AUAudioUnit`), used from the main thread.
///
/// A new plugin is [`Inactive`]. [`activate`](Self::activate) turns it into a `Plugin<Active>` and
/// the [`Processor`] that renders; [`deactivate`](Self::deactivate) turns it back. Dropping it
/// deactivates it first, which waits for a block the processor is rendering.
///
/// # Examples
///
/// What a unit says about itself. The `latency` is how late the output is, and the tail time is how
/// long it keeps sounding after the input stops:
///
/// ```no_run
/// use tutti_au::Plugin;
///
/// fn describe(plugin: &Plugin) {
///     println!("{}", plugin.component().name().unwrap_or_default());
///     println!("takes notes: {}", plugin.takes_midi());
///     println!("latency {:?}", plugin.latency());
///     println!("tail {:?}", plugin.tail_time());
///     for bus in plugin.output_buses().iter() {
///         println!("{:?}: {:?}", bus.name(), bus.channel_map());
///     }
/// }
/// ```
///
/// Changing settings that are not parameters, before playing:
///
/// ```no_run
/// use tutti_au::{Plugin, RenderQuality};
///
/// fn set_up(plugin: &mut Plugin) {
///     plugin.set_render_quality(RenderQuality::MAX); // the most the unit spends on quality
///     plugin.set_context_name(Some("Lead vocal")); // the unit may show the track's name
///     plugin.set_should_bypass_effect(false); // process the input, do not pass it through
/// }
/// ```
///
/// # When the unit is closed
///
/// The system closes a version 2 unit a quarter of a second after the last of these is dropped: its
/// plugin, parameters, views and requests for one. This happens when the main thread's loop turns.
/// The unit's last events may still be on their way, and would crash the program if the unit were
/// gone. A unit that is still waiting when the program ends is never closed.
pub struct Plugin<S: State = Inactive> {
    /// Boxed, as the plugin is moved from one state to the other and in an error.
    inner: Box<Inner>,
    _state: PhantomData<(S, *const ())>,
}

impl<S: State> fmt::Debug for Plugin<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("id", &self.inner.id)
            .field("component", &self.inner.component)
            .field("active", &self.inner.rendering.is_some())
            .finish()
    }
}

impl<S: State> Plugin<S> {
    /// Returns the plugin's number, unique in the process.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.inner.id
    }

    /// Returns the unit this is an instance of.
    #[must_use]
    pub fn component(&self) -> Component {
        self.inner.component
    }

    /// Returns `true` if the unit is loaded in this process (`isLoadedInProcess`), where it then
    /// renders.
    ///
    /// When it is `false`, another process renders it. This is what the system did, whatever
    /// [`AudioUnitProcess`](crate::AudioUnitProcess) asked for.
    #[must_use]
    pub fn is_loaded_in_process(&self) -> bool {
        // SAFETY: a property read on the main thread, as `Plugin` is `!Send`.
        unsafe { self.inner.unit.isLoadedInProcess() }
    }

    /// For this crate's tests: a check that says whether the unit's object still exists.
    #[doc(hidden)]
    pub fn unit_alive_check(&self) -> impl Fn() -> bool + use<S> {
        let unit = Weak::from_retained(self.unit());
        move || unit.load().is_some()
    }

    /// Returns the buses that take audio.
    #[must_use]
    pub fn input_buses(&self) -> Buses<'_, S> {
        Buses::new(&self.inner.unit, Direction::Input)
    }

    /// Returns the buses that give audio.
    #[must_use]
    pub fn output_buses(&self) -> Buses<'_, S> {
        Buses::new(&self.inner.unit, Direction::Output)
    }

    /// Returns the latency: how late the output is, as the unit reports it.
    ///
    /// A unit may only know it once it is active.
    #[must_use]
    pub fn latency(&self) -> Seconds {
        // SAFETY: as in `is_loaded_in_process`.
        Seconds::new(unsafe { self.inner.unit.latency() })
    }

    /// Returns the tail time: how long the output goes on after the input ends.
    ///
    /// It is what the unit reports, and infinite for a unit that may never end.
    #[must_use]
    pub fn tail_time(&self) -> Seconds {
        // SAFETY: as in `is_loaded_in_process`.
        Seconds::new(unsafe { self.inner.unit.tailTime() })
    }

    /// Returns counts of what went wrong since the plugin was made. They only grow.
    #[must_use]
    pub fn counts(&self) -> Counts {
        Counts {
            panics: self.inner.observation.notify_panics(),
        }
    }

    /// Returns what changed since the last call, and clears it.
    ///
    /// The host's [`with_notify`](crate::Host::with_notify) call says when to look.
    ///
    /// # Examples
    ///
    /// What a main thread does when it is woken:
    ///
    /// ```no_run
    /// use tutti_au::{Notices, Plugin};
    ///
    /// fn after_wake(plugin: &Plugin<tutti_au::Active>) {
    ///     let notices = plugin.take_notices();
    ///     if notices.contains(Notices::PARAMETERS) {
    ///         let parameters = plugin.parameters(); // list them again
    ///         println!("{} parameters", parameters.len());
    ///     }
    ///     if notices.contains(Notices::LATENCY) {
    ///         println!("latency is now {:?}", plugin.latency());
    ///     }
    ///     for edit in plugin.take_edits() {
    ///         println!("{} is now {}", edit.address, edit.value);
    ///     }
    /// }
    /// ```
    ///
    /// A version 2 unit in this process never sends [`Notices::PARAMETER_VALUES`]: its new values
    /// are [edits](Self::take_edits). One in another process sends it, as seen on macOS 26.
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.observation.take_notices()
    }

    /// Returns the changes the unit and its window made to parameters since the last call.
    ///
    /// The changes of one parameter are in order. Of values that follow each other, only the last
    /// is given. The system does not keep the order between parameters.
    ///
    /// When a version 2 unit in this process takes a state or a preset, from the host or in its own
    /// window, every parameter is here with its new value, a moment later. A version 3 unit sends
    /// [`Notices::PARAMETER_VALUES`] for that: read the values then, with
    /// [`Parameter::value`](crate::Parameter::value).
    ///
    /// A version 2 unit in another process sends that notice too. On macOS 26, with Apple's units,
    /// a state that the host set brought no edit, and a factory preset brought edits beside the
    /// notice. A change that a [`ParameterEvent`](crate::ParameterEvent) made in a block of such a
    /// unit can come back as an edit.
    ///
    /// See [`take_notices`](Self::take_notices) for an example.
    #[must_use]
    pub fn take_edits(&self) -> Vec<ParameterEdit> {
        self.inner.observation.take_edits()
    }

    /// Returns `true` if the unit takes MIDI.
    ///
    /// Those are instruments, effects that take MIDI (Apple's "music device" and "music effect")
    /// and MIDI processors.
    #[must_use]
    pub fn takes_midi(&self) -> bool {
        // SAFETY: as in `is_loaded_in_process`.
        let is_music = unsafe { self.inner.unit.isMusicDeviceOrEffect() };
        is_music || self.component().id().kind == component_type::MIDI_PROCESSOR
    }

    /// Returns how many MIDI cables the unit takes.
    #[must_use]
    pub fn virtual_midi_cable_count(&self) -> usize {
        // SAFETY: as in `is_loaded_in_process`.
        usize::try_from(unsafe { self.inner.unit.virtualMIDICableCount() })
            .unwrap_or(0)
            .min(MAX_CABLES)
    }

    /// Returns the names of the unit's MIDI outputs, by cable; empty when it sends no MIDI.
    #[must_use]
    pub fn midi_output_names(&self) -> Vec<String> {
        // SAFETY: as in `is_loaded_in_process`. The unit's own code answers, and may answer nil.
        let names: Option<Retained<NSArray<NSString>>> =
            unsafe { msg_send![&**self.inner.unit, MIDIOutputNames] };
        names
            .iter()
            .flatten()
            .take(MAX_CABLES)
            .map(|name| name.to_string())
            .collect()
    }

    /// Returns `true` if the unit takes MIDI Polyphonic Expression (bend and pressure per note).
    #[must_use]
    pub fn supports_mpe(&self) -> bool {
        // SAFETY: as in `is_loaded_in_process`.
        unsafe { self.inner.unit.supportsMPE() }
    }

    /// Returns the channel counts that the unit's main input and output work with together.
    ///
    /// An empty list means the unit states none. Then an effect works with any number that is the
    /// same on both.
    #[must_use]
    pub fn channel_capabilities(&self) -> Vec<ChannelCapability> {
        // SAFETY: as in `is_loaded_in_process`.
        let Some(numbers) = (unsafe { self.inner.unit.channelCapabilities() }) else {
            return Vec::new();
        };
        let numbers: Vec<_> = numbers.iter().map(|number| number.as_isize()).collect();
        let (pairs, _) = numbers.as_chunks();
        pairs
            .iter()
            .map(|&[inputs, outputs]| ChannelCapability { inputs, outputs })
            .collect()
    }

    /// Returns `true` if the unit was told to pass its input on unprocessed.
    #[must_use]
    pub fn should_bypass_effect(&self) -> bool {
        // SAFETY: as in `is_loaded_in_process`.
        unsafe { self.inner.unit.shouldBypassEffect() }
    }

    /// Tells the unit to pass its input on unprocessed (bypass), or to process it again.
    ///
    /// The unit may be told while it renders.
    ///
    /// See [`Plugin`] for an example.
    pub fn set_should_bypass_effect(&mut self, bypass: bool) {
        // SAFETY: a property write on the main thread.
        unsafe { self.inner.unit.setShouldBypassEffect(bypass) };
    }

    /// Returns how much the unit spends on quality, or `None` if it reports a number outside
    /// [`RenderQuality`]'s range.
    #[must_use]
    pub fn render_quality(&self) -> Option<RenderQuality> {
        // SAFETY: as in `is_loaded_in_process`.
        let quality = unsafe { self.inner.unit.renderQuality() };
        RenderQuality::new(u8::try_from(quality).ok()?)
    }

    /// Sets how much the unit spends on quality.
    ///
    /// See [`Plugin`] for an example.
    pub fn set_render_quality(&mut self, quality: RenderQuality) {
        // SAFETY: a property write on the main thread.
        unsafe { self.inner.unit.setRenderQuality(isize::from(quality.get())) };
    }

    /// Tells the unit where the host has it, such as the name of its track, to show in its window.
    ///
    /// See [`Plugin`] for an example.
    pub fn set_context_name(&mut self, name: Option<&str>) {
        let name = name.map(NSString::from_str);
        // SAFETY: a property write on the main thread.
        unsafe { self.inner.unit.setContextName(name.as_deref()) };
    }

    /// Returns `true` if the unit was told that it renders offline.
    #[must_use]
    pub fn is_rendering_offline(&self) -> bool {
        // SAFETY: as in `is_loaded_in_process`.
        unsafe { self.inner.unit.isRenderingOffline() }
    }
}

impl Plugin<Inactive> {
    pub(crate) fn new(
        unit: Retained<AUAudioUnit>,
        id: InstanceId,
        component: Component,
        notify: Arc<Notify>,
    ) -> Self {
        Self::wrap(Box::new(Inner {
            observation: Observation::new(
                &unit,
                // SAFETY: a property read on the main thread, where `Plugin::new` runs.
                component.is_version_2() && unsafe { unit.isLoadedInProcess() },
                notify,
            ),
            id,
            component,
            rendering: None,
            used: Cell::new(false),
            unit: SharedUnit::new(unit, component.is_version_2()),
        }))
    }

    /// Keeps a value of your own alive as long as the unit is used.
    ///
    /// Use it for something the unit needs to outlive it, such as an ARA binding. There is one per
    /// plugin, and the crate never looks inside it. It is dropped when the plugin and every
    /// [`Parameter`](crate::Parameter), [`ViewRequest`](crate::ViewRequest) and
    /// [`View`](crate::View) of it are gone. A version 2 unit is closed a little later: see
    /// [`Plugin`].
    ///
    /// Give it before the plugin is used. A plugin is used by the calls that ARA (Audio Random
    /// Access) allows only after its bind: [`activate`](Self::activate), setting a state or a
    /// preset, and [`request_view`](Self::request_view). It is used once such a call reaches the
    /// unit, also when the unit refuses, and it stays used.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`InvalidInput`](crate::ErrorKind::InvalidInput) if the plugin has
    /// been used, or keeps a value already. `value` is dropped in both cases.
    ///
    /// # Examples
    ///
    /// The second value is refused:
    ///
    /// ```no_run
    /// use tutti_au::{ErrorKind, Plugin};
    ///
    /// fn keep_two(plugin: &mut Plugin) -> Result<(), tutti_au::Error> {
    ///     plugin.keep_until_destroyed(Box::new("first"))?;
    ///     let second = plugin.keep_until_destroyed(Box::new("second"));
    ///     assert_eq!(second.unwrap_err().kind(), ErrorKind::InvalidInput);
    ///     Ok(())
    /// }
    /// ```
    pub fn keep_until_destroyed(&mut self, value: Box<dyn Any + Send>) -> Result<(), Error> {
        let refused = |reason| Err(Error::new(ErrorKind::InvalidInput, reason));
        if self.inner.used.get() {
            return refused("keep a value until destroyed: the plugin has already been used");
        }
        self.inner
            .unit
            .keep(value)
            .or_else(|_| refused("keep a value until destroyed: the plugin keeps a value already"))
    }

    /// Tells the unit whether it will render offline, where it may take longer than real time.
    ///
    /// Use it to write a file. Such a unit may block and allocate while it renders.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_au::Plugin;
    ///
    /// fn prepare_export(plugin: &mut Plugin) {
    ///     plugin.set_rendering_offline(true);
    ///     assert!(plugin.is_rendering_offline());
    /// }
    /// ```
    pub fn set_rendering_offline(&mut self, offline: bool) {
        // SAFETY: a property write on the main thread, while the unit does not render.
        unsafe { self.inner.unit.setRenderingOffline(offline) };
    }

    /// Prepares the unit to render at `sample_rate`, up to `max_frames` at a time.
    ///
    /// It renders on every enabled bus. Every bus is set to the rate and keeps its
    /// [channels](crate::Bus::channel_map). The unit renders 32-bit audio: no other width exists
    /// here.
    ///
    /// The [`Processor`] it returns is for the audio thread.
    ///
    /// # Errors
    ///
    /// Returns [`Failed`], which holds the plugin, still inactive, and an error of kind:
    ///
    /// - [`Refused`](crate::ErrorKind::Refused) if the unit does not take a bus's format, or cannot
    ///   allocate what it needs. A unit in another process may refuse a short `max_frames` for this
    ///   reason: see [`Component::instantiate_in`](crate::Component::instantiate_in).
    /// - [`Malformed`](crate::ErrorKind::Malformed) if the unit has no way to render, or a bus's
    ///   layout has another number of channels than the bus.
    /// - [`InvalidInput`](crate::ErrorKind::InvalidInput) if Apple has no layout for a bus's
    ///   channels.
    ///
    /// # Examples
    ///
    /// Stereo at 48 kHz, in blocks of up to 512 frames. On failure the plugin is still yours:
    ///
    /// ```no_run
    /// use tutti_au::tutti_buffers::MaxBlock;
    /// use tutti_au::tutti_units::{SampleRate, Samples};
    /// use tutti_au::Plugin;
    ///
    /// fn start(plugin: Plugin) -> Option<tutti_au::Processor> {
    ///     for mut bus in plugin.input_buses().iter() {
    ///         bus.set_enabled(true);
    ///     }
    ///     let max = MaxBlock::new(Samples::new(512))?;
    ///     match plugin.activate(SampleRate::new(48_000.0)?, max) {
    ///         Ok((_active, processor)) => Some(processor), // keep `_active` in a real app
    ///         Err(failed) => {
    ///             let (_plugin, error) = failed.into_parts();
    ///             eprintln!("{error}");
    ///             None
    ///         }
    ///     }
    /// }
    /// ```
    pub fn activate(
        mut self,
        sample_rate: SampleRate,
        max_frames: MaxBlock,
    ) -> Result<(Plugin<Active>, Processor), Failed> {
        match autoreleasepool(|_| self.allocate(sample_rate, max_frames)) {
            Ok(rendering) => {
                let slot = Arc::new(Slot::new(rendering));
                self.inner.rendering = Some(Arc::clone(&slot));
                Ok((Plugin::wrap(self.inner), Processor::new(slot)))
            }
            Err(error) => Err(Failed::new(self, error)),
        }
    }

    fn allocate(&self, sample_rate: SampleRate, max_frames: MaxBlock) -> Result<Rendering, Error> {
        let unit = &self.inner.unit;
        for bus in self.input_buses().iter().chain(self.output_buses().iter()) {
            set_rate(&bus, sample_rate)?;
        }
        // SAFETY: a property write on the main thread, before the resources are allocated; the property is a number.
        unsafe {
            set_number(
                unit,
                ns_string!("maximumFramesToRender"),
                max_frames.get_u32(),
            );
        }
        // The unit's blocks are fetched before its resources are allocated, as the header asks.
        let rendering = Rendering::new(self, unit, max_frames)?;
        self.mark_used();
        // SAFETY: the unit has no resources allocated: it is inactive.
        unsafe { unit.allocateRenderResourcesAndReturnError() }
            .map_err(|error| Error::from_ns_error("allocate the render resources", &error))?;
        Ok(rendering)
    }
}

impl Plugin<Active> {
    /// Ends the activation and returns the inactive plugin.
    ///
    /// The [`Processor`] answers [`Gone`](crate::ErrorKind::Gone) from now on. This waits for a
    /// block the processor is rendering.
    ///
    /// # Examples
    ///
    /// Stopping to change the buses, which only an inactive plugin allows:
    ///
    /// ```no_run
    /// use tutti_au::{Active, Plugin, Processor};
    ///
    /// fn stop(plugin: Plugin<Active>, mut processor: Processor) -> Plugin {
    ///     let plugin = plugin.deactivate();
    ///     assert!(processor.reset().is_err()); // it answers `Gone` now
    ///     plugin
    /// }
    /// ```
    #[must_use]
    pub fn deactivate(mut self) -> Plugin<Inactive> {
        self.inner.deactivate();
        Plugin::wrap(self.inner)
    }
}

impl<S: State> Plugin<S> {
    /// Reads a property of a version 2 unit that this crate has no method for.
    ///
    /// Such a property may be one the unit's maker defines. This calls `AudioUnitGetProperty` in
    /// the global scope. The unit reads `value` as it is, and writes its answer into it.
    ///
    /// # Errors
    ///
    /// - [`Unsupported`](crate::ErrorKind::Unsupported) for a version 3 unit, which has no such
    ///   properties, and for a unit in a process of its own, whose pointers would mean nothing
    ///   here.
    /// - [`Refused`](crate::ErrorKind::Refused) with the unit's status, `InvalidProperty` for a
    ///   property it does not have.
    ///
    /// # Safety
    ///
    /// Undefined behavior follows unless all of these hold, as the property's documentation states
    /// them:
    ///
    /// - `T` is the type of the property's value. The unit may write up to `size_of::<T>()` bytes.
    /// - What the unit reads from `value` is what the property asks for. A pointer in it, say, must
    ///   be valid for what the unit does with it.
    ///
    /// # Examples
    ///
    /// Reading Apple's latency property, in seconds:
    ///
    /// ```no_run
    /// use tutti_au::Plugin;
    ///
    /// fn latency_seconds(plugin: &Plugin) -> Result<f64, tutti_au::Error> {
    ///     const LATENCY: u32 = 12; // kAudioUnitProperty_Latency
    ///     let mut seconds = 0.0_f64;
    ///     // SAFETY: `AudioUnitProperties.h` gives the property a `Float64`, which the unit only
    ///     // writes.
    ///     unsafe { plugin.v2_property(LATENCY, &mut seconds)? };
    ///     Ok(seconds)
    /// }
    /// ```
    pub unsafe fn v2_property<T>(&self, property: u32, value: &mut T) -> Result<(), Error> {
        let unit = V2::new(self.unit())
            .filter(|_| self.is_loaded_in_process())
            .ok_or(Error::new(
                ErrorKind::Unsupported,
                "read a property: the unit is not a version 2 unit in this process",
            ))?;
        // SAFETY: the caller's.
        unsafe { unit.get(property, value, "read a property: the unit refused") }
    }

    /// Notes that a call reaches the unit that ends the time for [`Plugin::keep_until_destroyed`].
    pub(crate) fn mark_used(&self) {
        self.inner.used.set(true);
    }

    pub(crate) fn observation(&self) -> &Observation {
        &self.inner.observation
    }

    pub(crate) fn unit(&self) -> &SharedUnit {
        &self.inner.unit
    }

    fn wrap(inner: Box<Inner>) -> Self {
        Self {
            inner,
            _state: PhantomData,
        }
    }
}

/// Writes a property that the header gives 32 bits, and the system's own class for version 2 units 64. Key-value
/// coding converts the number to what the unit's method takes.
///
/// # Safety
///
/// The property `key` is a number, and may be written now.
pub(crate) unsafe fn set_number(unit: &AUAudioUnit, key: &NSString, number: impl Into<i64>) {
    let number = NSNumber::new_i64(number.into());
    // SAFETY: the caller's.
    unsafe { unit.setValue_forKey(Some(&number), key) };
}

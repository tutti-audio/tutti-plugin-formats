use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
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
use crate::shared_unit::SharedUnit;
use crate::v2::V2;

mod sealed {
    pub trait Sealed {}
}

/// The state of a [`Plugin`]: [`Inactive`] or [`Active`].
pub trait State: sealed::Sealed {}

/// A plugin that cannot render: its buses can be changed.
#[derive(Debug)]
pub struct Inactive;

/// A plugin with its render resources allocated, whose [`Processor`] renders.
#[derive(Debug)]
pub struct Active;

impl sealed::Sealed for Inactive {}
impl sealed::Sealed for Active {}
impl State for Inactive {}
impl State for Active {}

/// How many MIDI cables there can be each way: a cable's number is a `UInt8`.
const MAX_CABLES: usize = 256;

/// Counts of what went wrong with a plugin: [`Plugin::counts`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Counts {
    /// The panics of the app's [`Host::with_notify`](crate::Host::with_notify) call. Each ended before it reached
    /// Apple's code.
    pub panics: u64,
}

/// Numbers of channels that go together (one pair of `channelCapabilities`).
///
/// One or more is that many channels, and zero is a side with no buses. A negative number is Apple's own rule: -1 on both sides is any number, the
/// same on both; -1 and -2, any number on either; below that, up to so many in total over all the side's buses.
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
    /// Takes the render blocks back from the processor, waiting for a block in flight, and frees the unit's render
    /// resources.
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

/// An instance of a unit, version 2 or 3 (`AUAudioUnit`), for the main thread.
///
/// It is made [`Inactive`]. [`activate`](Self::activate) turns it into a `Plugin<Active>` and the [`Processor`]
/// that renders; [`deactivate`](Self::deactivate) turns it back. Dropping it deactivates it first, which waits
/// for a block the processor is rendering.
///
/// The system closes a version 2 unit a quarter of a second after the last of its plugin, parameters, views and requests
/// for one is dropped, when the main thread's loop turns: its last events may still be on their way, and would crash if it were
/// gone. One that is still waiting when the program ends is never closed.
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
    /// The plugin's number, unique in the process.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.inner.id
    }

    /// The unit this is an instance of.
    #[must_use]
    pub fn component(&self) -> Component {
        self.inner.component
    }

    /// Whether the unit's code runs in this process. A version 3 unit usually runs in its extension's.
    #[must_use]
    pub fn is_loaded_in_process(&self) -> bool {
        // SAFETY: a property read on the main thread, as `Plugin` is `!Send`.
        unsafe { self.inner.unit.isLoadedInProcess() }
    }

    /// The buses that take audio.
    #[must_use]
    pub fn input_buses(&self) -> Buses<'_, S> {
        Buses::new(&self.inner.unit, Direction::Input)
    }

    /// The buses that give audio.
    #[must_use]
    pub fn output_buses(&self) -> Buses<'_, S> {
        Buses::new(&self.inner.unit, Direction::Output)
    }

    /// How late the output is, as the unit reports it. A unit may only know it once it is active.
    #[must_use]
    pub fn latency(&self) -> Seconds {
        // SAFETY: as in `is_loaded_in_process`.
        Seconds::new(unsafe { self.inner.unit.latency() })
    }

    /// How long the output goes on after the input ends, as the unit reports it; infinite for a unit that may
    /// never end.
    #[must_use]
    pub fn tail_time(&self) -> Seconds {
        // SAFETY: as in `is_loaded_in_process`.
        Seconds::new(unsafe { self.inner.unit.tailTime() })
    }

    /// Counts of what went wrong since the plugin was made. They only grow.
    #[must_use]
    pub fn counts(&self) -> Counts {
        Counts {
            panics: self.inner.observation.notify_panics(),
        }
    }

    /// What changed since the last call. The host's [`with_notify`](crate::Host::with_notify) wakes it to look.
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.observation.take_notices()
    }

    /// The changes the unit and its view made to parameters since the last call. Those of one parameter are in
    /// order, and of its values that follow each other the last is given; the system does not keep the order between
    /// parameters.
    ///
    /// When a version 2 unit takes a state or a preset, from the host or in its own view, every parameter is here
    /// with its new value. A version 3 unit has [`Notices::PARAMETER_VALUES`] for that.
    #[must_use]
    pub fn take_edits(&self) -> Vec<ParameterEdit> {
        self.inner.observation.take_edits()
    }

    /// Whether the unit takes MIDI: an instrument, an effect that takes it (Apple's "music device" and "music
    /// effect") or a MIDI processor.
    #[must_use]
    pub fn takes_midi(&self) -> bool {
        // SAFETY: as in `is_loaded_in_process`.
        let is_music = unsafe { self.inner.unit.isMusicDeviceOrEffect() };
        is_music || self.component().id().kind == component_type::MIDI_PROCESSOR
    }

    /// How many MIDI cables the unit takes.
    #[must_use]
    pub fn virtual_midi_cable_count(&self) -> usize {
        // SAFETY: as in `is_loaded_in_process`.
        usize::try_from(unsafe { self.inner.unit.virtualMIDICableCount() })
            .unwrap_or(0)
            .min(MAX_CABLES)
    }

    /// The names of the unit's MIDI outputs, by cable; empty when it sends no MIDI.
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

    /// Whether the unit takes MIDI Polyphonic Expression.
    #[must_use]
    pub fn supports_mpe(&self) -> bool {
        // SAFETY: as in `is_loaded_in_process`.
        unsafe { self.inner.unit.supportsMPE() }
    }

    /// The numbers of channels the unit's main input and output work with together; empty when the unit states
    /// none, and then an effect works with any number that is the same on both.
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

    /// Whether the unit was told to pass its input on unprocessed.
    #[must_use]
    pub fn should_bypass_effect(&self) -> bool {
        // SAFETY: as in `is_loaded_in_process`.
        unsafe { self.inner.unit.shouldBypassEffect() }
    }

    /// Tells the unit to pass its input on unprocessed, or to process it again. It may do so while it renders.
    pub fn set_should_bypass_effect(&mut self, bypass: bool) {
        // SAFETY: a property write on the main thread.
        unsafe { self.inner.unit.setShouldBypassEffect(bypass) };
    }

    /// How much the unit spends on quality, from 0 to 127.
    #[must_use]
    pub fn render_quality(&self) -> isize {
        // SAFETY: as in `is_loaded_in_process`.
        unsafe { self.inner.unit.renderQuality() }
    }

    /// Sets how much the unit spends on quality, from 0 to 127.
    pub fn set_render_quality(&mut self, quality: isize) {
        // SAFETY: a property write on the main thread.
        unsafe { self.inner.unit.setRenderQuality(quality) };
    }

    /// Tells the unit where the host has it, as the name of its track, to show in its view.
    pub fn set_context_name(&mut self, name: Option<&str>) {
        let name = name.map(NSString::from_str);
        // SAFETY: a property write on the main thread.
        unsafe { self.inner.unit.setContextName(name.as_deref()) };
    }

    /// Whether the unit was told it renders offline.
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
            observation: Observation::new(&unit, notify),
            id,
            component,
            rendering: None,
            used: Cell::new(false),
            unit: SharedUnit::new(unit),
        }))
    }

    /// Keeps `value` as long as the unit is used: the app's own value, one per plugin, which the binding never looks
    /// inside. It is dropped when the plugin and every [`Parameter`](crate::Parameter),
    /// [`ViewRequest`](crate::ViewRequest) and [`View`](crate::View) of it are gone. A version 2 unit is closed a
    /// little later: see [`Plugin`].
    ///
    /// Give it before the plugin is used. A plugin is used by the calls that ARA allows only after its bind:
    /// [`activate`](Self::activate), setting a state or a preset, and [`request_view`](Self::request_view). It is used
    /// once such a call reaches the unit, also when the unit refuses, and it stays used.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) when the plugin has been used, or keeps a value already.
    /// `value` is dropped in both cases.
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

    /// Tells the unit whether it will render offline, where it may take longer than real time. Such a unit may
    /// block and allocate while it renders.
    pub fn set_rendering_offline(&mut self, offline: bool) {
        // SAFETY: a property write on the main thread, while the unit does not render.
        unsafe { self.inner.unit.setRenderingOffline(offline) };
    }

    /// Prepares the unit to render at `sample_rate`, up to `max_frames` at a time, on every enabled bus.
    ///
    /// Every bus is set to the rate and keeps its [channels](crate::Bus::channel_map). The unit renders 32-bit
    /// audio: no other width exists here.
    ///
    /// # Errors
    ///
    /// The plugin, still inactive, with an error of kind [`Refused`](crate::ErrorKind::Refused) when the unit
    /// does not take a bus's format or cannot allocate what it needs, or
    /// [`Malformed`](crate::ErrorKind::Malformed) when a unit has no way to render.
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
    /// Ends the activation: the [`Processor`] answers [`Gone`](crate::ErrorKind::Gone) from now on. It waits for
    /// a block the processor is rendering.
    #[must_use]
    pub fn deactivate(mut self) -> Plugin<Inactive> {
        self.inner.deactivate();
        Plugin::wrap(self.inner)
    }
}

impl<S: State> Plugin<S> {
    /// Reads a property of a version 2 unit (`AudioUnitGetProperty`), in the global scope, that this crate has no call
    /// for, such as one a unit's maker defines. `value` goes to the unit as it is, and has its answer after.
    ///
    /// # Errors
    ///
    /// - [`Unsupported`](crate::ErrorKind::Unsupported) for a version 3 unit, which has no such properties, and for a
    ///   unit in a process of its own, whose pointers would mean nothing here.
    /// - [`Refused`](crate::ErrorKind::Refused) with the unit's status, `InvalidProperty` for one it does not have.
    ///
    /// # Safety
    ///
    /// `T` is the type of the property's value, and what the unit reads from `value` is what the property asks for.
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

use std::fmt;
use std::marker::PhantomData;

use objc2::rc::Retained;
use objc2::{AllocAnyThread, msg_send};
use objc2_audio_toolbox::{AUAudioUnit, AUAudioUnitBus, AUAudioUnitBusArray};
use objc2_avf_audio::{AVAudioChannelLayout, AVAudioFormat};
use objc2_foundation::{NSError, NSString};
use tutti_buffers::{ChannelCount, ChannelMap};
use tutti_units::{SampleRate, Seconds};

use crate::channel_layout;
use crate::error::{Error, ErrorKind};
use crate::plugin::{Inactive, State};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Input,
    Output,
}

/// The inputs, or the outputs, of a [`Plugin`](crate::Plugin) (`AUAudioUnitBusArray`).
///
/// A *bus* is one input or output, such as a stereo pair. Many effects have one of each; some have
/// a second input, which controls the effect. The number of buses and their formats change only
/// while the plugin is [`Inactive`].
///
/// # Examples
///
/// Making the first output stereo and enabling every input:
///
/// ```no_run
/// use tutti_au::tutti_buffers::{ChannelCount, ChannelMap};
/// use tutti_au::Plugin;
///
/// fn set_up(plugin: &Plugin) -> Result<(), tutti_au::Error> {
///     if let Some(mut out) = plugin.output_buses().get(0) {
///         out.set_channel_map(&ChannelMap::default_for(ChannelCount::STEREO))?;
///         out.set_name(Some("Main"));
///     }
///     for mut input in plugin.input_buses().iter() {
///         input.set_enabled(true);
///     }
///     Ok(())
/// }
/// ```
pub struct Buses<'a, S: State = Inactive> {
    /// `None` when the unit answered nil, as one without inputs may.
    raw: Option<Retained<AUAudioUnitBusArray>>,
    _plugin: PhantomData<(&'a (), S, *const ())>,
}

impl<S: State> fmt::Debug for Buses<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<'a, S: State> Buses<'a, S> {
    pub(crate) fn new(unit: &'a AUAudioUnit, direction: Direction) -> Self {
        // SAFETY: a property read on the main thread: the caller borrows the `!Send` plugin. The unit's own code
        // answers, and may answer nil.
        let raw = unsafe {
            match direction {
                Direction::Input => msg_send![unit, inputBusses],
                Direction::Output => msg_send![unit, outputBusses],
            }
        };
        Self {
            raw,
            _plugin: PhantomData,
        }
    }

    /// Returns how many buses there are.
    #[must_use]
    pub fn len(&self) -> usize {
        // SAFETY: a property read on the main thread, as this type is `!Send`.
        self.raw.as_ref().map_or(0, |raw| unsafe { raw.count() })
    }

    /// Returns `true` if there is no bus.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the bus at `index`, or `None` past the last one.
    ///
    /// See [`Buses`] for an example.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<Bus<'a, S>> {
        let raw = self.raw.as_ref().filter(|_| index < self.len())?;
        Some(Bus {
            // SAFETY: `index` is below the count; read on the main thread.
            raw: unsafe { raw.objectAtIndexedSubscript(index) },
            _plugin: PhantomData,
        })
    }

    /// Returns the buses, in order.
    pub fn iter(&self) -> impl Iterator<Item = Bus<'a, S>> + '_ {
        (0..self.len()).filter_map(|index| self.get(index))
    }

    /// Returns `true` if the unit lets a host change how many buses there are.
    #[must_use]
    pub fn is_count_changeable(&self) -> bool {
        // SAFETY: as in `len`.
        self.raw
            .as_ref()
            .is_some_and(|raw| unsafe { raw.isCountChangeable() })
    }
}

impl Buses<'_, Inactive> {
    /// Changes how many buses there are.
    ///
    /// Ask [`is_count_changeable`](Self::is_count_changeable) first.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::Refused`] if the unit does not take the number, or
    /// answers that it has no list of buses.
    ///
    /// # Examples
    ///
    /// Giving a mixer eight inputs, if it lets us:
    ///
    /// ```no_run
    /// use tutti_au::Plugin;
    ///
    /// fn eight_inputs(plugin: &Plugin) -> Result<(), tutti_au::Error> {
    ///     let mut inputs = plugin.input_buses();
    ///     if inputs.is_count_changeable() {
    ///         inputs.set_count(8)?;
    ///         assert_eq!(inputs.len(), 8);
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn set_count(&mut self, count: usize) -> Result<(), Error> {
        let raw = self.raw.as_ref().ok_or(Error::new(
            ErrorKind::Refused,
            "change the number of buses: the unit gave no list of them",
        ))?;
        // SAFETY: on the main thread, with no render resources allocated.
        unsafe { raw.setBusCount_error(count) }
            .map_err(|error| Error::from_ns_error("change the number of buses", &error))
    }
}

/// One input or output of a [`Plugin`](crate::Plugin) (`AUAudioUnitBus`).
///
/// [`Buses`] has an example.
pub struct Bus<'a, S: State = Inactive> {
    raw: Retained<AUAudioUnitBus>,
    _plugin: PhantomData<(&'a (), S, *const ())>,
}

impl<S: State> fmt::Debug for Bus<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bus")
            .field("name", &self.name())
            .field("channel_map", &self.channel_map())
            .field("enabled", &self.is_enabled())
            .finish()
    }
}

impl<S: State> Bus<'_, S> {
    /// Returns the bus's name, if it has one.
    #[must_use]
    pub fn name(&self) -> Option<String> {
        // SAFETY: a property read on the main thread, as this type is `!Send`.
        unsafe { self.raw.name() }.map(|name: Retained<NSString>| name.to_string())
    }

    /// Names the bus, for the unit to show.
    ///
    /// See [`Buses`] for an example.
    pub fn set_name(&mut self, name: Option<&str>) {
        // SAFETY: a property write on the main thread.
        unsafe { self.raw.setName(name.map(NSString::from_str).as_deref()) };
    }

    /// Tells the unit how long the audio of this bus is on its way.
    ///
    /// For an input bus, that is how old the audio is when it arrives. For an output bus, it is how
    /// long until the audio is heard. Give zero when that is not known. Apple asks a host to set it
    /// on every bus it uses.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_au::tutti_units::Seconds;
    /// use tutti_au::Plugin;
    ///
    /// fn set_presentation_latencies(plugin: &Plugin) {
    ///     for mut out in plugin.output_buses().iter() {
    ///         out.set_context_presentation_latency(Seconds::new(0.01)); // heard 10 ms later
    ///     }
    /// }
    /// ```
    pub fn set_context_presentation_latency(&mut self, latency: Seconds) {
        // SAFETY: as above.
        unsafe { self.raw.setContextPresentationLatency(latency.get()) };
    }

    /// Returns the latency the bus was told of.
    #[must_use]
    pub fn context_presentation_latency(&self) -> Seconds {
        // SAFETY: as in `name`.
        Seconds::new(unsafe { self.raw.contextPresentationLatency() })
    }

    /// Returns `true` if the bus takes part in rendering.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        // SAFETY: as in `name`.
        unsafe { self.raw.isEnabled() }
    }

    /// Returns the rate the bus runs at, or `None` when the unit gives a number that is no rate.
    ///
    /// [`Plugin::activate`](crate::Plugin::activate) sets it.
    #[must_use]
    pub fn sample_rate(&self) -> Option<SampleRate> {
        // SAFETY: a property read.
        SampleRate::new(unsafe { self.format().sampleRate() })
    }

    /// Returns how many channels the bus has.
    #[must_use]
    pub fn channels(&self) -> ChannelCount {
        channel_count(&self.format())
    }

    /// Returns what each channel of the bus is: its speaker, for instance.
    ///
    /// A bus that says it in a way [`ChannelMap`] has no word for is
    /// [`Discrete`](ChannelMap::Discrete): numbered channels that feed no speaker. So is a bus that
    /// does not say, except that one or two channels are mono or stereo, as Apple's standard format
    /// defines them.
    #[must_use]
    pub fn channel_map(&self) -> ChannelMap {
        let format = self.format();
        // SAFETY: a property read; the layout lives as long as the object that owns it.
        let layout = unsafe { format.channelLayout() };
        let channels = channel_count(&format);
        match layout {
            Some(layout) => {
                // SAFETY: the pointer is the live object's own layout.
                unsafe { channel_layout::read(layout.layout().as_ptr()) }
                    .filter(|map| map.channels() == channels)
                    .unwrap_or(ChannelMap::Discrete(channels))
            }
            None if channels.count() <= 2 => ChannelMap::default_for(channels),
            None => ChannelMap::Discrete(channels),
        }
    }

    /// Returns the channel maps the unit lists for this bus.
    ///
    /// An empty list says nothing: the unit may still take a map, or refuse one.
    #[must_use]
    pub fn supported_channel_maps(&self) -> Vec<ChannelMap> {
        // SAFETY: as in `name`.
        let tags = unsafe { self.raw.supportedChannelLayoutTags() };
        tags.iter()
            .flat_map(|tags| tags.iter())
            .filter_map(|tag| channel_layout::from_tag(tag.as_u32()))
            .collect()
    }

    fn format(&self) -> Retained<AVAudioFormat> {
        // SAFETY: `-[AUAudioUnitBus format]` takes nothing and gives an `AVAudioFormat`, never null. The toolbox
        // crate leaves the method out because its type is of another framework.
        unsafe { msg_send![&*self.raw, format] }
    }

    fn set_format(&self, format: &AVAudioFormat) -> Result<(), Error> {
        // SAFETY: `-[AUAudioUnitBus setFormat:error:]` takes a format and gives a `BOOL` with an error out; the
        // unit has no render resources allocated, as every caller holds an inactive plugin.
        let set: Result<(), Retained<NSError>> =
            unsafe { msg_send![&*self.raw, setFormat: format, error: _] };
        set.map_err(|error| Error::from_ns_error("set a bus's format", &error))
    }
}

impl Bus<'_, Inactive> {
    /// Sets the bus's channels.
    ///
    /// # Errors
    ///
    /// Returns an error of kind:
    ///
    /// - [`ErrorKind::Refused`] if the unit does not take them on this bus.
    /// - [`ErrorKind::InvalidInput`] for a map Apple has no layout for.
    ///
    /// See [`Buses`] for an example.
    pub fn set_channel_map(&mut self, map: &ChannelMap) -> Result<(), Error> {
        // SAFETY: a property read.
        let rate = unsafe { self.format().sampleRate() };
        let format = new_format(rate, map)?;
        self.set_format(&format)
    }

    /// Sets whether the bus takes part in rendering.
    ///
    /// Apple asks a host to enable an input bus before using it; a unit prepares nothing for one
    /// that is not.
    ///
    /// See [`Buses`] for an example.
    pub fn set_enabled(&mut self, enabled: bool) {
        // SAFETY: a property write on the main thread, with no render resources allocated.
        unsafe { self.raw.setEnabled(enabled) };
    }
}

/// Sets the rate of a bus, with the channels it has.
pub(crate) fn set_rate(bus: &Bus<'_, Inactive>, rate: SampleRate) -> Result<(), Error> {
    let format = bus.format();
    // SAFETY: property reads.
    let (same_rate, standard, layout) = unsafe {
        (
            format.sampleRate() == rate.get(),
            format.isStandard(),
            format.channelLayout(),
        )
    };
    if same_rate && standard {
        return Ok(());
    }
    let channels = channel_count(&format);
    // The layout object goes back as it came, so that one `ChannelMap` has no word for is kept.
    let format = match layout {
        Some(layout) => standard_format(rate.get(), &layout),
        None => new_format(rate.get(), &bus.channel_map())?,
    };
    if channel_count(&format) != channels {
        return Err(Error::new(
            ErrorKind::Malformed,
            "set a bus's format: the layout of the bus has another number of channels than the bus",
        ));
    }
    bus.set_format(&format)
}

fn channel_count(format: &AVAudioFormat) -> ChannelCount {
    // SAFETY: a property read.
    let channels = unsafe { format.channelCount() };
    ChannelCount::clamped(channels as usize)
}

fn new_format(rate: f64, map: &ChannelMap) -> Result<Retained<AVAudioFormat>, Error> {
    let layout = channel_layout::new(map).ok_or(Error::new(
        ErrorKind::InvalidInput,
        "set a bus's format: Apple has no layout for the channel map",
    ))?;
    Ok(standard_format(rate, &layout))
}

/// 32-bit float, one plane per channel: the format every unit renders in.
fn standard_format(rate: f64, layout: &AVAudioChannelLayout) -> Retained<AVAudioFormat> {
    // SAFETY: an initialiser with a live layout.
    unsafe {
        AVAudioFormat::initStandardFormatWithSampleRate_channelLayout(
            AVAudioFormat::alloc(),
            rate,
            layout,
        )
    }
}

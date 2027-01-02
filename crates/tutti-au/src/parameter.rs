use std::cell::Cell;
use std::fmt;
use std::ptr;
use std::rc::Rc;

use bitflags::bitflags;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2_audio_toolbox::{
    AUParameter, AUParameterGroup, AUParameterNode, AUParameterObserverToken,
    AudioUnitParameterUnit as Unit,
};
use objc2_foundation::{NSArray, NSString};

use crate::events::ParameterAddress;
use crate::shared_unit::SharedUnit;
use crate::v2::V2;

bitflags! {
    /// What a parameter allows, and how to show it (`AudioUnitParameterOptions`).
    ///
    /// # Examples
    ///
    /// A control that can be read and set, and that takes ramps:
    ///
    /// ```
    /// use tutti_au::ParameterFlags;
    ///
    /// let flags = ParameterFlags::READABLE | ParameterFlags::WRITABLE | ParameterFlags::CAN_RAMP;
    /// assert!(flags.contains(ParameterFlags::CAN_RAMP));
    /// assert!(!flags.contains(ParameterFlags::METER_READ_ONLY));
    /// ```
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ParameterFlags: u32 {
        /// It is left out of presets.
        const OMIT_FROM_PRESETS = 1 << 13;
        /// Its values are worth plotting over time.
        const PLOT_HISTORY = 1 << 14;
        /// It is a meter: the unit sets it, for display.
        const METER_READ_ONLY = 1 << 15;
        /// The unit writes its values as text: see [`Parameter::value_to_text`].
        const VALUES_HAVE_STRINGS = 1 << 21;
        /// It is best shown at a high resolution.
        const HIGH_RESOLUTION = 1 << 23;
        /// Changing it while audio renders may be heard, as a gap or a click.
        const NON_REAL_TIME = 1 << 24;
        /// It takes a [ramp](crate::ParameterEvent::ramp).
        const CAN_RAMP = 1 << 25;
        /// It is for expert users.
        const EXPERT_MODE = 1 << 26;
        /// Setting it changes other parameters, anywhere in the unit.
        const GLOBAL_META = 1 << 28;
        /// Setting it changes other parameters of its element.
        const ELEMENT_META = 1 << 29;
        /// Its value can be read.
        const READABLE = 1 << 30;
        /// Its value can be set.
        const WRITABLE = 1 << 31;
        /// A bit this crate has no name for.
        const _ = !0;
    }
}

/// How a knob or slider for a parameter is best spaced. It changes no value.
///
/// [`ParameterFlags::display_scale`] reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum DisplayScale {
    /// The values are evenly spaced.
    #[default]
    Linear,
    /// Square root.
    SquareRoot,
    /// Squared.
    Squared,
    /// Cubed.
    Cubed,
    /// Cube root.
    CubeRoot,
    /// Exponential.
    Exponential,
    /// Logarithmic.
    Logarithmic,
}

impl ParameterFlags {
    /// Returns the scale the flags name.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_au::{DisplayScale, ParameterFlags};
    ///
    /// assert_eq!(ParameterFlags::empty().display_scale(), DisplayScale::Linear);
    /// // Apple's flag for a logarithmic display is bit 22.
    /// let logarithmic = ParameterFlags::from_bits_retain(1 << 22);
    /// assert_eq!(logarithmic.display_scale(), DisplayScale::Logarithmic);
    /// ```
    #[must_use]
    pub const fn display_scale(self) -> DisplayScale {
        const LOGARITHMIC: u32 = 1 << 22;
        if self.bits() & LOGARITHMIC != 0 {
            return DisplayScale::Logarithmic;
        }
        match (self.bits() >> 16) & 7 {
            1 => DisplayScale::SquareRoot,
            2 => DisplayScale::Squared,
            3 => DisplayScale::Cubed,
            4 => DisplayScale::CubeRoot,
            5 => DisplayScale::Exponential,
            _ => DisplayScale::Linear,
        }
    }
}

macro_rules! parameter_units {
    ($($(#[$doc:meta])* $name:ident = $apple:ident,)*) => {
        /// What a parameter's values measure, such as hertz or decibels (`AudioUnitParameterUnit`).
        ///
        /// The parameter's own range says how far the values go: the unit does not fix it.
        ///
        /// # Examples
        ///
        /// Choosing how to draw a control:
        ///
        /// ```
        /// use tutti_au::ParameterUnit;
        ///
        /// fn is_switch(unit: ParameterUnit) -> bool {
        ///     unit == ParameterUnit::Boolean
        /// }
        /// assert!(is_switch(ParameterUnit::Boolean));
        /// assert!(!is_switch(ParameterUnit::Decibels));
        /// ```
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        #[non_exhaustive]
        pub enum ParameterUnit {
            $($(#[$doc])* $name,)*
            /// A unit this crate has no name for, by Apple's number.
            Unknown(u32),
        }

        impl From<Unit> for ParameterUnit {
            fn from(unit: Unit) -> Self {
                match unit {
                    $(Unit::$apple => Self::$name,)*
                    Unit(other) => Self::Unknown(other),
                }
            }
        }
    };
}

parameter_units! {
    /// No unit; usually 0 to 1.
    Generic = Generic,
    /// One of a list, by a whole number.
    Indexed = Indexed,
    /// Off at 0, on at any other value.
    Boolean = Boolean,
    /// Percent; usually 0 to 100 or -50 to 50.
    Percent = Percent,
    /// Seconds.
    Seconds = Seconds,
    /// Sample frames.
    SampleFrames = SampleFrames,
    /// A phase, from -180 to 180 degrees.
    Phase = Phase,
    /// A factor of speed: 2 is twice as fast.
    Rate = Rate,
    /// Hertz.
    Hertz = Hertz,
    /// Cents, relative.
    Cents = Cents,
    /// Semitones, relative.
    RelativeSemitones = RelativeSemiTones,
    /// A pitch as a MIDI note number.
    MidiNoteNumber = MIDINoteNumber,
    /// A MIDI controller's value, from 0 to 127.
    MidiController = MIDIController,
    /// Decibels, relative.
    Decibels = Decibels,
    /// A linear gain.
    LinearGain = LinearGain,
    /// Degrees, from -180 to 180.
    Degrees = Degrees,
    /// A crossfade from 0 to 100, whose sides have the gains `sqrt(x)` and `sqrt(1 - x)`.
    EqualPowerCrossfade = EqualPowerCrossfade,
    /// A fader position from 0 to 1, whose gain is its cube.
    MixerFaderCurve1 = MixerFaderCurve1,
    /// Left to right.
    Pan = Pan,
    /// Metres.
    Meters = Meters,
    /// A pitch in cents: 6900 is 440 Hz.
    AbsoluteCents = AbsoluteCents,
    /// Octaves, relative.
    Octaves = Octaves,
    /// Beats per minute.
    Bpm = BPM,
    /// Beats, at the current tempo.
    Beats = Beats,
    /// Milliseconds.
    Milliseconds = Milliseconds,
    /// A ratio, as of a compressor.
    Ratio = Ratio,
    /// A unit of the plugin's own: see [`Parameter::unit_name`].
    Custom = CustomUnit,
    /// A MIDI 2.0 controller's value, of 32 bits.
    Midi2Controller = MIDI2Controller,
}

/// One setting of a plugin, such as the mix of a delay (`AUParameter`), used from the main thread.
///
/// [`Plugin::parameters`](crate::Plugin::parameters) lists them. During playback, send
/// [`ParameterEvent`](crate::ParameterEvent)s to the processor instead of setting the value here;
/// each is sent for a frame of a block, though a unit may apply it at the block's start.
///
/// Apple's interface states no default value; the value a new plugin starts with stands for it. A
/// parameter keeps the unit alive, also after its plugin is dropped.
///
/// # Examples
///
/// Finding a parameter by its key path, and turning it all the way up:
///
/// ```no_run
/// use tutti_au::Plugin;
///
/// fn full(plugin: &Plugin) {
///     for parameter in plugin.parameters() {
///         println!("{} = {}", parameter.name(), parameter.value());
///         if parameter.key_path() == "global.0" {
///             parameter.set_value(parameter.max_value());
///         }
///     }
/// }
/// ```
///
/// Showing a value as the unit writes it, and reading what the user typed:
///
/// ```no_run
/// use tutti_au::Parameter;
///
/// fn typed(parameter: &Parameter, input: &str) {
///     let value = parameter.text_to_value(input);
///     parameter.set_value(value);
///     let shown = parameter
///         .value_to_text(value)
///         .unwrap_or_else(|| value.to_string());
///     println!("{}: {shown}", parameter.short_name(8));
/// }
/// ```
///
/// # When the unit changes its parameters
///
/// A unit may put new parameters in place of those listed, and sends
/// [`Notices::PARAMETERS`](crate::Notices::PARAMETERS) then. What describes a `Parameter`, such as
/// its name and its range, stays as it was when it was listed. Its [value](Self::value) and the
/// texts of its values are those of the parameter the unit has at this address now. When the unit
/// has none there any more, setting the value may do nothing.
#[derive(Clone)]
pub struct Parameter {
    parameter: Retained<AUParameter>,
    /// The system makes the path from the tree each time it is asked, so it is read while the tree
    /// lives.
    key_path: String,
    groups: Vec<String>,
    /// The plugin's own observer, which is not told of what the host sets.
    observer: Rc<Cell<AUParameterObserverToken>>,
    /// The code behind the parameter is the unit's, which the parameter does not keep alive itself.
    unit: SharedUnit,
}

impl fmt::Debug for Parameter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Parameter")
            .field("key_path", &self.key_path)
            .field("name", &self.name())
            .field("address", &self.address())
            .finish_non_exhaustive()
    }
}

// SAFETY, for every block below: a property read or a method call on the main thread, as `Parameter` is `!Send`.
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "the comment above is the reason of each"
)]
impl Parameter {
    /// Adds the parameters under `nodes` to `list`, in the order of the tree, each with the names
    /// of its groups.
    pub(crate) fn collect(
        unit: &SharedUnit,
        nodes: &NSArray<AUParameterNode>,
        observer: &Rc<Cell<AUParameterObserverToken>>,
        groups: &mut Vec<String>,
        list: &mut Vec<Self>,
    ) {
        for node in nodes {
            match node.downcast::<AUParameter>() {
                Ok(parameter) => list.push(Self {
                    key_path: unsafe { parameter.keyPath() }.to_string(),
                    parameter,
                    groups: groups.clone(),
                    observer: Rc::clone(observer),
                    unit: unit.clone(),
                }),
                Err(node) => {
                    if let Ok(group) = node.downcast::<AUParameterGroup>() {
                        groups.push(unsafe { group.displayName() }.to_string());
                        let children = unsafe { group.children() };
                        Self::collect(unit, &children, observer, groups, list);
                        groups.pop();
                    }
                }
            }
        }
    }

    /// Calls `use_it` with the parameter at this address in the tree the unit has now, or with the
    /// one listed when the unit has none there. A unit may replace its tree at any time, and a
    /// parameter reaches the unit only while its tree lives, so the tree is kept for the call.
    fn with_current<R>(&self, use_it: impl FnOnce(&AUParameter) -> R) -> R {
        let tree = unsafe { self.unit.parameterTree() };
        let now = tree
            .as_ref()
            .and_then(|tree| unsafe { tree.parameterWithAddress(self.parameter.address()) });
        use_it(now.as_ref().unwrap_or(&self.parameter))
    }

    /// Returns the parameter's lasting name. Save this in a project, and not the address.
    ///
    /// It is the identifiers of its groups and its own, joined with dots. For a version 2 unit the
    /// system makes it from the scope, the element and the parameter's number, as `global.11`.
    ///
    /// See [`Parameter`] for an example.
    #[must_use]
    pub fn key_path(&self) -> &str {
        &self.key_path
    }

    /// Returns the address a [`ParameterEvent`](crate::ParameterEvent) names it by.
    #[must_use]
    pub fn address(&self) -> ParameterAddress {
        ParameterAddress::new(unsafe { self.parameter.address() })
    }

    /// Returns the name to show.
    #[must_use]
    pub fn name(&self) -> String {
        unsafe { self.parameter.displayName() }.to_string()
    }

    /// Returns the name, made shorter if the unit knows how.
    ///
    /// It may still be longer than `max_len` characters.
    ///
    /// See [`Parameter`] for an example.
    #[must_use]
    pub fn short_name(&self, max_len: usize) -> String {
        let max_len = isize::try_from(max_len).unwrap_or(isize::MAX);
        // The unit's own code answers, and may answer nil.
        let short: Option<Retained<NSString>> =
            unsafe { msg_send![&*self.parameter, displayNameWithLength: max_len] };
        short.map_or_else(|| self.name(), |name| name.to_string())
    }

    /// Returns the names of the groups it is in, the outermost first.
    #[must_use]
    pub fn groups(&self) -> &[String] {
        &self.groups
    }

    /// Returns the lowest value.
    #[must_use]
    pub fn min_value(&self) -> f32 {
        unsafe { self.parameter.minValue() }
    }

    /// Returns the highest value.
    #[must_use]
    pub fn max_value(&self) -> f32 {
        unsafe { self.parameter.maxValue() }
    }

    /// Returns what the values measure.
    #[must_use]
    pub fn unit(&self) -> ParameterUnit {
        unsafe { self.parameter.unit() }.into()
    }

    /// Returns the name of the unit of measure to show, when it has one.
    #[must_use]
    pub fn unit_name(&self) -> Option<String> {
        unsafe { self.parameter.unitName() }.map(|name| name.to_string())
    }

    /// Returns what it allows and how to show it.
    #[must_use]
    pub fn flags(&self) -> ParameterFlags {
        ParameterFlags::from_bits_retain(unsafe { self.parameter.flags() }.0)
    }

    /// Returns the names of the values of an [`Indexed`](ParameterUnit::Indexed) parameter.
    ///
    /// They are listed from the lowest value up. The list is empty when the values have no names.
    #[must_use]
    pub fn value_strings(&self) -> Vec<String> {
        unsafe { self.parameter.valueStrings() }
            .map(|strings| strings.iter().map(|string| string.to_string()).collect())
            .unwrap_or_default()
    }

    /// Returns the parameters whose values change with this one's.
    #[must_use]
    pub fn dependent_parameters(&self) -> Vec<ParameterAddress> {
        unsafe { self.parameter.dependentParameters() }
            .map(|addresses| {
                addresses
                    .iter()
                    .map(|a| ParameterAddress::new(a.as_u64()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns the current value.
    ///
    /// For a unit in another process this is the system's copy of the value. With Apple's low-pass
    /// on macOS 26 it followed a change that a [`ParameterEvent`](crate::ParameterEvent) made in a
    /// block, and with its delay it could give the value from before for a moment after the block
    /// (under a millisecond). With its delay and low-pass it gave a restored state's values at
    /// once. Apple states none of this.
    #[must_use]
    pub fn value(&self) -> f32 {
        let value = V2::new(&self.unit).and_then(|unit| unit.value(self.address()));
        value.unwrap_or_else(|| self.with_current(|parameter| unsafe { parameter.value() }))
    }

    /// Changes the value, at no particular frame of a block.
    ///
    /// The change is not among the plugin's [edits](crate::Plugin::take_edits), which are the
    /// unit's own. The unit does not say whether it took it; read [`value`](Self::value) to know.
    ///
    /// See [`Parameter`] for an example.
    pub fn set_value(&self, value: f32) {
        self.with_current(|parameter| unsafe {
            parameter.setValue_originator(value, self.observer.get());
        });
    }

    /// Returns the text the unit shows for `value`, when it has one.
    ///
    /// A version 2 unit has one only for a parameter with
    /// [`VALUES_HAVE_STRINGS`](ParameterFlags::VALUES_HAVE_STRINGS).
    ///
    /// See [`Parameter`] for an example.
    #[must_use]
    pub fn value_to_text(&self, value: f32) -> Option<String> {
        // The header and the toolbox crate have it never nil, but it is nil for a parameter without texts.
        let text: Option<Retained<NSString>> = self.with_current(|parameter| unsafe {
            msg_send![parameter, stringFromValue: ptr::from_ref(&value)]
        });
        text.map(|text| text.to_string())
    }

    /// Returns the value the unit reads from `text`.
    ///
    /// Apple's interface has no way for the unit to say that the text is not a value: it answers
    /// with a number of its choice.
    ///
    /// See [`Parameter`] for an example.
    #[must_use]
    pub fn text_to_value(&self, text: &str) -> f32 {
        let text = NSString::from_str(text);
        self.with_current(|parameter| unsafe { parameter.valueFromString(&text) })
    }
}

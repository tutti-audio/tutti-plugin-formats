use std::fmt;
use std::ptr::{self, NonNull};

use bitflags::bitflags;
use objc2_audio_toolbox::{
    AudioComponent, AudioComponentCopyName, AudioComponentDescription, AudioComponentFindNext,
    AudioComponentGetDescription, AudioComponentGetVersion,
};
use objc2_core_foundation::{CFRetained, CFString};

use crate::four_cc::FourCc;

/// The types of unit Apple defines (`kAudioUnitType_*`).
pub mod component_type {
    use crate::four_cc::FourCc;

    /// An audio effect.
    pub const EFFECT: FourCc = FourCc::new(*b"aufx");
    /// An audio effect that also takes MIDI.
    pub const MUSIC_EFFECT: FourCc = FourCc::new(*b"aumf");
    /// An instrument.
    pub const MUSIC_DEVICE: FourCc = FourCc::new(*b"aumu");
    /// A source of audio that takes no MIDI.
    pub const GENERATOR: FourCc = FourCc::new(*b"augn");
    /// A processor of MIDI, with no audio of its own.
    pub const MIDI_PROCESSOR: FourCc = FourCc::new(*b"aumi");
    /// A mixer.
    pub const MIXER: FourCc = FourCc::new(*b"aumx");
    /// A panner.
    pub const PANNER: FourCc = FourCc::new(*b"aupn");
    /// A converter of rate, time or pitch. One that takes another number of frames than it gives does not render
    /// here, as a block has one length for both.
    pub const FORMAT_CONVERTER: FourCc = FourCc::new(*b"aufc");
    /// An effect that only runs offline.
    pub const OFFLINE_EFFECT: FourCc = FourCc::new(*b"auol");
    /// An audio device, not a plugin.
    pub const OUTPUT: FourCc = FourCc::new(*b"auou");
}

/// What identifies a unit: the three codes of an `AudioComponentDescription`.
///
/// `Display` writes the codes in Apple's usual order, as `auval` takes them.
///
/// ```
/// use tutti_au::{ComponentId, FourCc, component_type};
///
/// let delay = ComponentId {
///     kind: component_type::EFFECT,
///     subtype: FourCc::new(*b"dely"),
///     manufacturer: FourCc::new(*b"appl"),
/// };
/// assert_eq!(delay.to_string(), "aufx dely appl");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ComponentId {
    /// What sort of unit it is: one of [`component_type`].
    pub kind: FourCc,
    /// Which unit of that sort and manufacturer it is.
    pub subtype: FourCc,
    /// Who made it, by the code registered with Apple.
    pub manufacturer: FourCc,
}

impl fmt::Display for ComponentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}", self.kind, self.subtype, self.manufacturer)
    }
}

bitflags! {
    /// What the system says of a unit (`AudioComponentFlags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ComponentFlags: u32 {
        /// A search finds the unit only when it asks for exactly this one.
        const UNSEARCHABLE = 1;
        /// The unit can run in a sandboxed process.
        const SANDBOX_SAFE = 2;
        /// The unit is of version 3.
        const IS_V3_AUDIO_UNIT = 4;
        /// The unit cannot be instantiated in one blocking call. [`Component::instantiate`] never blocks, so it
        /// works for every unit.
        const REQUIRES_ASYNC_INSTANTIATION = 8;
        /// A version 3 unit that can also be loaded into the host's process.
        const CAN_LOAD_IN_PROCESS = 16;
        const _ = !0;
    }
}

/// A unit's version (`0xMMMMmmDD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ComponentVersion {
    /// The major version.
    pub major: u16,
    /// The minor version.
    pub minor: u8,
    /// The bug-fix version.
    pub bug_fix: u8,
}

impl From<u32> for ComponentVersion {
    fn from(version: u32) -> Self {
        let [high, low, minor, bug_fix] = version.to_be_bytes();
        Self {
            major: u16::from_be_bytes([high, low]),
            minor,
            bug_fix,
        }
    }
}

impl fmt::Display for ComponentVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.bug_fix)
    }
}

/// A unit in the system's registry (`AudioComponent`), from which plugins are [made](Self::instantiate).
///
/// The registry lists the units installed for this user, those of installed apps' extensions, and those this
/// process registered itself. Reading it opens no plugin.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Component {
    raw: NonNull<objc2_audio_toolbox::OpaqueAudioComponent>,
    id: ComponentId,
    flags: ComponentFlags,
}

// SAFETY: a component is an entry of the process-wide registry. It is never freed, and the registry's calls may
// be made on any thread.
unsafe impl Send for Component {}

// SAFETY: as above.
unsafe impl Sync for Component {}

impl fmt::Debug for Component {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Component")
            .field("id", &self.id)
            .field("flags", &self.flags)
            .finish()
    }
}

impl Component {
    /// Every unit of the registry that a search may find, in the registry's order.
    ///
    /// ```
    /// use tutti_au::{Component, component_type};
    ///
    /// for effect in Component::all().filter(|c| c.id().kind == component_type::EFFECT) {
    ///     println!("{} ({})", effect.name().unwrap_or_default(), effect.id());
    /// }
    /// ```
    pub fn all() -> impl Iterator<Item = Component> {
        let every = ComponentId {
            kind: FourCc::from(0),
            subtype: FourCc::from(0),
            manufacturer: FourCc::from(0),
        };
        let mut last: AudioComponent = ptr::null_mut();
        std::iter::from_fn(move || {
            loop {
                last = find_next(last, every);
                // A unit whose description cannot be read has no identity to list it by.
                match Self::from_raw(NonNull::new(last)?) {
                    Some(component) => return Some(component),
                    None => continue,
                }
            }
        })
    }

    /// The unit with this identity, or `None` when the registry has none.
    #[must_use]
    pub fn find(id: ComponentId) -> Option<Component> {
        // A zero code matches any unit, so it is no identity.
        if [id.kind, id.subtype, id.manufacturer].contains(&FourCc::from(0)) {
            return None;
        }
        Self::from_raw(NonNull::new(find_next(ptr::null_mut(), id))?)
    }

    fn from_raw(raw: NonNull<objc2_audio_toolbox::OpaqueAudioComponent>) -> Option<Self> {
        let mut description = empty_description();
        // SAFETY: a component of the registry, and a place for its description.
        let status =
            unsafe { AudioComponentGetDescription(raw.as_ptr(), NonNull::from(&mut description)) };
        (status == 0).then(|| Self {
            raw,
            id: ComponentId {
                kind: FourCc::from(description.componentType),
                subtype: FourCc::from(description.componentSubType),
                manufacturer: FourCc::from(description.componentManufacturer),
            },
            flags: ComponentFlags::from_bits_retain(description.componentFlags),
        })
    }

    /// What identifies the unit.
    #[must_use]
    pub fn id(&self) -> ComponentId {
        self.id
    }

    /// What the system says of the unit.
    #[must_use]
    pub fn flags(&self) -> ComponentFlags {
        self.flags
    }

    /// The unit's name, without its manufacturer; `None` when the system gives none.
    #[must_use]
    pub fn name(&self) -> Option<String> {
        self.full_name().map(|full| split(&full).1.to_owned())
    }

    /// The name of who made the unit; `None` when the system gives none.
    #[must_use]
    pub fn manufacturer_name(&self) -> Option<String> {
        let full = self.full_name()?;
        split(&full).0.map(str::to_owned)
    }

    /// The name the unit is registered under, by convention `"Manufacturer: Name"`.
    fn full_name(&self) -> Option<String> {
        let mut name: *const CFString = ptr::null();
        // SAFETY: a component of the registry, and a place for the name.
        let status = unsafe { AudioComponentCopyName(self.raw.as_ptr(), NonNull::from(&mut name)) };
        let name = NonNull::new(name.cast_mut()).filter(|_| status == 0)?;
        // SAFETY: a "Copy" function gives a string its caller owns.
        Some(unsafe { CFRetained::from_raw(name) }.to_string())
    }

    /// The unit's version; `None` when the system gives none.
    #[must_use]
    pub fn version(&self) -> Option<ComponentVersion> {
        let mut version = 0u32;
        // SAFETY: a component of the registry, and a place for the version.
        let status =
            unsafe { AudioComponentGetVersion(self.raw.as_ptr(), NonNull::from(&mut version)) };
        (status == 0).then(|| version.into())
    }

    /// The description that instantiates exactly this unit.
    pub(crate) fn description(&self) -> AudioComponentDescription {
        AudioComponentDescription {
            componentFlags: self.flags.bits(),
            ..describe(self.id)
        }
    }
}

/// The manufacturer and the name in a unit's full name. One that does not follow the convention is all name.
fn split(full: &str) -> (Option<&str>, &str) {
    match full.split_once(':') {
        Some((manufacturer, name))
            if !manufacturer.trim().is_empty() && !name.trim().is_empty() =>
        {
            (Some(manufacturer.trim()), name.trim())
        }
        _ => (None, full.trim()),
    }
}

fn empty_description() -> AudioComponentDescription {
    AudioComponentDescription {
        componentType: 0,
        componentSubType: 0,
        componentManufacturer: 0,
        componentFlags: 0,
        componentFlagsMask: 0,
    }
}

fn describe(id: ComponentId) -> AudioComponentDescription {
    AudioComponentDescription {
        componentType: id.kind.get(),
        componentSubType: id.subtype.get(),
        componentManufacturer: id.manufacturer.get(),
        ..empty_description()
    }
}

/// The unit after `last` that matches `id`, where a zero code matches any.
fn find_next(last: AudioComponent, id: ComponentId) -> AudioComponent {
    let mut description = describe(id);
    // SAFETY: `last` is null or the registry's own answer, and the description lives for the call.
    unsafe { AudioComponentFindNext(last, NonNull::from(&mut description)) }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn a_full_name_is_a_manufacturer_and_a_name() {
        for (full, manufacturer, name) in [
            ("Apple: AUDelay", Some("Apple"), "AUDelay"),
            ("Acme:Verb", Some("Acme"), "Verb"),
            ("A: B: C", Some("A"), "B: C"),
            ("AUDelay", None, "AUDelay"),
            (": AUDelay", None, ": AUDelay"),
            ("Apple:", None, "Apple:"),
            ("", None, ""),
        ] {
            assert_eq!(split(full), (manufacturer, name), "{full:?}");
        }
    }
}

use objc2::rc::Retained;
use objc2::{AllocAnyThread, msg_send};
use objc2_audio_toolbox::AUAudioUnitPreset;
use objc2_foundation::NSString;

/// A named set of settings of a unit (`AUAudioUnitPreset`).
///
/// Some come with the unit, from its developer. Others the user saved.
///
/// # Examples
///
/// ```
/// use tutti_au::Preset;
///
/// let mine = Preset::user("Slapback");
/// assert!(mine.is_user());
///
/// let factory = Preset { number: 0, name: "Default".into() };
/// assert!(!factory.is_user());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Preset {
    /// Its number: zero or more for the developer's presets, negative for the user's.
    pub number: isize,
    /// Its name.
    pub name: String,
}

impl Preset {
    /// Creates a user's preset, to be [saved](crate::Plugin::save_user_preset) under `name`.
    ///
    /// See [`Preset`] for an example.
    #[must_use]
    pub fn user(name: impl Into<String>) -> Self {
        Self {
            number: -1,
            name: name.into(),
        }
    }

    /// Returns `true` if the preset is the user's.
    #[must_use]
    pub const fn is_user(&self) -> bool {
        self.number < 0
    }

    pub(crate) fn from_apple(preset: &AUAudioUnitPreset) -> Self {
        // SAFETY: property reads on the main thread. A unit that gave its preset no name left it nil.
        let (number, name): (_, Option<Retained<NSString>>) =
            unsafe { (preset.number(), msg_send![preset, name]) };
        Self {
            number,
            name: name.map(|name| name.to_string()).unwrap_or_default(),
        }
    }

    pub(crate) fn to_apple(&self) -> Retained<AUAudioUnitPreset> {
        // SAFETY: a plain object, and writes of its two properties.
        unsafe {
            let preset: Retained<AUAudioUnitPreset> = msg_send![AUAudioUnitPreset::alloc(), init];
            preset.setNumber(self.number);
            preset.setName(&NSString::from_str(&self.name));
            preset
        }
    }
}

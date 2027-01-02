//! A plugin's parameters, state and presets.

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_audio_toolbox::AUAudioUnitPreset;
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSNumber, NSPropertyListFormat, NSPropertyListMutabilityOptions,
    NSPropertyListSerialization, NSString,
};

use crate::component::ComponentId;
use crate::error::{Error, ErrorKind};
use crate::events::ParameterAddress;
use crate::four_cc::FourCc;
use crate::parameter::Parameter;
use crate::plugin::{Plugin, State};
use crate::preset::Preset;
use crate::v2::V2;

type Dictionary = NSDictionary<NSString, AnyObject>;

impl<S: State> Plugin<S> {
    /// Returns the parameters, in the order of the unit's tree.
    ///
    /// See [`Parameter`] for an example.
    #[must_use]
    pub fn parameters(&self) -> Vec<Parameter> {
        let mut list = Vec::new();
        let observation = self.observation();
        if let Some(tree) = observation.follow_tree() {
            let observer = observation.token();
            // SAFETY: a property read on the main thread, as `Plugin` is `!Send`.
            let children = unsafe { tree.children() };
            Parameter::collect(self.unit(), &children, observer, &mut Vec::new(), &mut list);
        }
        list
    }

    /// Returns up to `count` parameters that say most about the plugin, the most important first.
    ///
    /// Use them for a control surface with only a few knobs.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_au::Plugin;
    ///
    /// fn eight_knobs(plugin: &Plugin) {
    ///     for address in plugin.parameters_for_overview(8) {
    ///         println!("{address}");
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn parameters_for_overview(&self, count: usize) -> Vec<ParameterAddress> {
        let count = isize::try_from(count).unwrap_or(isize::MAX);
        // SAFETY: as in `parameters`. The unit's own code answers, and may answer nil.
        let addresses: Option<Retained<NSArray<NSNumber>>> =
            unsafe { msg_send![&***self.unit(), parametersForOverviewWithCount: count] };
        addresses
            .iter()
            .flat_map(|list| list.iter())
            .map(|address| ParameterAddress::new(address.as_u64()))
            .collect()
    }

    /// Returns the state to save in a project (`fullStateForDocument`), as a binary property list.
    ///
    /// The *state* is all of the plugin's settings. A *property list* is Apple's format for
    /// structured data.
    ///
    /// # Examples
    ///
    /// Saving a plugin's settings and putting them back:
    ///
    /// ```no_run
    /// use tutti_au::Plugin;
    ///
    /// fn round_trip(plugin: &mut Plugin) -> Result<(), tutti_au::Error> {
    ///     let saved: Vec<u8> = plugin.full_state_for_document()?;
    ///     // ... write `saved` into your project file, and read it back ...
    ///     plugin.set_full_state_for_document(&saved)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::Malformed`] if the unit gives no state, or one that is
    /// no property list.
    pub fn full_state_for_document(&self) -> Result<Vec<u8>, Error> {
        // SAFETY: as in `parameters`.
        autoreleasepool(|_| to_bytes(unsafe { self.unit().fullStateForDocument() }))
    }

    /// Restores a state that [`full_state_for_document`](Self::full_state_for_document) returned.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`] when the bytes are no property list of a dictionary; the unit
    ///   is not asked.
    /// - [`ErrorKind::Refused`] with the status of a version 2 unit in this process that did not
    ///   take the state. A version 3 unit, and one in another process, has no way to say so.
    ///
    /// See [`full_state_for_document`](Self::full_state_for_document) for an example.
    pub fn set_full_state_for_document(&mut self, state: &[u8]) -> Result<(), Error> {
        autoreleasepool(|_| {
            let state = from_bytes(state)?;
            self.mark_used();
            match V2::new(self.unit()) {
                Some(v2) => v2.set_state(&state, true),
                None => {
                    // SAFETY: a property write on the main thread, of a dictionary the unit checks itself.
                    unsafe { self.unit().setFullStateForDocument(Some(&state)) };
                    Ok(())
                }
            }
        })
    }

    /// Returns the state to save as a preset (`fullState`), as a binary property list.
    ///
    /// It is what an `.aupreset` file contains.
    ///
    /// # Errors
    ///
    /// The same as [`full_state_for_document`](Self::full_state_for_document).
    ///
    /// # Examples
    ///
    /// Writing an `.aupreset` file and loading it again:
    ///
    /// ```no_run
    /// use tutti_au::Plugin;
    ///
    /// fn preset_file(plugin: &mut Plugin) -> Result<(), Box<dyn std::error::Error>> {
    ///     std::fs::write("mine.aupreset", plugin.full_state()?)?;
    ///     plugin.set_full_state(&std::fs::read("mine.aupreset")?)?;
    ///     Ok(())
    /// }
    /// ```
    pub fn full_state(&self) -> Result<Vec<u8>, Error> {
        // SAFETY: as in `parameters`.
        autoreleasepool(|_| to_bytes(unsafe { self.unit().fullState() }))
    }

    /// Restores the state of a preset.
    ///
    /// It takes what [`full_state`](Self::full_state) returned, or the contents of an `.aupreset`
    /// file, binary or XML.
    ///
    /// # Errors
    ///
    /// The same as [`set_full_state_for_document`](Self::set_full_state_for_document).
    ///
    /// See [`full_state`](Self::full_state) for an example.
    pub fn set_full_state(&mut self, state: &[u8]) -> Result<(), Error> {
        autoreleasepool(|_| {
            let state = from_bytes(state)?;
            self.mark_used();
            match V2::new(self.unit()) {
                Some(v2) => v2.set_state(&state, false),
                None => {
                    // SAFETY: as in `set_full_state_for_document`.
                    unsafe { self.unit().setFullState(Some(&state)) };
                    Ok(())
                }
            }
        })
    }

    /// Returns the presets that came with the unit.
    ///
    /// See [`set_current_preset`](Self::set_current_preset) for an example.
    #[must_use]
    pub fn factory_presets(&self) -> Vec<Preset> {
        // SAFETY: as in `parameters`.
        unsafe { self.unit().factoryPresets() }
            .map(|presets| presets.iter().map(|p| Preset::from_apple(&p)).collect())
            .unwrap_or_default()
    }

    /// Returns `true` if the unit keeps the user's presets itself.
    ///
    /// The system lets no version 2 unit do so. One that does not still has a
    /// [`full_state`](Self::full_state), which the host can keep in a file.
    #[must_use]
    pub fn supports_user_presets(&self) -> bool {
        // SAFETY: as in `parameters`.
        unsafe { self.unit().supportsUserPresets() }
    }

    /// Returns the user's presets.
    #[must_use]
    pub fn user_presets(&self) -> Vec<Preset> {
        // SAFETY: as in `parameters`. The unit's own code answers, and may answer nil.
        let presets: Option<Retained<NSArray<AUAudioUnitPreset>>> =
            unsafe { msg_send![&***self.unit(), userPresets] };
        presets
            .map(|presets| presets.iter().map(|p| Preset::from_apple(&p)).collect())
            .unwrap_or_default()
    }

    /// Saves the current state as a user's preset, and returns it as it was saved.
    ///
    /// The unit may give it a new number. One of the same name is overwritten, unless the unit
    /// saves its presets in its own way.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::Refused`] if it was not saved.
    ///
    /// # Examples
    ///
    /// Saving a preset, reading its state and deleting it:
    ///
    /// ```no_run
    /// use tutti_au::{Plugin, Preset};
    ///
    /// fn try_preset(plugin: &mut Plugin) -> Result<(), tutti_au::Error> {
    ///     if plugin.supports_user_presets() {
    ///         let saved = plugin.save_user_preset(&Preset::user("Slapback"))?;
    ///         let state = plugin.preset_state(&saved)?; // the preset is not made current
    ///         println!("{}: {} bytes", saved.name, state.len());
    ///         plugin.delete_user_preset(&saved)?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn save_user_preset(&mut self, preset: &Preset) -> Result<Preset, Error> {
        let preset = preset.to_apple();
        // SAFETY: a call on the main thread, with an object of its own.
        unsafe { self.unit().saveUserPreset_error(&preset) }
            .map_err(|error| Error::from_ns_error("save the user preset", &error))?;
        Ok(Preset::from_apple(&preset))
    }

    /// Deletes a user's preset for good.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::Refused`] if it was not deleted.
    ///
    /// See [`save_user_preset`](Self::save_user_preset) for an example.
    pub fn delete_user_preset(&mut self, preset: &Preset) -> Result<(), Error> {
        // SAFETY: as in `save_user_preset`.
        unsafe { self.unit().deleteUserPreset_error(&preset.to_apple()) }
            .map_err(|error| Error::from_ns_error("delete the user preset", &error))
    }

    /// Returns the state in a user's preset, without making it current.
    ///
    /// Give it to [`set_full_state`](Self::set_full_state) to apply it.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::Refused`] if the preset cannot be read.
    ///
    /// See [`save_user_preset`](Self::save_user_preset) for an example.
    pub fn preset_state(&self, preset: &Preset) -> Result<Vec<u8>, Error> {
        autoreleasepool(|_| {
            // SAFETY: as in `save_user_preset`.
            let state = unsafe { self.unit().presetStateFor_error(&preset.to_apple()) }
                .map_err(|error| Error::from_ns_error("read the user preset", &error))?;
            to_bytes(Some(state))
        })
    }

    /// Returns the preset that was set last.
    ///
    /// The unit may have been changed since: Apple does not say so here.
    #[must_use]
    pub fn current_preset(&self) -> Option<Preset> {
        // SAFETY: as in `parameters`.
        unsafe { self.unit().currentPreset() }.map(|preset| Preset::from_apple(&preset))
    }

    /// Puts the unit in the state of a preset, the developer's or the user's.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::Refused`], with the status of a version 2 unit in this
    /// process that did not take it, or when its user's preset cannot be read. A version 3 unit,
    /// and one in another process, has no way to say so.
    ///
    /// # Examples
    ///
    /// Loading the first preset that came with the unit:
    ///
    /// ```no_run
    /// use tutti_au::Plugin;
    ///
    /// fn first_preset(plugin: &mut Plugin) -> Result<(), tutti_au::Error> {
    ///     if let Some(preset) = plugin.factory_presets().first() {
    ///         plugin.set_current_preset(preset)?;
    ///         assert!(!preset.is_user());
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn set_current_preset(&mut self, preset: &Preset) -> Result<(), Error> {
        self.mark_used();
        match V2::new(self.unit()) {
            Some(v2) => {
                // A version 2 unit only notes the number and name of a user's preset, so its state is set first.
                if preset.is_user() {
                    self.set_full_state(&self.preset_state(preset)?)?;
                }
                v2.set_preset(preset)
            }
            None => {
                // SAFETY: a property write on the main thread.
                unsafe { self.unit().setCurrentPreset(Some(&preset.to_apple())) };
                Ok(())
            }
        }
    }
}

impl ComponentId {
    /// Returns the unit a saved state says it is of.
    ///
    /// The state is a property list that [`Plugin::full_state`] or
    /// [`Plugin::full_state_for_document`] returned, or the contents of an `.aupreset` file. The
    /// answer is `None` when the state does not say: it lacks the type, subtype or manufacturer.
    ///
    /// A version 3 unit, and one in another process, does not tell you that it refused a state.
    /// Compare the answer with [`Component::id`](crate::Component::id) before you give it one.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::InvalidInput`] when the bytes are no property list of
    /// a dictionary.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_au::{ComponentId, Plugin};
    ///
    /// fn is_of_another(plugin: &Plugin, saved: &[u8]) -> Result<bool, tutti_au::Error> {
    ///     let id = plugin.component().id();
    ///     Ok(ComponentId::from_state(saved)?.is_some_and(|saved_id| saved_id != id))
    /// }
    /// ```
    pub fn from_state(state: &[u8]) -> Result<Option<ComponentId>, Error> {
        autoreleasepool(|_| {
            let state = from_bytes(state)?;
            // The keys are `kAUPresetTypeKey` and its neighbours, each a 32-bit number, which is
            // written as a signed one.
            let code = |key: &str| {
                let value = state.objectForKey(&NSString::from_str(key))?;
                let number = value.downcast_ref::<NSNumber>()?;
                let number = number.as_i64();
                let code = i32::try_from(number).map(i32::cast_unsigned);
                Some(FourCc::from(code.or_else(|_| u32::try_from(number)).ok()?))
            };
            let id = || {
                Some(ComponentId {
                    kind: code("type")?,
                    subtype: code("subtype")?,
                    manufacturer: code("manufacturer")?,
                })
            };
            Ok(id())
        })
    }
}

fn to_bytes(state: Option<Retained<Dictionary>>) -> Result<Vec<u8>, Error> {
    let state = state.ok_or(Error::new(
        ErrorKind::Malformed,
        "read the state: the unit gave none",
    ))?;
    // SAFETY: a dictionary is an object; one that is no property list is an error, not a fault.
    let data = unsafe {
        NSPropertyListSerialization::dataWithPropertyList_format_options_error(
            &state,
            NSPropertyListFormat::BinaryFormat_v1_0,
            0,
        )
    };
    data.map(|data| data.to_vec()).map_err(|_| {
        Error::new(
            ErrorKind::Malformed,
            "read the state: it is no property list",
        )
    })
}

fn from_bytes(bytes: &[u8]) -> Result<Retained<Dictionary>, Error> {
    // SAFETY: any bytes are allowed; no place is given for the format.
    let list = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(bytes),
            NSPropertyListMutabilityOptions::Immutable,
            std::ptr::null_mut(),
        )
    };
    list.ok()
        .and_then(|list| list.downcast::<NSDictionary>().ok())
        .filter(|state| {
            state
                .allKeys()
                .iter()
                .all(|key| key.downcast::<NSString>().is_ok())
        })
        // SAFETY: every key is a string, as was just checked.
        .map(|dictionary| unsafe { Retained::cast_unchecked(dictionary) })
        .ok_or(Error::new(
            ErrorKind::InvalidInput,
            "read the state: the bytes are no property list of a dictionary",
        ))
}

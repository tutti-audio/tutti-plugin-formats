//! The audio modifications of the model.

use super::{ObjectKind, busy, destroy_object, not_found, ref_result, settle};
use crate::controller::{Edit, callback};
use crate::controller_state::{ControllerState, ModificationMeta, from_raw};
use crate::error::Error;
use crate::events::Target;
use crate::properties::AudioModificationProperties;
use crate::table::{Handle, Kind};
use crate::value::{AudioModificationId, AudioSourceId};
use tutti_ara_sys as sys;

impl Edit<'_> {
    /// Adds an audio modification: a place for the plug-in's edits of `source`.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown source,
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for an id or persistent id the controller
    /// holds or a source set aside for undo, and [`Malformed`](crate::ErrorKind::Malformed) if the
    /// plug-in returns a null or `-1` ref.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = empty(main);
    /// let mut edit = controller.edit()?;
    /// # edit.create_audio_source(TAKE, &take_properties())?;
    /// let properties = AudioModificationProperties::new(PersistentId::new("vocal-take-1-tuned").unwrap());
    /// edit.create_audio_modification(TUNED, TAKE, &properties)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn create_audio_modification(
        &mut self,
        id: AudioModificationId,
        source: AudioSourceId,
        properties: &AudioModificationProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "create an audio modification";
        let state = self.state();
        let (controller, create) = callback!(state, CALL, createAudioModification)?;
        let (handle, source_ref, persistent) =
            reserve_modification(state, CALL, id, source, properties)?;
        let host_ref = from_raw(handle.encode(Kind::AudioModification));
        let created = properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the source ref it gave; `raw` is valid for the call.
                ref_result(unsafe { create(controller, from_raw(source_ref), host_ref, raw) })
            })
        });
        finish_modification(state, CALL, handle, source, &persistent, created)
    }

    /// Adds a modification that starts as a copy of `from`: same recording, same edits so far.
    ///
    /// Use it when the user wants to edit one use of a recording without changing the others.
    ///
    /// # Errors
    ///
    /// As [`create_audio_modification`](Self::create_audio_modification), and
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown `from`.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// let mut edit = controller.edit()?;
    /// let harmony = AudioModificationProperties::new(PersistentId::new("vocal-take-1-harmony").unwrap());
    /// edit.clone_modification(TUNED, AudioModificationId::new(2), &harmony)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn clone_modification(
        &mut self,
        from: AudioModificationId,
        id: AudioModificationId,
        properties: &AudioModificationProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "clone an audio modification";
        let state = self.state();
        let (controller, clone) = callback!(state, CALL, cloneAudioModification)?;
        let (from_ref, source) = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .modifications
                .live(from)
                .ok_or_else(|| not_found(CALL, "audio modification", from.get()))?;
            if entry.meta.deactivated {
                return Err(Error::invalid(
                    CALL,
                    "the audio modification is deactivated for the undo history",
                ));
            }
            (entry.plugin_ref, entry.meta.source)
        };
        let (handle, _, persistent) = reserve_modification(state, CALL, id, source, properties)?;
        let host_ref = from_raw(handle.encode(Kind::AudioModification));
        let created = properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for `from`; `raw` is valid for the call.
                ref_result(unsafe { clone(controller, from_raw(from_ref), host_ref, raw) })
            })
        });
        finish_modification(state, CALL, handle, source, &persistent, created)
    }

    /// Changes a modification's name or persistent id.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, and
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for a persistent id another modification
    /// has or a modification set aside for undo.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// let mut edit = controller.edit()?;
    /// let id = PersistentId::new("vocal-take-1-tuned").unwrap();
    /// edit.update_audio_modification(TUNED, &AudioModificationProperties::new(id).with_name("tuned"))?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_audio_modification(
        &mut self,
        id: AudioModificationId,
        properties: &AudioModificationProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "update an audio modification";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateAudioModificationProperties)?;
        let persistent = properties.persistent_id.to_owned_id();
        let (plugin_ref, old_persistent) = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .modifications
                .live(id)
                .ok_or_else(|| not_found(CALL, "audio modification", id.get()))?;
            if entry.meta.deactivated {
                return Err(Error::invalid(
                    CALL,
                    "the audio modification is deactivated for the undo history",
                ));
            }
            if entry.meta.persistent_id != persistent
                && tables.modification_persistent_ids.contains(&persistent)
            {
                return Err(Error::invalid(
                    CALL,
                    format_args!(
                        "the persistent id {persistent} is held by another audio modification"
                    ),
                ));
            }
            (entry.plugin_ref, entry.meta.persistent_id.clone())
        };
        properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = state.tables.lock();
        if let Some((_, entry)) = tables.modifications.live_mut(id) {
            entry.meta.persistent_id = persistent.clone();
        }
        if old_persistent != persistent {
            tables.modification_persistent_ids.remove(&old_persistent);
            tables.modification_persistent_ids.insert(persistent);
        }
        Ok(())
    }

    /// Sets a modification aside for your undo history, or brings it back
    /// (`deactivateAudioModificationForUndoHistory`).
    ///
    /// See [`set_audio_source_deactivated`](Self::set_audio_source_deactivated), which has an
    /// example. Setting the value it has already does nothing.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown id,
    /// [`Busy`](crate::ErrorKind::Busy) when deactivating one that has playback regions, and
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) when bringing back one whose source is
    /// deactivated.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn set_audio_modification_deactivated(
        &mut self,
        id: AudioModificationId,
        deactivated: bool,
    ) -> Result<(), Error> {
        const CALL: &str = "deactivate an audio modification";
        let state = self.state();
        let (controller, deactivate) =
            callback!(state, CALL, deactivateAudioModificationForUndoHistory)?;
        let (plugin_ref, source) = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .modifications
                .live(id)
                .ok_or_else(|| not_found(CALL, "audio modification", id.get()))?;
            if entry.meta.deactivated == deactivated {
                return Ok(());
            }
            if deactivated && entry.meta.regions != 0 {
                return Err(busy(
                    CALL,
                    "audio modification",
                    entry.meta.regions,
                    "playback regions (destroy them first)",
                ));
            }
            if !deactivated
                && tables
                    .sources
                    .live(entry.meta.source)
                    .is_some_and(|(_, s)| s.meta.deactivated)
            {
                return Err(Error::invalid(
                    CALL,
                    "the audio source is deactivated: activate it first",
                ));
            }
            (entry.plugin_ref, entry.meta.source)
        };
        state.call(CALL, || {
            // SAFETY: the plug-in's function and the ref it gave.
            unsafe {
                deactivate(
                    controller,
                    from_raw(plugin_ref),
                    sys::ARABool::from(deactivated),
                )
            }
        })?;
        let mut tables = state.tables.lock();
        if let Some((_, entry)) = tables.modifications.live_mut(id) {
            entry.meta.deactivated = deactivated;
        }
        if let Some((_, s)) = tables.sources.live_mut(source) {
            if deactivated {
                s.meta.active_modifications = s.meta.active_modifications.saturating_sub(1);
            } else {
                s.meta.active_modifications += 1;
            }
        }
        Ok(())
    }

    /// Removes a modification, and the plug-in's edits in it.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, and
    /// [`Busy`](crate::ErrorKind::Busy) while a playback region plays it.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// let mut edit = controller.edit()?;
    /// // The chorus uses it, so that goes first.
    /// edit.destroy_playback_region(CHORUS)?;
    /// edit.destroy_audio_modification(TUNED)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn destroy_audio_modification(&mut self, id: AudioModificationId) -> Result<(), Error> {
        const CALL: &str = "destroy an audio modification";
        let state = self.state();
        let (controller, destroy) = callback!(state, CALL, destroyAudioModification)?;
        destroy_object(state, CALL, &AUDIO_MODIFICATION, id, |_, plugin_ref| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                unsafe { destroy(controller, from_raw(plugin_ref)) }
            })
        })?;
        state.pending.lock().forget(Target::Modification(id));
        Ok(())
    }
}

const AUDIO_MODIFICATION: ObjectKind<AudioModificationId, ModificationMeta> = ObjectKind {
    name: "audio modification",
    table: |tables| &mut tables.modifications,
    referrers: |modification| match modification.regions {
        0 => None,
        n => Some((n, "playback regions")),
    },
    unlink: |tables, modification| {
        tables
            .modification_persistent_ids
            .remove(&modification.persistent_id);
        if let Some((_, source)) = tables.sources.live_mut(modification.source) {
            source.meta.modifications = source.meta.modifications.saturating_sub(1);
            if !modification.deactivated {
                source.meta.active_modifications =
                    source.meta.active_modifications.saturating_sub(1);
            }
        }
    },
};

/// The reserve phase of a modification create: the source must be live and active, the id and the
/// persistent id free.
fn reserve_modification(
    state: &ControllerState,
    call: &'static str,
    id: AudioModificationId,
    source: AudioSourceId,
    properties: &AudioModificationProperties<'_>,
) -> Result<(Handle, usize, crate::value::PersistentIdBuf), Error> {
    let persistent = properties.persistent_id.to_owned_id();
    let mut tables = state.tables.lock();
    let (_, s) = tables
        .sources
        .live(source)
        .ok_or_else(|| not_found(call, "audio source", source.get()))?;
    if s.meta.deactivated {
        return Err(Error::invalid(
            call,
            "the audio source is deactivated for the undo history",
        ));
    }
    let source_ref = s.plugin_ref;
    if tables.modification_persistent_ids.contains(&persistent) {
        return Err(Error::invalid(
            call,
            format_args!("the persistent id {persistent} is held by another audio modification"),
        ));
    }
    let handle = tables
        .modifications
        .reserve(
            id,
            ModificationMeta {
                source,
                persistent_id: persistent.clone(),
                deactivated: false,
                regions: 0,
            },
        )
        .ok_or_else(|| {
            Error::invalid(
                call,
                format_args!(
                    "the controller already holds the audio modification {}",
                    id.get()
                ),
            )
        })?;
    tables
        .modification_persistent_ids
        .insert(persistent.clone());
    Ok((handle, source_ref, persistent))
}

fn finish_modification(
    state: &ControllerState,
    call: &'static str,
    handle: Handle,
    source: AudioSourceId,
    persistent: &crate::value::PersistentIdBuf,
    created: Result<Result<usize, Error>, Error>,
) -> Result<(), Error> {
    let settled = settle(
        state,
        call,
        |t| &mut t.modifications,
        handle,
        created,
        "audio modification",
    );
    let mut tables = state.tables.lock();
    match settled {
        Ok(_) => {
            if let Some((_, s)) = tables.sources.live_mut(source) {
                s.meta.modifications += 1;
                s.meta.active_modifications += 1;
            }
            Ok(())
        }
        Err(error) => {
            tables.modification_persistent_ids.remove(persistent);
            Err(error)
        }
    }
}

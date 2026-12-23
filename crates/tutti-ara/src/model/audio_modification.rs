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
    /// `createAudioModification` of `source`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown source, [`InvalidInput`](crate::ErrorKind::InvalidInput) for
    /// an id or persistent id the controller holds or a deactivated source.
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

    /// `cloneAudioModification`: a new modification of the same source, starting from `from`'s state.
    ///
    /// # Errors
    ///
    /// As [`create_audio_modification`](Self::create_audio_modification), [`NotFound`](crate::ErrorKind::NotFound)
    /// for an unknown `from`.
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

    /// `updateAudioModificationProperties`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`InvalidInput`](crate::ErrorKind::InvalidInput) for a
    /// persistent id another modification has or a deactivated modification.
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

    /// `deactivateAudioModificationForUndoHistory`. Changing nothing is not a call.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`Busy`](crate::ErrorKind::Busy) when deactivating a
    /// modification that has playback regions (destroy them first),
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) when activating one whose source is deactivated.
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

    /// `destroyAudioModification`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`Busy`](crate::ErrorKind::Busy) while a playback region
    /// refers to the modification.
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

//! The audio sources of the model, and the plug-in's access to their samples.

use super::{
    ObjectKind, busy, check_arrangement, destroy_object, not_found, range_ptr, range_raw,
    ref_result, settle,
};
use crate::controller::{DocumentController, Edit, callback};
use crate::controller_state::{Access, ControllerState, SourceMeta, from_raw};
use crate::error::Error;
use crate::events::Target;
use crate::properties::AudioSourceProperties;
use crate::table::Kind;
use crate::value::{AudioSourceId, ContentUpdateFlags, ModificationTime, TimeRange};
use tutti_ara_sys as sys;

impl Edit<'_> {
    /// `createAudioSource`. A new source starts with its samples access disabled: enable it
    /// ([`enable_samples_access`](DocumentController::enable_samples_access)) before the plug-in may read it.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for an id or persistent id the controller holds, a channel
    /// arrangement of another companion API's data type or a bad channel count.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn create_audio_source(
        &mut self,
        id: AudioSourceId,
        properties: &AudioSourceProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "create an audio source";
        let state = self.state();
        let (controller, create) = callback!(state, CALL, createAudioSource)?;
        check_arrangement(
            CALL,
            state.factory.info().companion(),
            &properties.channel_arrangement,
        )?;
        let persistent = properties.persistent_id.to_owned_id();
        let handle = {
            let mut tables = state.tables.lock();
            if tables.source_persistent_ids.contains(&persistent) {
                return Err(Error::invalid(
                    CALL,
                    format_args!("the persistent id {persistent} is held by another audio source"),
                ));
            }
            let handle = tables
                .sources
                .reserve(
                    id,
                    SourceMeta {
                        persistent_id: persistent.clone(),
                        sample_count: properties.sample_count,
                        sample_rate: properties.sample_rate.get(),
                        channel_count: properties.channel_count,
                        access: Access::Disabled,
                        deactivated: false,
                        modifications: 0,
                        active_modifications: 0,
                    },
                )
                .ok_or_else(|| {
                    Error::invalid(
                        CALL,
                        format_args!("the controller already holds the audio source {}", id.get()),
                    )
                })?;
            tables.source_persistent_ids.insert(persistent.clone());
            handle
        };
        let host_ref = from_raw(handle.encode(Kind::AudioSource));
        let created = properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                ref_result(unsafe { create(controller, host_ref, raw) })
            })
        });
        let settled = settle(
            state,
            CALL,
            |t| &mut t.sources,
            handle,
            created,
            "audio source",
        );
        if settled.is_err() {
            state
                .tables
                .lock()
                .source_persistent_ids
                .remove(&persistent);
        }
        settled.map(|_| ())
    }

    /// `updateAudioSourceProperties`. The sample count, sample rate and channel count may only change while
    /// the samples access is disabled.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`InvalidInput`](crate::ErrorKind::InvalidInput) for a
    /// change of those three while access is enabled, a persistent id another source has, or a deactivated
    /// source.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_audio_source(
        &mut self,
        id: AudioSourceId,
        properties: &AudioSourceProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "update an audio source";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateAudioSourceProperties)?;
        check_arrangement(
            CALL,
            state.factory.info().companion(),
            &properties.channel_arrangement,
        )?;
        let persistent = properties.persistent_id.to_owned_id();
        let (plugin_ref, old_persistent) = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .sources
                .live(id)
                .ok_or_else(|| not_found(CALL, "audio source", id.get()))?;
            let meta = &entry.meta;
            if meta.deactivated {
                return Err(Error::invalid(
                    CALL,
                    "the audio source is deactivated for the undo history",
                ));
            }
            if meta.persistent_id != persistent
                && tables.source_persistent_ids.contains(&persistent)
            {
                return Err(Error::invalid(
                    CALL,
                    format_args!("the persistent id {persistent} is held by another audio source"),
                ));
            }
            let changed = meta.sample_count != properties.sample_count
                || meta.sample_rate != properties.sample_rate.get()
                || meta.channel_count != properties.channel_count;
            if changed && meta.access != Access::Disabled {
                return Err(Error::invalid(
                    CALL,
                    "the sample count, sample rate and channel count may only change while access to the audio source is disabled",
                ));
            }
            (entry.plugin_ref, meta.persistent_id.clone())
        };
        properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = state.tables.lock();
        if let Some((_, entry)) = tables.sources.live_mut(id) {
            entry.meta.persistent_id = persistent.clone();
            entry.meta.sample_count = properties.sample_count;
            entry.meta.sample_rate = properties.sample_rate.get();
            entry.meta.channel_count = properties.channel_count;
        }
        if old_persistent != persistent {
            tables.source_persistent_ids.remove(&old_persistent);
            tables.source_persistent_ids.insert(persistent);
        }
        Ok(())
    }

    /// `updateAudioSourceContent`: the content the host provides for the source changed in `range`
    /// (`None`: everywhere).
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`InvalidInput`](crate::ErrorKind::InvalidInput) for a
    /// bad range or a deactivated source.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn audio_source_content_changed(
        &mut self,
        id: AudioSourceId,
        range: Option<TimeRange<ModificationTime>>,
        remains_unchanged: ContentUpdateFlags,
    ) -> Result<(), Error> {
        const CALL: &str = "update an audio source's content";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateAudioSourceContent)?;
        let range = range_raw(CALL, range)?;
        let plugin_ref = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .sources
                .live(id)
                .ok_or_else(|| not_found(CALL, "audio source", id.get()))?;
            if entry.meta.deactivated {
                return Err(Error::invalid(
                    CALL,
                    "the audio source is deactivated for the undo history",
                ));
            }
            entry.plugin_ref
        };
        state.call(CALL, || {
            // SAFETY: the plug-in's function and the ref it gave; the range is valid for the call.
            unsafe {
                update(
                    controller,
                    from_raw(plugin_ref),
                    range_ptr(&range),
                    remains_unchanged.bits(),
                )
            }
        })
    }

    /// `deactivateAudioSourceForUndoHistory`: removes the source from the plug-in's model without destroying
    /// it, or (with `false`) brings it back. Deactivation is not necessarily persistent in the plug-in: call
    /// it again when restoring. Changing nothing is not a call.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`Busy`](crate::ErrorKind::Busy) when deactivating a
    /// source whose modifications are not all deactivated.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn set_audio_source_deactivated(
        &mut self,
        id: AudioSourceId,
        deactivated: bool,
    ) -> Result<(), Error> {
        const CALL: &str = "deactivate an audio source";
        let state = self.state();
        let (controller, deactivate) = callback!(state, CALL, deactivateAudioSourceForUndoHistory)?;
        let plugin_ref = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .sources
                .live(id)
                .ok_or_else(|| not_found(CALL, "audio source", id.get()))?;
            if entry.meta.deactivated == deactivated {
                return Ok(());
            }
            if deactivated && entry.meta.active_modifications != 0 {
                return Err(busy(
                    CALL,
                    "audio source",
                    entry.meta.active_modifications,
                    "active audio modifications (deactivate them first)",
                ));
            }
            entry.plugin_ref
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
        if let Some((_, entry)) = state.tables.lock().sources.live_mut(id) {
            entry.meta.deactivated = deactivated;
        }
        Ok(())
    }

    /// `destroyAudioSource`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`Busy`](crate::ErrorKind::Busy) while an audio
    /// modification refers to the source.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn destroy_audio_source(&mut self, id: AudioSourceId) -> Result<(), Error> {
        const CALL: &str = "destroy an audio source";
        let state = self.state();
        let (controller, destroy) = callback!(state, CALL, destroyAudioSource)?;
        destroy_object(state, CALL, &AUDIO_SOURCE, id, |_, plugin_ref| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                unsafe { destroy(controller, from_raw(plugin_ref)) }
            })
        })?;
        state.pending.lock().forget(Target::Source(id));
        // The plug-in destroys its readers before the source; one it forgot goes with the source.
        state.drop_readers_of(id);
        Ok(())
    }
}

const AUDIO_SOURCE: ObjectKind<AudioSourceId, SourceMeta> = ObjectKind {
    name: "audio source",
    table: |tables| &mut tables.sources,
    referrers: |source| match source.modifications {
        0 => None,
        n => Some((n, "audio modifications")),
    },
    unlink: |tables, source| {
        tables.source_persistent_ids.remove(&source.persistent_id);
    },
};

impl DocumentController {
    /// `enableAudioSourceSamplesAccess(true)`: the plug-in may read the source's samples and creates its
    /// readers in this call. A new source starts disabled. It "is no model graph edit": it is
    /// called outside an edit cycle, so it is a method of the controller and not of [`Edit`]. Enabling what is
    /// enabled is not a call.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown source, [`InvalidInput`](crate::ErrorKind::InvalidInput) for a
    /// deactivated one.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn enable_samples_access(&mut self, id: AudioSourceId) -> Result<(), Error> {
        set_access(&self.state, id, true)
    }

    /// `enableAudioSourceSamplesAccess(false)`: a synchronous call that blocks until the reads in flight have
    /// finished, and makes the plug-in destroy its readers. It aborts a running analysis and "should not be
    /// (ab-)used to simply 'pause ARA'". **It blocks the main thread**: a reader that waits on the main thread
    /// would deadlock it. A reader the plug-in did not destroy is dropped when the call returns, and what it
    /// reads through it later is silence, counted.
    ///
    /// # Errors
    ///
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown source.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn disable_samples_access(&mut self, id: AudioSourceId) -> Result<(), Error> {
        set_access(&self.state, id, false)
    }
}

impl ControllerState {
    /// Drops the readers the plug-in still has of the source `id`, the app's readers with them (with no lock
    /// held). A later read through one is silence, counted.
    fn drop_readers_of(&self, id: AudioSourceId) {
        let leftover = self
            .tables
            .lock()
            .readers
            .drain_where(|slot| slot.source == id);
        drop(leftover);
    }
}

pub(crate) fn set_access(
    state: &ControllerState,
    id: AudioSourceId,
    enable: bool,
) -> Result<(), Error> {
    const CALL: &str = "set the audio source's samples access";
    state.ensure_open(CALL)?;
    state.ensure_no_readers(CALL)?;
    let (controller, call) = callback!(state, CALL, enableAudioSourceSamplesAccess)?;
    let (plugin_ref, before) = {
        let mut tables = state.tables.lock();
        let (_, entry) = tables
            .sources
            .live_mut(id)
            .ok_or_else(|| not_found(CALL, "audio source", id.get()))?;
        if enable && entry.meta.deactivated {
            return Err(Error::invalid(
                CALL,
                "the audio source is deactivated for the undo history",
            ));
        }
        let before = entry.meta.access;
        match (enable, before) {
            (true, Access::Enabled) | (false, Access::Disabled) => return Ok(()),
            // Enabled before the call, since the plug-in creates its readers inside it; disabling serves the
            // reads in flight until the call returns.
            (true, _) => entry.meta.access = Access::Enabled,
            (false, _) => entry.meta.access = Access::Disabling,
        }
        (entry.plugin_ref, before)
    };
    let called = state.call(CALL, || {
        // SAFETY: the plug-in's function and the ref it gave.
        unsafe { call(controller, from_raw(plugin_ref), sys::ARABool::from(enable)) }
    });
    if let Some((_, entry)) = state.tables.lock().sources.live_mut(id) {
        entry.meta.access = match (&called, enable) {
            (Ok(()), true) => Access::Enabled,
            (Ok(()), false) | (Err(_), false) => Access::Disabled,
            (Err(_), true) => before,
        };
    }
    if !enable {
        state.drop_readers_of(id);
    }
    called
}

use std::hash::Hash;

use tutti_ara_sys as sys;

use crate::controller::{DocumentController, Edit, callback};
use crate::controller_state::{
    Access, ContextMeta, ControllerState, ModificationMeta, RegionMeta, SequenceMeta, SourceMeta,
    Tables, from_raw, to_raw,
};
use crate::error::{Error, ErrorKind};
use crate::events::Target;
use crate::factory::Companion;
use crate::properties::{
    AudioModificationProperties, AudioSourceProperties, DocumentProperties,
    MusicalContextProperties, PlaybackRegionProperties, RegionSequenceProperties,
};
use crate::table::{Handle, Kind, ObjectTable};
use crate::value::{
    AudioModificationId, AudioSourceId, ChannelArrangement, ContentUpdateFlags, ModificationTime,
    MusicalContextId, PlaybackRegionId, PlaybackTime, RegionSequenceId, TimeRange,
};

fn not_found(call: &'static str, what: &str, id: u64) -> Error {
    Error::in_call(
        ErrorKind::NotFound,
        call,
        format_args!("the controller holds no {what} {id}"),
    )
}

fn busy(call: &'static str, what: &str, count: u32, dependents: &str) -> Error {
    Error::in_call(
        ErrorKind::Busy,
        call,
        format_args!("{count} {dependents} still refer to the {what}"),
    )
}

/// The range of a content change as the pointer the plug-in reads, after the header's rule for it.
pub(crate) fn range_raw<D>(
    call: &'static str,
    range: Option<TimeRange<D>>,
) -> Result<Option<sys::ARAContentTimeRange>, Error> {
    range
        .map(|range| {
            if range.is_valid() {
                Ok(sys::ARAContentTimeRange {
                    start: range.start().get(),
                    duration: range.duration().get(),
                })
            } else {
                Err(Error::invalid(
                    call,
                    "a range's start is finite and its duration is finite and not negative",
                ))
            }
        })
        .transpose()
}

pub(crate) fn range_ptr(
    range: &Option<sys::ARAContentTimeRange>,
) -> *const sys::ARAContentTimeRange {
    range.as_ref().map_or(std::ptr::null(), std::ptr::from_ref)
}

/// "Host shall use the data type associated with the companion API that was used to create the respective
/// document controller."
fn check_arrangement(
    call: &'static str,
    companion: Companion,
    arrangement: &ChannelArrangement,
) -> Result<(), Error> {
    let ok = match arrangement {
        ChannelArrangement::Undefined => true,
        ChannelArrangement::Vst3(_) => companion == Companion::Vst3,
        ChannelArrangement::ClapMap(_) | ChannelArrangement::ClapAmbisonic(_) => {
            companion == Companion::Clap
        }
    };
    if ok {
        Ok(())
    } else {
        Err(Error::invalid(
            call,
            format_args!(
                "the channel arrangement is not the data type of the controller's companion API ({companion:?})"
            ),
        ))
    }
}

/// A plug-in ref that is neither null nor `-1`.
fn valid_ref<T>(pointer: *mut T) -> bool {
    !pointer.is_null() && pointer.addr() != usize::MAX
}

/// Ends the reservation of a failed create, or commits its plug-in ref.
fn settle<I: Copy + Eq + Hash, M>(
    state: &ControllerState,
    call: &'static str,
    select: fn(&mut Tables) -> &mut ObjectTable<I, M>,
    handle: Handle,
    created: Result<Result<usize, Error>, Error>,
    what: &str,
) -> Result<usize, Error> {
    let mut tables = state.tables.lock();
    let table = select(&mut tables);
    match created.and_then(|inner| inner) {
        Ok(0) => {
            table.remove(handle);
            Err(Error::malformed(
                call,
                format_args!("the plug-in returned a null or -1 ref for the {what}"),
            ))
        }
        Ok(plugin_ref) => {
            table.commit(handle, plugin_ref);
            Ok(plugin_ref)
        }
        Err(error) => {
            table.remove(handle);
            Err(error)
        }
    }
}

/// The ref as the table keeps it; 0 stands for a null or `-1` ref, which `settle` refuses.
fn ref_result<T>(pointer: *mut T) -> usize {
    if valid_ref(pointer) {
        to_raw(pointer)
    } else {
        0
    }
}

impl Edit<'_> {
    fn state(&self) -> &ControllerState {
        &self.controller.state
    }

    /// `updateDocumentProperties`.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a name with a NUL.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_document(&mut self, properties: &DocumentProperties<'_>) -> Result<(), Error> {
        const CALL: &str = "update the document";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateDocumentProperties)?;
        properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                unsafe { update(controller, raw) }
            })
        })?
    }

    // ---- musical contexts ----

    /// `createMusicalContext`.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an id the controller holds or an order index another live
    /// context has; [`Malformed`](ErrorKind::Malformed) for a null or `-1` ref from the plug-in.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn create_musical_context(
        &mut self,
        id: MusicalContextId,
        properties: &MusicalContextProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "create a musical context";
        let state = self.state();
        let (controller, create) = callback!(state, CALL, createMusicalContext)?;
        let handle = {
            let mut tables = state.tables.lock();
            tables
                .contexts
                .reserve(id, ContextMeta { sequences: 0 })
                .ok_or_else(|| {
                    Error::invalid(
                        CALL,
                        format_args!(
                            "the controller already holds the musical context {}",
                            id.get()
                        ),
                    )
                })?
        };
        let host_ref = from_raw(handle.encode(Kind::MusicalContext));
        let created = properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                ref_result(unsafe { create(controller, host_ref, raw) })
            })
        });
        settle(
            state,
            CALL,
            |t| &mut t.contexts,
            handle,
            created,
            "musical context",
        )
        .map(|_| ())
    }

    /// `updateMusicalContextProperties`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`InvalidInput`](ErrorKind::InvalidInput) for an
    /// order index another live context has.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_musical_context(
        &mut self,
        id: MusicalContextId,
        properties: &MusicalContextProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "update a musical context";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateMusicalContextProperties)?;
        let plugin_ref = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .contexts
                .live(id)
                .ok_or_else(|| not_found(CALL, "musical context", id.get()))?;
            entry.plugin_ref
        };
        properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        Ok(())
    }

    /// `updateMusicalContextContent`: the content the host provides for the context changed in `range`
    /// (`None`: everywhere), leaving `remains_unchanged` unchanged.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`InvalidInput`](ErrorKind::InvalidInput) for a
    /// range that is not finite or has a negative duration.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn musical_context_content_changed(
        &mut self,
        id: MusicalContextId,
        range: Option<TimeRange<PlaybackTime>>,
        remains_unchanged: ContentUpdateFlags,
    ) -> Result<(), Error> {
        const CALL: &str = "update a musical context's content";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateMusicalContextContent)?;
        let range = range_raw(CALL, range)?;
        let plugin_ref = state
            .tables
            .lock()
            .contexts
            .live(id)
            .map(|(_, e)| e.plugin_ref)
            .ok_or_else(|| not_found(CALL, "musical context", id.get()))?;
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

    /// `destroyMusicalContext`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) while a region sequence
    /// refers to the context.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn destroy_musical_context(&mut self, id: MusicalContextId) -> Result<(), Error> {
        const CALL: &str = "destroy a musical context";
        let state = self.state();
        let (controller, destroy) = callback!(state, CALL, destroyMusicalContext)?;
        destroy_object(state, CALL, &MUSICAL_CONTEXT, id, |_, plugin_ref| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                unsafe { destroy(controller, from_raw(plugin_ref)) }
            })
        })
    }

    // ---- region sequences ----

    /// `createRegionSequence`; the musical context is in the properties.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an id the controller holds or an order index another
    /// live sequence has, [`NotFound`](ErrorKind::NotFound) for an unknown musical context.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn create_region_sequence(
        &mut self,
        id: RegionSequenceId,
        properties: &RegionSequenceProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "create a region sequence";
        let state = self.state();
        let (controller, create) = callback!(state, CALL, createRegionSequence)?;
        let (handle, context_ref) = {
            let mut tables = state.tables.lock();
            let context_ref = tables
                .contexts
                .live(properties.musical_context)
                .map(|(_, e)| e.plugin_ref)
                .ok_or_else(|| {
                    not_found(CALL, "musical context", properties.musical_context.get())
                })?;
            let handle = tables
                .sequences
                .reserve(
                    id,
                    SequenceMeta {
                        context: properties.musical_context,
                        regions: 0,
                        members: 0,
                    },
                )
                .ok_or_else(|| {
                    Error::invalid(
                        CALL,
                        format_args!(
                            "the controller already holds the region sequence {}",
                            id.get()
                        ),
                    )
                })?;
            (handle, context_ref)
        };
        let host_ref = from_raw(handle.encode(Kind::RegionSequence));
        let created = properties.with_raw(CALL, from_raw(context_ref), |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                ref_result(unsafe { create(controller, host_ref, raw) })
            })
        });
        settle(
            state,
            CALL,
            |t| &mut t.sequences,
            handle,
            created,
            "region sequence",
        )?;
        if let Some((_, entry)) = state
            .tables
            .lock()
            .contexts
            .live_mut(properties.musical_context)
        {
            entry.meta.sequences += 1;
        }
        Ok(())
    }

    /// `updateRegionSequenceProperties`; the sequence may move to another musical context.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown sequence or context,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an order index another live sequence has.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_region_sequence(
        &mut self,
        id: RegionSequenceId,
        properties: &RegionSequenceProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "update a region sequence";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateRegionSequenceProperties)?;
        let (plugin_ref, context_ref, old_context) = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .sequences
                .live(id)
                .ok_or_else(|| not_found(CALL, "region sequence", id.get()))?;
            let context_ref = tables
                .contexts
                .live(properties.musical_context)
                .map(|(_, e)| e.plugin_ref)
                .ok_or_else(|| {
                    not_found(CALL, "musical context", properties.musical_context.get())
                })?;
            (entry.plugin_ref, context_ref, entry.meta.context)
        };
        properties.with_raw(CALL, from_raw(context_ref), |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = state.tables.lock();
        if let Some((_, entry)) = tables.sequences.live_mut(id) {
            entry.meta.context = properties.musical_context;
        }
        if old_context != properties.musical_context {
            if let Some((_, e)) = tables.contexts.live_mut(old_context) {
                e.meta.sequences = e.meta.sequences.saturating_sub(1);
            }
            if let Some((_, e)) = tables.contexts.live_mut(properties.musical_context) {
                e.meta.sequences += 1;
            }
        }
        Ok(())
    }

    /// `destroyRegionSequence`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) while a playback region
    /// or a renderer names the sequence.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn destroy_region_sequence(&mut self, id: RegionSequenceId) -> Result<(), Error> {
        const CALL: &str = "destroy a region sequence";
        let state = self.state();
        let (controller, destroy) = callback!(state, CALL, destroyRegionSequence)?;
        destroy_object(state, CALL, &REGION_SEQUENCE, id, |_, plugin_ref| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                unsafe { destroy(controller, from_raw(plugin_ref)) }
            })
        })
    }

    // ---- audio sources ----

    /// `createAudioSource`. A new source starts with its samples access disabled: enable it
    /// ([`enable_samples_access`](DocumentController::enable_samples_access)) before the plug-in may read it.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an id or persistent id the controller holds, a channel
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`InvalidInput`](ErrorKind::InvalidInput) for a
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`InvalidInput`](ErrorKind::InvalidInput) for a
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) when deactivating a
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) while an audio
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

    // ---- audio modifications ----

    /// `createAudioModification` of `source`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source, [`InvalidInput`](ErrorKind::InvalidInput) for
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
    /// As [`create_audio_modification`](Self::create_audio_modification), [`NotFound`](ErrorKind::NotFound)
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`InvalidInput`](ErrorKind::InvalidInput) for a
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) when deactivating a
    /// modification that has playback regions (destroy them first),
    /// [`InvalidInput`](ErrorKind::InvalidInput) when activating one whose source is deactivated.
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) while a playback region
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

    // ---- playback regions ----

    /// `createPlaybackRegion` of `modification`; the sequence is in the properties.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown modification or sequence,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an id the controller holds, bad times or flags,
    /// [`Unsupported`](ErrorKind::Unsupported) for transformation flags the factory does not list.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn create_playback_region(
        &mut self,
        id: PlaybackRegionId,
        modification: AudioModificationId,
        properties: &PlaybackRegionProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "create a playback region";
        let state = self.state();
        let (controller, create) = callback!(state, CALL, createPlaybackRegion)?;
        properties.check(CALL, state.factory.info().supported_transformations())?;
        let (handle, modification_ref, sequence_ref) = {
            let mut tables = state.tables.lock();
            if let Some(shared) = state.head_tail.get()
                && !shared.has_room(tables.regions.next_slot())
            {
                return Err(Error::in_call(
                    ErrorKind::Busy,
                    CALL,
                    "the controller holds as many playback regions as `max_regions` allows",
                ));
            }
            let (_, m) = tables
                .modifications
                .live(modification)
                .ok_or_else(|| not_found(CALL, "audio modification", modification.get()))?;
            if m.meta.deactivated {
                return Err(Error::invalid(
                    CALL,
                    "the audio modification is deactivated for the undo history",
                ));
            }
            let modification_ref = m.plugin_ref;
            let sequence_ref = tables
                .sequences
                .live(properties.region_sequence)
                .map(|(_, e)| e.plugin_ref)
                .ok_or_else(|| {
                    not_found(CALL, "region sequence", properties.region_sequence.get())
                })?;
            let handle = tables
                .regions
                .reserve(
                    id,
                    RegionMeta {
                        modification,
                        sequence: properties.region_sequence,
                        members: 0,
                    },
                )
                .ok_or_else(|| {
                    Error::invalid(
                        CALL,
                        format_args!(
                            "the controller already holds the playback region {}",
                            id.get()
                        ),
                    )
                })?;
            (handle, modification_ref, sequence_ref)
        };
        let host_ref = from_raw(handle.encode(Kind::PlaybackRegion));
        let created = properties.with_raw(CALL, from_raw(sequence_ref), |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for the modification; `raw` is valid
                // for the call.
                ref_result(unsafe { create(controller, from_raw(modification_ref), host_ref, raw) })
            })
        });
        let plugin_ref = settle(
            state,
            CALL,
            |t| &mut t.regions,
            handle,
            created,
            "playback region",
        )?;
        if let Some(shared) = state.head_tail.get() {
            shared.publish(handle.slot, handle.generation, plugin_ref);
        }
        let mut tables = state.tables.lock();
        if let Some((_, m)) = tables.modifications.live_mut(modification) {
            m.meta.regions += 1;
        }
        if let Some((_, s)) = tables.sequences.live_mut(properties.region_sequence) {
            s.meta.regions += 1;
        }
        Ok(())
    }

    /// `updatePlaybackRegionProperties`; the region may move to another sequence.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown region or sequence,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for bad times or flags,
    /// [`Unsupported`](ErrorKind::Unsupported) for transformation flags the factory does not list.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_playback_region(
        &mut self,
        id: PlaybackRegionId,
        properties: &PlaybackRegionProperties<'_>,
    ) -> Result<(), Error> {
        const CALL: &str = "update a playback region";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updatePlaybackRegionProperties)?;
        properties.check(CALL, state.factory.info().supported_transformations())?;
        let (plugin_ref, sequence_ref, old_sequence) = {
            let tables = state.tables.lock();
            let (_, entry) = tables
                .regions
                .live(id)
                .ok_or_else(|| not_found(CALL, "playback region", id.get()))?;
            let sequence_ref = tables
                .sequences
                .live(properties.region_sequence)
                .map(|(_, e)| e.plugin_ref)
                .ok_or_else(|| {
                    not_found(CALL, "region sequence", properties.region_sequence.get())
                })?;
            (entry.plugin_ref, sequence_ref, entry.meta.sequence)
        };
        properties.with_raw(CALL, from_raw(sequence_ref), |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = state.tables.lock();
        if let Some((_, entry)) = tables.regions.live_mut(id) {
            entry.meta.sequence = properties.region_sequence;
        }
        if old_sequence != properties.region_sequence {
            if let Some((_, s)) = tables.sequences.live_mut(old_sequence) {
                s.meta.regions = s.meta.regions.saturating_sub(1);
            }
            if let Some((_, s)) = tables.sequences.live_mut(properties.region_sequence) {
                s.meta.regions += 1;
            }
        }
        Ok(())
    }

    /// `destroyPlaybackRegion`. Waits for the [`HeadTailTimes`](crate::HeadTailTimes) asks already inside the
    /// plug-in for the region (unbounded only by the plug-in's own call); none follows.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) while a renderer names
    /// the region.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn destroy_playback_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "destroy a playback region";
        let state = self.state();
        let (controller, destroy) = callback!(state, CALL, destroyPlaybackRegion)?;
        destroy_object(state, CALL, &PLAYBACK_REGION, id, |handle, plugin_ref| {
            // No render thread is inside the plug-in's head and tail call for this region from here on.
            if let Some(shared) = state.head_tail.get() {
                shared.retire(handle.slot, handle.generation);
            }
            state.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                unsafe { destroy(controller, from_raw(plugin_ref)) }
            })
        })?;
        state.pending.lock().forget(Target::Region(id));
        Ok(())
    }
}

impl DocumentController {
    /// `enableAudioSourceSamplesAccess(true)`: the plug-in may read the source's samples and creates its
    /// readers in this call. A new source starts disabled. It "is no model graph edit": it is
    /// called outside an edit cycle, so it is a method of the controller and not of [`Edit`]. Enabling what is
    /// enabled is not a call.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source, [`InvalidInput`](ErrorKind::InvalidInput) for a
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source.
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

/// What the destroy of one kind of model object differs in.
struct ObjectKind<I, M> {
    /// The kind as an error names it.
    name: &'static str,
    /// The table its objects are in.
    table: fn(&mut Tables) -> &mut ObjectTable<I, M>,
    /// What still refers to an object, and how many: the destroy is refused while there is any.
    referrers: fn(&M) -> Option<(u32, &'static str)>,
    /// Takes a destroyed object out of what it referred to.
    unlink: fn(&mut Tables, &M),
}

const MUSICAL_CONTEXT: ObjectKind<MusicalContextId, ContextMeta> = ObjectKind {
    name: "musical context",
    table: |tables| &mut tables.contexts,
    referrers: |context| match context.sequences {
        0 => None,
        n => Some((n, "region sequences")),
    },
    unlink: |_, _| {},
};

const REGION_SEQUENCE: ObjectKind<RegionSequenceId, SequenceMeta> = ObjectKind {
    name: "region sequence",
    table: |tables| &mut tables.sequences,
    referrers: |sequence| match (sequence.regions, sequence.members) {
        (0, 0) => None,
        (0, n) => Some((n, "renderers")),
        (n, _) => Some((n, "playback regions")),
    },
    unlink: |tables, sequence| {
        if let Some((_, context)) = tables.contexts.live_mut(sequence.context) {
            context.meta.sequences = context.meta.sequences.saturating_sub(1);
        }
    },
};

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

const PLAYBACK_REGION: ObjectKind<PlaybackRegionId, RegionMeta> = ObjectKind {
    name: "playback region",
    table: |tables| &mut tables.regions,
    referrers: |region| match region.members {
        0 => None,
        n => Some((n, "renderers")),
    },
    unlink: |tables, region| {
        if let Some((_, modification)) = tables.modifications.live_mut(region.modification) {
            modification.meta.regions = modification.meta.regions.saturating_sub(1);
        }
        if let Some((_, sequence)) = tables.sequences.live_mut(region.sequence) {
            sequence.meta.regions = sequence.meta.regions.saturating_sub(1);
        }
    },
};

/// The destroy of one object: refuse with referrers before the plug-in is reached, mark the entry
/// `Destroying` for the duration of the call (the plug-in may call back while it tears down), then free the
/// slot.
fn destroy_object<I: Copy + Eq + Hash + Into<u64>, M>(
    state: &ControllerState,
    call: &'static str,
    kind: &ObjectKind<I, M>,
    id: I,
    plugin: impl FnOnce(Handle, usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let (handle, plugin_ref) = {
        let mut tables = state.tables.lock();
        let table = (kind.table)(&mut tables);
        let Some((handle, entry)) = table.live(id) else {
            return Err(not_found(call, kind.name, id.into()));
        };
        if let Some((count, referrers)) = (kind.referrers)(&entry.meta) {
            return Err(busy(call, kind.name, count, referrers));
        }
        let entry = table.get_mut(handle).expect("the entry was just found");
        entry.state = crate::table::State::Destroying;
        (handle, entry.plugin_ref)
    };
    let called = plugin(handle, plugin_ref);
    let mut tables = state.tables.lock();
    if let Some(entry) = (kind.table)(&mut tables).remove(handle) {
        (kind.unlink)(&mut tables, &entry.meta);
    }
    called
}

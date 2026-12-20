//! The model changes of an edit cycle: create, update and destroy of every object the header has.
//!
//! The binding keeps no model of its own. The plug-in owns what an object means; the app owns identity and
//! tells the plug-in what changed. What the binding tracks per object is the table entry (the plug-in's ref,
//! the state) and the dependency counts the header's lifetime rules make mandatory:
//!
//! * a musical context is destroyed only when no region sequence refers to it, a region sequence when no
//!   playback region and no renderer membership names it, an audio source when no audio modification
//!   refers to it, an audio modification when no playback region does, a playback region when no renderer
//!   names it. A destroy with dependents is [`Busy`](ErrorKind::Busy) and never reaches the plug-in.
//! * the counts follow `update_*` calls that move an object to another parent.
//! * an audio source's access is `Disabled`, `Enabled` or `Disabling`; its sample count, rate and channel
//!   count change only while access is disabled; deactivation for the undo history is ordered (modifications
//!   before their source, regions before their modification).
//!
//! Every refusal happens **before the plug-in is reached**: a duplicate id or persistent id, an unknown id
//! ([`NotFound`](ErrorKind::NotFound)), an argument the header forbids. `create` calls whose plug-in ref is
//! null or `-1` are [`Malformed`](ErrorKind::Malformed) and leave nothing behind. The calls themselves return
//! nothing in ARA, so the plug-in gives no refusal.

use std::hash::Hash;

use tutti_ara_sys as sys;

use crate::controller::{DocumentController, Edit, callback};
use crate::error::{Error, ErrorKind};
use crate::events::Target;
use crate::factory::Companion;
use crate::properties::{
    AudioModificationProperties, AudioSourceProperties, DocumentProperties,
    MusicalContextProperties, PlaybackRegionProperties, RegionSequenceProperties,
};
use crate::record::{
    Access, ContextMeta, ModificationMeta, Record, RegionMeta, SequenceMeta, SourceMeta, Tables,
    from_raw, to_raw,
};
use crate::table::{Entry, Handle, Kind, ObjectTable};
use crate::value::{
    AudioModificationId, AudioSourceId, ChannelArrangement, ContentUpdateFlags, ModificationTime,
    MusicalContextId, PlaybackRegionId, PlaybackTime, RegionSequenceId, TimeRange,
};

fn not_found(call: &'static str, what: &str, id: u64) -> Error {
    Error::new(
        ErrorKind::NotFound,
        call,
        format_args!("the controller holds no {what} {id}"),
    )
}

fn busy(call: &'static str, what: &str, count: u32, dependents: &str) -> Error {
    Error::new(
        ErrorKind::Busy,
        call,
        format_args!("{count} {dependents} still refer to the {what}"),
    )
}

/// The range of a content change as the pointer the plug-in reads, after the header's rule for it.
fn range_raw<D>(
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

fn range_ptr(range: &Option<sys::ARAContentTimeRange>) -> *const sys::ARAContentTimeRange {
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
        ChannelArrangement::ClapMap(_) => companion == Companion::Clap,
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

fn check_order<I: Copy + Eq + Hash, M>(
    call: &'static str,
    table: &ObjectTable<I, M>,
    order: impl Fn(&M) -> i32,
    wanted: i32,
    own: Option<I>,
) -> Result<(), Error> {
    if table
        .values()
        .any(|entry| Some(entry.id) != own && order(&entry.meta) == wanted)
    {
        Err(Error::invalid(
            call,
            format_args!(
                "the order index {wanted} is already used by another live object of the kind"
            ),
        ))
    } else {
        Ok(())
    }
}

/// A plug-in ref that is neither null nor `-1`.
fn valid_ref<T>(pointer: *mut T) -> bool {
    !pointer.is_null() && pointer.addr() != usize::MAX
}

/// Ends the reservation of a failed create, or commits its plug-in ref.
fn settle<I: Copy + Eq + Hash, M>(
    record: &Record,
    call: &'static str,
    select: fn(&mut Tables) -> &mut ObjectTable<I, M>,
    handle: Handle,
    created: Result<Result<usize, Error>, Error>,
    what: &str,
) -> Result<usize, Error> {
    let mut tables = record.tables.lock();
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
    fn record(&self) -> &Record {
        &self.controller.record
    }

    /// `updateDocumentProperties`.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a name with a NUL.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_document(&mut self, properties: &DocumentProperties<'_>) -> Result<(), Error> {
        const CALL: &str = "update the document";
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updateDocumentProperties)?;
        properties.with_raw(CALL, |raw| {
            record.call(CALL, || {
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
        let record = self.record();
        let (controller, create) = callback!(record, CALL, createMusicalContext)?;
        let handle = {
            let mut tables = record.tables.lock();
            check_order(
                CALL,
                &tables.contexts,
                |m| m.order_index,
                properties.order_index,
                None,
            )?;
            tables
                .contexts
                .reserve(
                    id,
                    ContextMeta {
                        order_index: properties.order_index,
                        sequences: 0,
                    },
                )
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
            record.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                ref_result(unsafe { create(controller, host_ref, raw) })
            })
        });
        settle(
            record,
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
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updateMusicalContextProperties)?;
        let plugin_ref = {
            let tables = record.tables.lock();
            let (_, entry) = tables
                .contexts
                .live(id)
                .ok_or_else(|| not_found(CALL, "musical context", id.get()))?;
            check_order(
                CALL,
                &tables.contexts,
                |m| m.order_index,
                properties.order_index,
                Some(id),
            )?;
            entry.plugin_ref
        };
        properties.with_raw(CALL, |raw| {
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        if let Some((_, entry)) = record.tables.lock().contexts.live_mut(id) {
            entry.meta.order_index = properties.order_index;
        }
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
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updateMusicalContextContent)?;
        let range = range_raw(CALL, range)?;
        let plugin_ref = record
            .tables
            .lock()
            .contexts
            .live(id)
            .map(|(_, e)| e.plugin_ref)
            .ok_or_else(|| not_found(CALL, "musical context", id.get()))?;
        record.call(CALL, || {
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
        let record = self.record();
        let (controller, destroy) = callback!(record, CALL, destroyMusicalContext)?;
        destroy_object(
            record,
            CALL,
            "musical context",
            id,
            |t| &t.contexts,
            |t| &mut t.contexts,
            |entry| match entry.meta.sequences {
                0 => Ok(()),
                n => Err(busy(CALL, "musical context", n, "region sequences")),
            },
            |plugin_ref| {
                record.call(CALL, || {
                    // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                    unsafe { destroy(controller, from_raw(plugin_ref)) }
                })
            },
            |_, _| {},
        )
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
        let record = self.record();
        let (controller, create) = callback!(record, CALL, createRegionSequence)?;
        let (handle, context_ref) = {
            let mut tables = record.tables.lock();
            let context_ref = tables
                .contexts
                .live(properties.musical_context)
                .map(|(_, e)| e.plugin_ref)
                .ok_or_else(|| {
                    not_found(CALL, "musical context", properties.musical_context.get())
                })?;
            check_order(
                CALL,
                &tables.sequences,
                |m| m.order_index,
                properties.order_index,
                None,
            )?;
            let handle = tables
                .sequences
                .reserve(
                    id,
                    SequenceMeta {
                        context: properties.musical_context,
                        order_index: properties.order_index,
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
            record.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                ref_result(unsafe { create(controller, host_ref, raw) })
            })
        });
        settle(
            record,
            CALL,
            |t| &mut t.sequences,
            handle,
            created,
            "region sequence",
        )?;
        if let Some((_, entry)) = record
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
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updateRegionSequenceProperties)?;
        let (plugin_ref, context_ref, old_context) = {
            let tables = record.tables.lock();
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
            check_order(
                CALL,
                &tables.sequences,
                |m| m.order_index,
                properties.order_index,
                Some(id),
            )?;
            (entry.plugin_ref, context_ref, entry.meta.context)
        };
        properties.with_raw(CALL, from_raw(context_ref), |raw| {
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = record.tables.lock();
        if let Some((_, entry)) = tables.sequences.live_mut(id) {
            entry.meta.order_index = properties.order_index;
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
        let record = self.record();
        let (controller, destroy) = callback!(record, CALL, destroyRegionSequence)?;
        destroy_object(
            record,
            CALL,
            "region sequence",
            id,
            |t| &t.sequences,
            |t| &mut t.sequences,
            |entry| match (entry.meta.regions, entry.meta.members) {
                (0, 0) => Ok(()),
                (0, n) => Err(busy(CALL, "region sequence", n, "renderers")),
                (n, _) => Err(busy(CALL, "region sequence", n, "playback regions")),
            },
            |plugin_ref| {
                record.call(CALL, || {
                    // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                    unsafe { destroy(controller, from_raw(plugin_ref)) }
                })
            },
            |tables, entry| {
                if let Some((_, c)) = tables.contexts.live_mut(entry.meta.context) {
                    c.meta.sequences = c.meta.sequences.saturating_sub(1);
                }
            },
        )
    }

    // ---- audio sources ----

    /// `createAudioSource`. A new source starts with its samples access disabled: enable it
    /// ([`enable_samples_access`](Self::enable_samples_access)) before the plug-in may read it.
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
        let record = self.record();
        let (controller, create) = callback!(record, CALL, createAudioSource)?;
        check_arrangement(CALL, record.companion, &properties.channel_arrangement)?;
        let persistent = properties.persistent_id.to_owned_id();
        let handle = {
            let mut tables = record.tables.lock();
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
                        sample_count: properties.sample_count.get(),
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
            record.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                ref_result(unsafe { create(controller, host_ref, raw) })
            })
        });
        let settled = settle(
            record,
            CALL,
            |t| &mut t.sources,
            handle,
            created,
            "audio source",
        );
        if settled.is_err() {
            record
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
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updateAudioSourceProperties)?;
        check_arrangement(CALL, record.companion, &properties.channel_arrangement)?;
        let persistent = properties.persistent_id.to_owned_id();
        let (plugin_ref, old_persistent) = {
            let tables = record.tables.lock();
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
            let changed = meta.sample_count != properties.sample_count.get()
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
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = record.tables.lock();
        if let Some((_, entry)) = tables.sources.live_mut(id) {
            entry.meta.persistent_id = persistent.clone();
            entry.meta.sample_count = properties.sample_count.get();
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
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updateAudioSourceContent)?;
        let range = range_raw(CALL, range)?;
        let plugin_ref = {
            let tables = record.tables.lock();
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
        record.call(CALL, || {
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
        let record = self.record();
        let (controller, deactivate) =
            callback!(record, CALL, deactivateAudioSourceForUndoHistory)?;
        let plugin_ref = {
            let tables = record.tables.lock();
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
        record.call(CALL, || {
            // SAFETY: the plug-in's function and the ref it gave.
            unsafe {
                deactivate(
                    controller,
                    from_raw(plugin_ref),
                    sys::ARABool::from(deactivated),
                )
            }
        })?;
        if let Some((_, entry)) = record.tables.lock().sources.live_mut(id) {
            entry.meta.deactivated = deactivated;
        }
        Ok(())
    }

    /// `enableAudioSourceSamplesAccess(true)`: the plug-in may read the source's samples. See
    /// [`DocumentController::enable_samples_access`].
    ///
    /// # Errors
    ///
    /// As [`DocumentController::enable_samples_access`].
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn enable_samples_access(&mut self, id: AudioSourceId) -> Result<(), Error> {
        set_access(self.record(), id, true)
    }

    /// `enableAudioSourceSamplesAccess(false)`. See [`DocumentController::disable_samples_access`].
    ///
    /// # Errors
    ///
    /// As [`DocumentController::disable_samples_access`].
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn disable_samples_access(&mut self, id: AudioSourceId) -> Result<(), Error> {
        set_access(self.record(), id, false)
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
        let record = self.record();
        let (controller, destroy) = callback!(record, CALL, destroyAudioSource)?;
        destroy_object(
            record,
            CALL,
            "audio source",
            id,
            |t| &t.sources,
            |t| &mut t.sources,
            |entry| match entry.meta.modifications {
                0 => Ok(()),
                n => Err(busy(CALL, "audio source", n, "audio modifications")),
            },
            |plugin_ref| {
                record.call(CALL, || {
                    // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                    unsafe { destroy(controller, from_raw(plugin_ref)) }
                })
            },
            |tables, entry| {
                tables
                    .source_persistent_ids
                    .remove(&entry.meta.persistent_id);
            },
        )?;
        record.pending.lock().forget(Target::Source(id));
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
        let record = self.record();
        let (controller, create) = callback!(record, CALL, createAudioModification)?;
        let (handle, source_ref, persistent) =
            reserve_modification(record, CALL, id, source, properties)?;
        let host_ref = from_raw(handle.encode(Kind::AudioModification));
        let created = properties.with_raw(CALL, |raw| {
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the source ref it gave; `raw` is valid for the call.
                ref_result(unsafe { create(controller, from_raw(source_ref), host_ref, raw) })
            })
        });
        finish_modification(record, CALL, handle, source, &persistent, created)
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
        let record = self.record();
        let (controller, clone) = callback!(record, CALL, cloneAudioModification)?;
        let (from_ref, source) = {
            let tables = record.tables.lock();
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
        let (handle, _, persistent) = reserve_modification(record, CALL, id, source, properties)?;
        let host_ref = from_raw(handle.encode(Kind::AudioModification));
        let created = properties.with_raw(CALL, |raw| {
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for `from`; `raw` is valid for the call.
                ref_result(unsafe { clone(controller, from_raw(from_ref), host_ref, raw) })
            })
        });
        finish_modification(record, CALL, handle, source, &persistent, created)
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
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updateAudioModificationProperties)?;
        let persistent = properties.persistent_id.to_owned_id();
        let (plugin_ref, old_persistent) = {
            let tables = record.tables.lock();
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
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = record.tables.lock();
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
        let record = self.record();
        let (controller, deactivate) =
            callback!(record, CALL, deactivateAudioModificationForUndoHistory)?;
        let (plugin_ref, source) = {
            let tables = record.tables.lock();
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
        record.call(CALL, || {
            // SAFETY: the plug-in's function and the ref it gave.
            unsafe {
                deactivate(
                    controller,
                    from_raw(plugin_ref),
                    sys::ARABool::from(deactivated),
                )
            }
        })?;
        let mut tables = record.tables.lock();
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
        let record = self.record();
        let (controller, destroy) = callback!(record, CALL, destroyAudioModification)?;
        destroy_object(
            record,
            CALL,
            "audio modification",
            id,
            |t| &t.modifications,
            |t| &mut t.modifications,
            |entry| match entry.meta.regions {
                0 => Ok(()),
                n => Err(busy(CALL, "audio modification", n, "playback regions")),
            },
            |plugin_ref| {
                record.call(CALL, || {
                    // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                    unsafe { destroy(controller, from_raw(plugin_ref)) }
                })
            },
            |tables, entry| {
                tables
                    .modification_persistent_ids
                    .remove(&entry.meta.persistent_id);
                if let Some((_, s)) = tables.sources.live_mut(entry.meta.source) {
                    s.meta.modifications = s.meta.modifications.saturating_sub(1);
                    if !entry.meta.deactivated {
                        s.meta.active_modifications = s.meta.active_modifications.saturating_sub(1);
                    }
                }
            },
        )?;
        record.pending.lock().forget(Target::Modification(id));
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
        let record = self.record();
        let (controller, create) = callback!(record, CALL, createPlaybackRegion)?;
        properties.check(CALL, record.supported_transformations)?;
        let (handle, modification_ref, sequence_ref) = {
            let mut tables = record.tables.lock();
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
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave for the modification; `raw` is valid
                // for the call.
                ref_result(unsafe { create(controller, from_raw(modification_ref), host_ref, raw) })
            })
        });
        settle(
            record,
            CALL,
            |t| &mut t.regions,
            handle,
            created,
            "playback region",
        )?;
        let mut tables = record.tables.lock();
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
        let record = self.record();
        let (controller, update) = callback!(record, CALL, updatePlaybackRegionProperties)?;
        properties.check(CALL, record.supported_transformations)?;
        let (plugin_ref, sequence_ref, old_sequence) = {
            let tables = record.tables.lock();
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
            record.call(CALL, || {
                // SAFETY: the plug-in's function and the ref it gave; `raw` is valid for the call.
                unsafe { update(controller, from_raw(plugin_ref), raw) }
            })
        })??;
        let mut tables = record.tables.lock();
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

    /// `destroyPlaybackRegion`.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown id, [`Busy`](ErrorKind::Busy) while a renderer names
    /// the region.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn destroy_playback_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "destroy a playback region";
        let record = self.record();
        let (controller, destroy) = callback!(record, CALL, destroyPlaybackRegion)?;
        destroy_object(
            record,
            CALL,
            "playback region",
            id,
            |t| &t.regions,
            |t| &mut t.regions,
            |entry| match entry.meta.members {
                0 => Ok(()),
                n => Err(busy(CALL, "playback region", n, "renderers")),
            },
            |plugin_ref| {
                record.call(CALL, || {
                    // SAFETY: the plug-in's function and the ref it gave for this object, destroyed once.
                    unsafe { destroy(controller, from_raw(plugin_ref)) }
                })
            },
            |tables, entry| {
                if let Some((_, m)) = tables.modifications.live_mut(entry.meta.modification) {
                    m.meta.regions = m.meta.regions.saturating_sub(1);
                }
                if let Some((_, s)) = tables.sequences.live_mut(entry.meta.sequence) {
                    s.meta.regions = s.meta.regions.saturating_sub(1);
                }
            },
        )?;
        record.pending.lock().forget(Target::Region(id));
        Ok(())
    }
}

impl DocumentController {
    /// `enableAudioSourceSamplesAccess(true)`: the plug-in may read the source's samples and creates its
    /// readers in this call. A new source starts disabled. It "is no model graph edit": it may be called
    /// outside an edit cycle, so it is a method of the controller as well as of [`Edit`]. Enabling what is
    /// enabled is not a call.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source, [`InvalidInput`](ErrorKind::InvalidInput) for a
    /// deactivated one.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn enable_samples_access(&mut self, id: AudioSourceId) -> Result<(), Error> {
        set_access(&self.record, id, true)
    }

    /// `enableAudioSourceSamplesAccess(false)`: a synchronous call that blocks until the reads in flight have
    /// finished, and makes the plug-in destroy its readers. It aborts a running analysis and "should not be
    /// (ab-)used to simply 'pause ARA'". **It blocks the main thread**: a reader that waits on the main thread
    /// would deadlock it.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn disable_samples_access(&mut self, id: AudioSourceId) -> Result<(), Error> {
        set_access(&self.record, id, false)
    }
}

fn set_access(record: &Record, id: AudioSourceId, enable: bool) -> Result<(), Error> {
    const CALL: &str = "set the audio source's samples access";
    record.ensure_open(CALL)?;
    let (controller, call) = callback!(record, CALL, enableAudioSourceSamplesAccess)?;
    let (plugin_ref, before) = {
        let mut tables = record.tables.lock();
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
    let called = record.call(CALL, || {
        // SAFETY: the plug-in's function and the ref it gave.
        unsafe { call(controller, from_raw(plugin_ref), sys::ARABool::from(enable)) }
    });
    if let Some((_, entry)) = record.tables.lock().sources.live_mut(id) {
        entry.meta.access = match (&called, enable) {
            (Ok(()), true) => Access::Enabled,
            (Ok(()), false) | (Err(_), false) => Access::Disabled,
            (Err(_), true) => before,
        };
    }
    called
}

/// The reserve phase of a modification create: the source must be live and active, the id and the
/// persistent id free.
fn reserve_modification(
    record: &Record,
    call: &'static str,
    id: AudioModificationId,
    source: AudioSourceId,
    properties: &AudioModificationProperties<'_>,
) -> Result<(Handle, usize, crate::value::PersistentIdBuf), Error> {
    let persistent = properties.persistent_id.to_owned_id();
    let mut tables = record.tables.lock();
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
    record: &Record,
    call: &'static str,
    handle: Handle,
    source: AudioSourceId,
    persistent: &crate::value::PersistentIdBuf,
    created: Result<Result<usize, Error>, Error>,
) -> Result<(), Error> {
    let settled = settle(
        record,
        call,
        |t| &mut t.modifications,
        handle,
        created,
        "audio modification",
    );
    let mut tables = record.tables.lock();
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

/// The destroy of one object: refuse with dependents before the plug-in is reached, mark the entry
/// `Destroying` for the duration of the call (the plug-in may call back while it tears down), then free the
/// slot.
#[expect(
    clippy::too_many_arguments,
    reason = "one body for the five destroy calls, which differ in these"
)]
fn destroy_object<I: Copy + Eq + Hash + Into<u64>, M>(
    record: &Record,
    call: &'static str,
    what: &str,
    id: I,
    select_ref: fn(&Tables) -> &ObjectTable<I, M>,
    select: fn(&mut Tables) -> &mut ObjectTable<I, M>,
    dependents: impl FnOnce(&Entry<I, M>) -> Result<(), Error>,
    plugin: impl FnOnce(usize) -> Result<(), Error>,
    after: impl FnOnce(&mut Tables, Entry<I, M>),
) -> Result<(), Error> {
    let (handle, plugin_ref) = {
        let mut tables = record.tables.lock();
        let Some((handle, entry)) = select_ref(&tables).live(id) else {
            return Err(not_found(call, what, id.into()));
        };
        dependents(entry)?;
        let entry = select(&mut tables)
            .get_mut(handle)
            .expect("the entry was just found");
        entry.state = crate::table::State::Destroying;
        (handle, entry.plugin_ref)
    };
    let called = plugin(plugin_ref);
    let mut tables = record.tables.lock();
    if let Some(entry) = select(&mut tables).remove(handle) {
        after(&mut tables, entry);
    }
    called
}

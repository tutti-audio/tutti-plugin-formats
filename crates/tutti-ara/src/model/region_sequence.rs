//! The region sequences of the model.

use super::{ObjectKind, destroy_object, not_found, ref_result, settle};
use crate::controller::{Edit, callback};
use crate::controller_state::{SequenceMeta, from_raw};
use crate::error::Error;
use crate::properties::RegionSequenceProperties;
use crate::table::Kind;
use crate::value::RegionSequenceId;

impl Edit<'_> {
    /// `createRegionSequence`; the musical context is in the properties.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for an id the controller holds or an order index another
    /// live sequence has, [`NotFound`](crate::ErrorKind::NotFound) for an unknown musical context.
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
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown sequence or context,
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for an order index another live sequence has.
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
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`Busy`](crate::ErrorKind::Busy) while a playback region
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
}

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

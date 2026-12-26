//! The region sequences of the model.

use super::{ObjectKind, destroy_object, not_found, ref_result, settle};
use crate::controller::{Edit, callback};
use crate::controller_state::{SequenceMeta, from_raw};
use crate::error::Error;
use crate::properties::RegionSequenceProperties;
use crate::table::Kind;
use crate::value::RegionSequenceId;

impl Edit<'_> {
    /// Adds a region sequence, a track, to the musical context named in the properties.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown musical context,
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for an id the controller holds, a NUL in
    /// the name or a color outside `0..=1`, and [`Malformed`](crate::ErrorKind::Malformed) if the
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
    /// edit.create_musical_context(SONG, &MusicalContextProperties::new())?;
    /// edit.create_region_sequence(VOCALS, &RegionSequenceProperties::new(SONG).with_name("Vocals"))?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// Changes a track's name, order, color or musical context.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown sequence or context, and
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for a NUL in the name or a color outside
    /// `0..=1`.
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
    /// let renamed = RegionSequenceProperties::new(SONG).with_name("Lead vocal");
    /// edit.update_region_sequence(VOCALS, &renamed)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// Removes a track.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, and
    /// [`Busy`](crate::ErrorKind::Busy) while a playback region is on it or a renderer names it.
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
    /// edit.destroy_region_sequence(VOCALS)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

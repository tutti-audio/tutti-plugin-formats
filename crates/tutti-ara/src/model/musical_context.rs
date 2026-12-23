//! The musical contexts of the model.

use super::{ObjectKind, destroy_object, not_found, range_ptr, range_raw, ref_result, settle};
use crate::controller::{Edit, callback};
use crate::controller_state::{ContextMeta, from_raw};
use crate::error::Error;
use crate::properties::MusicalContextProperties;
use crate::table::Kind;
use crate::value::{ContentUpdateFlags, MusicalContextId, PlaybackTime, TimeRange};

impl Edit<'_> {
    /// `createMusicalContext`.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for an id the controller holds or an order index another live
    /// context has; [`Malformed`](crate::ErrorKind::Malformed) for a null or `-1` ref from the plug-in.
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
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`InvalidInput`](crate::ErrorKind::InvalidInput) for an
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
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`InvalidInput`](crate::ErrorKind::InvalidInput) for a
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
    /// [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, [`Busy`](crate::ErrorKind::Busy) while a region sequence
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

//! The musical contexts of the model.

use super::{ObjectKind, destroy_object, not_found, range_ptr, range_raw, ref_result, settle};
use crate::controller::{Edit, callback};
use crate::controller_state::{ContextMeta, from_raw};
use crate::error::Error;
use crate::properties::MusicalContextProperties;
use crate::table::Kind;
use crate::value::{ContentUpdateFlags, MusicalContextId, PlaybackTime, TimeRange};

impl Edit<'_> {
    /// Adds a musical context: the song's tempo and bar grid, which tracks follow.
    ///
    /// The plug-in reads the tempo and bars themselves through your
    /// [`ContentAccess`](crate::ContentAccess).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](crate::ErrorKind::InvalidInput) for an id the controller holds, a
    /// NUL in the name or a color outside `0..=1`, and [`Malformed`](crate::ErrorKind::Malformed)
    /// if the plug-in returns a null or `-1` ref.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::ErrorKind;
    ///
    /// # let main = main_thread();
    /// let mut controller = empty(main);
    /// let mut edit = controller.edit()?;
    /// let properties = MusicalContextProperties::new().with_name("Song");
    /// edit.create_musical_context(SONG, &properties)?;
    /// // The same id twice is refused.
    /// let again = edit.create_musical_context(SONG, &properties);
    /// assert_eq!(again.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// Changes a musical context's name, order or color.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, and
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
    /// edit.update_musical_context(SONG, &MusicalContextProperties::new().with_name("Song, 120 bpm"))?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// Tells the plug-in that the tempo, bars, keys or chords of a context changed
    /// (`updateMusicalContextContent`).
    ///
    /// `range` is the changed part of the song, or `None` for all of it. `remains_unchanged` names
    /// what did not change.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, and
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput) for a range that is not finite or has a
    /// negative duration.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::ContentUpdateFlags;
    ///
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// let mut edit = controller.edit()?;
    /// // The tempo changed from 8 s for four seconds; no audio did.
    /// edit.musical_context_content_changed(
    ///     SONG,
    ///     Some(TimeRange::new(Seconds::new(8.0), Seconds::new(4.0))),
    ///     ContentUpdateFlags::SIGNAL_REMAINS_UNCHANGED,
    /// )?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// Removes a musical context.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](crate::ErrorKind::NotFound) for an unknown id, and
    /// [`Busy`](crate::ErrorKind::Busy) while a region sequence refers to it.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::ErrorKind;
    ///
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// let mut edit = controller.edit()?;
    /// // The "Vocals" track follows this context: remove it, with its region, first.
    /// assert_eq!(edit.destroy_musical_context(SONG).unwrap_err().kind(), ErrorKind::Busy);
    /// edit.destroy_playback_region(CHORUS)?;
    /// edit.destroy_region_sequence(VOCALS)?;
    /// edit.destroy_musical_context(SONG)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

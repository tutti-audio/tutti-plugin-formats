//! The playback regions of the model.

use super::{ObjectKind, destroy_object, not_found, ref_result, settle};
use crate::controller::{Edit, callback};
use crate::controller_state::{RegionMeta, from_raw};
use crate::error::{Error, ErrorKind};
use crate::events::Target;
use crate::properties::PlaybackRegionProperties;
use crate::table::Kind;
use crate::value::{AudioModificationId, PlaybackRegionId};

impl Edit<'_> {
    /// Adds a playback region: part of `modification`, heard on a track at some time.
    ///
    /// The track is named in the properties.
    ///
    /// # Errors
    ///
    /// Returns
    ///
    /// - [`NotFound`](ErrorKind::NotFound) for an unknown modification or track;
    /// - [`InvalidInput`](ErrorKind::InvalidInput) for an id the controller holds, a modification
    ///   set aside for undo, or times or flags that break the rules of
    ///   [`PlaybackRegionProperties`];
    /// - [`Unsupported`](ErrorKind::Unsupported) for transformation flags the factory does not
    ///   list;
    /// - [`Busy`](ErrorKind::Busy) if the controller already holds
    ///   [`max_regions`](crate::HostServicesBuilder::with_max_regions) of them;
    /// - [`Malformed`](ErrorKind::Malformed) if the plug-in returns a null or `-1` ref.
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
    /// // The same two seconds again, 16 s into the song.
    /// let two_seconds = Seconds::new(2.0);
    /// let repeat = PlaybackRegionProperties::new(
    ///     VOCALS,
    ///     TimeRange::new(Seconds::new(0.0), two_seconds),
    ///     TimeRange::new(Seconds::new(16.0), two_seconds),
    /// );
    /// edit.create_playback_region(PlaybackRegionId::new(2), TUNED, &repeat)?;
    ///
    /// // Without time-stretching, both durations must be the same.
    /// let stretched = PlaybackRegionProperties::new(
    ///     VOCALS,
    ///     TimeRange::new(Seconds::new(0.0), two_seconds),
    ///     TimeRange::new(Seconds::new(20.0), Seconds::new(3.0)),
    /// );
    /// let refused = edit.create_playback_region(PlaybackRegionId::new(3), TUNED, &stretched);
    /// assert_eq!(refused.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// Moves, trims or renames a playback region. It may move to another track.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for an unknown region or track,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for bad times or flags, and
    /// [`Unsupported`](ErrorKind::Unsupported) for transformation flags the factory does not list.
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
    /// edit.update_playback_region(CHORUS, &chorus_properties().with_name("chorus"))?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// Removes a playback region.
    ///
    /// It first waits for [`HeadTailTimes`](crate::HeadTailTimes) calls already inside the plug-in
    /// for this region (as long as the plug-in's own call takes); no later one reaches it.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for an unknown id, and [`Busy`](ErrorKind::Busy)
    /// while a renderer names the region.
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
    /// edit.destroy_playback_region(CHORUS)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

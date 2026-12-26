//! The two renderer roles, and the regions and sequences each instance is a member of.

use std::marker::PhantomData;

use tutti_ara_sys as sys;

use super::{ExtensionInstance, Instance, Memberships, Roles};
use crate::controller_state::from_raw;
use crate::error::{Error, ErrorKind};
use crate::factory::Companion;
use crate::table::Handle;
use crate::value::{PlaybackRegionId, RegionSequenceId};

/// The playback regions that one plug-in instance plays.
///
/// In the arrangement, the instance on the vocal track is given the chorus: from then on its output
/// carries the edited take where the region lies in the song.
///
/// "These calls must only be made when the plug-in is not in render-state" (`ARAInterface.h` line
/// 3484). So the view borrows the not-active plug-in for as long as it lives, and the plug-in
/// cannot be activated meanwhile. `playback_renderer` in the `clap`, `vst3` or `au` module makes
/// it.
///
/// Read the plug-in's latency again after the first region is added: what it reports before the
/// bind can differ (the ARA SDK's documentation, section "Rendering").
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::{Error, PlaybackRegionId, PlaybackRenderer};
///
/// fn replace(
///     mut renderer: PlaybackRenderer<'_>,
///     old: PlaybackRegionId,
///     new: PlaybackRegionId,
/// ) -> Result<(), Error> {
///     renderer.remove_region(old)?;
///     renderer.add_region(new)
/// }
/// ```
pub struct PlaybackRenderer<'a> {
    bound: &'a mut ExtensionInstance,
    _plugin: PhantomData<&'a mut ()>,
}

impl std::fmt::Debug for PlaybackRenderer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaybackRenderer").finish_non_exhaustive()
    }
}

impl<'a> PlaybackRenderer<'a> {
    /// Called by the glue's `playback_renderer_*`, from the `&'a mut` of a not-active plug-in it
    /// holds (`borrow` stands for it), with that plug-in's companion API and id.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) when `plugin` is not the instance `bound` was made
    /// for or the role was not assigned, [`Gone`](ErrorKind::Gone) for a destroyed instance.
    pub(crate) fn new(
        bound: &'a mut ExtensionInstance,
        companion: Companion,
        plugin: u64,
        borrow: PhantomData<&'a mut ()>,
    ) -> Result<Self, Error> {
        const CALL: &str = "make a playback renderer view";
        if (bound.companion, bound.plugin) != (companion, plugin) {
            return Err(Error::invalid(
                CALL,
                "the plug-in is not the instance this was bound to",
            ));
        }
        if !bound.assigned.contains(Roles::PLAYBACK_RENDERER) {
            return Err(Error::invalid(
                CALL,
                "the playback renderer role was not assigned to this instance",
            ));
        }
        bound.live(CALL)?;
        Ok(Self {
            bound,
            _plugin: borrow,
        })
    }

    /// Gives the instance a region to play (`addPlaybackRegion`).
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for a region the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a region this renderer has already, and
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    ///
    /// # Examples
    ///
    /// See [`PlaybackRenderer`] for an example.
    pub fn add_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "add a playback region to a playback renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = playback_of(&instance, CALL)?;
        let function = { table.addPlaybackRegion }.ok_or_else(|| {
            Error::malformed(CALL, "the playback renderer has no addPlaybackRegion")
        })?;
        let (handle, region) = take_region(&instance, id, CALL, |m| &mut m.playback)?;
        let called = instance.state.call(CALL, || {
            // SAFETY: the plug-in's function with the renderer ref it gave and the ref it gave for this region,
            // on the model thread, while the plug-in is not active: the view borrows a not-active plug-in, which
            // `new` checked is the one bound.
            unsafe { function(from_raw(renderer), from_raw(region)) }
        });
        if called.is_err() {
            give_back_region(&instance, handle, |m| &mut m.playback);
        }
        called
    }

    /// Takes a region from the instance, which stops playing it (`removePlaybackRegion`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) for a region this renderer does not have,
    /// and [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    ///
    /// # Examples
    ///
    /// See [`PlaybackRenderer`] for an example.
    pub fn remove_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "remove a playback region from a playback renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = playback_of(&instance, CALL)?;
        let function = { table.removePlaybackRegion }.ok_or_else(|| {
            Error::malformed(CALL, "the playback renderer has no removePlaybackRegion")
        })?;
        let (handle, region) = member_region(&instance, id, CALL, |m| &m.playback)?;
        let called = instance.state.call(CALL, || {
            // SAFETY: as for `add_region`.
            unsafe { function(from_raw(renderer), from_raw(region)) }
        });
        // The plug-in is no longer trusted with the region after a panic either: the app is not left unable to
        // destroy it.
        give_back_region(&instance, handle, |m| &mut m.playback);
        called
    }
}

fn playback_of(
    instance: &Instance,
    call: &'static str,
) -> Result<(usize, sys::ARAPlaybackRendererInterface), Error> {
    instance
        .extension
        .get()
        .and_then(|extension| extension.playback)
        .ok_or_else(|| Error::in_call(ErrorKind::Gone, call, "the bind did not finish"))
}

/// What the instance lets the user preview from its editor window: playback regions, or whole
/// region sequences (tracks).
///
/// An instance has one kind or the other: "hosts should not mix both types of call on a single
/// plug-in instance" (`ARAInterface.h` line 3537), and a mix is refused. The host can make these
/// calls "while the plug-in is in render-state" (line 3542), that is, while it is active.
/// [`ExtensionInstance::editor_renderer`] makes the view.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::{EditorRenderer, Error, RegionSequenceId};
///
/// fn preview_track(mut renderer: EditorRenderer<'_>, vocals: RegionSequenceId) -> Result<(), Error> {
///     renderer.add_sequence(vocals)
/// }
/// ```
pub struct EditorRenderer<'a> {
    pub(super) bound: &'a mut ExtensionInstance,
}

impl std::fmt::Debug for EditorRenderer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorRenderer").finish_non_exhaustive()
    }
}

impl EditorRenderer<'_> {
    fn parts(
        instance: &Instance,
        call: &'static str,
    ) -> Result<(usize, sys::ARAEditorRendererInterface), Error> {
        instance
            .extension
            .get()
            .and_then(|extension| extension.editor_renderer)
            .ok_or_else(|| Error::in_call(ErrorKind::Gone, call, "the bind did not finish"))
    }

    /// Adds a playback region to preview (`addPlaybackRegion`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) when the renderer has sequences or has the
    /// region already, [`NotFound`](ErrorKind::NotFound) for a region the controller does not hold,
    /// and [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn add(mut renderer: tutti_ara::EditorRenderer<'_>) -> Result<(), tutti_ara::Error> {
    /// renderer.add_region(tutti_ara::PlaybackRegionId::new(1))?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn add_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "add a playback region to an editor renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = Self::parts(&instance, CALL)?;
        let function = { table.addPlaybackRegion }.ok_or_else(|| {
            Error::malformed(CALL, "the editor renderer has no addPlaybackRegion")
        })?;
        refuse_mix(
            &instance,
            CALL,
            |m| !m.editor_sequences.is_empty(),
            "sequences",
        )?;
        let (handle, region) = take_region(&instance, id, CALL, |m| &mut m.editor_regions)?;
        let called = instance.state.call(CALL, || {
            // SAFETY: the plug-in's function with its renderer ref and the ref it gave for this region, on the
            // model thread.
            unsafe { function(from_raw(renderer), from_raw(region)) }
        });
        if called.is_err() {
            give_back_region(&instance, handle, |m| &mut m.editor_regions);
        }
        called
    }

    /// Removes a previewed playback region (`removePlaybackRegion`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) for a region this renderer does not have,
    /// and [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn remove(mut renderer: tutti_ara::EditorRenderer<'_>) -> Result<(), tutti_ara::Error> {
    /// renderer.remove_region(tutti_ara::PlaybackRegionId::new(1))?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn remove_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "remove a playback region from an editor renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = Self::parts(&instance, CALL)?;
        let function = { table.removePlaybackRegion }.ok_or_else(|| {
            Error::malformed(CALL, "the editor renderer has no removePlaybackRegion")
        })?;
        let (handle, region) = member_region(&instance, id, CALL, |m| &m.editor_regions)?;
        let called = instance.state.call(CALL, || {
            // SAFETY: as for `add_region`.
            unsafe { function(from_raw(renderer), from_raw(region)) }
        });
        give_back_region(&instance, handle, |m| &mut m.editor_regions);
        called
    }

    /// Adds a whole region sequence to preview (`addRegionSequence`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) when the renderer has playback regions or
    /// has the sequence already, [`NotFound`](ErrorKind::NotFound) for a sequence the controller
    /// does not hold, and [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing
    /// controller.
    ///
    /// # Examples
    ///
    /// See [`EditorRenderer`] for an example.
    pub fn add_sequence(&mut self, id: RegionSequenceId) -> Result<(), Error> {
        const CALL: &str = "add a region sequence to an editor renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = Self::parts(&instance, CALL)?;
        let function = { table.addRegionSequence }.ok_or_else(|| {
            Error::malformed(CALL, "the editor renderer has no addRegionSequence")
        })?;
        refuse_mix(
            &instance,
            CALL,
            |m| !m.editor_regions.is_empty(),
            "playback regions",
        )?;
        let (handle, sequence) = {
            let mut tables = instance.state.tables.lock();
            let (handle, entry) = tables.sequences.live(id).ok_or_else(|| {
                Error::in_call(
                    ErrorKind::NotFound,
                    CALL,
                    format_args!("the controller holds no region sequence {}", id.get()),
                )
            })?;
            let sequence = entry.plugin_ref;
            let mut members = instance.members.lock();
            if members.editor_sequences.contains(&handle) {
                return Err(Error::invalid(
                    CALL,
                    "the editor renderer holds the sequence already",
                ));
            }
            members.editor_sequences.push(handle);
            drop(members);
            if let Some(entry) = tables.sequences.get_mut(handle) {
                entry.meta.members += 1;
            }
            (handle, sequence)
        };
        let called = instance.state.call(CALL, || {
            // SAFETY: the plug-in's function with its renderer ref and the ref it gave for this sequence, on the
            // model thread.
            unsafe { function(from_raw(renderer), from_raw(sequence)) }
        });
        if called.is_err() {
            give_back_sequence(&instance, handle);
        }
        called
    }

    /// Removes a previewed region sequence (`removeRegionSequence`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) for a sequence this renderer does not
    /// have, and [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn remove(mut renderer: tutti_ara::EditorRenderer<'_>) -> Result<(), tutti_ara::Error> {
    /// renderer.remove_sequence(tutti_ara::RegionSequenceId::new(1))?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn remove_sequence(&mut self, id: RegionSequenceId) -> Result<(), Error> {
        const CALL: &str = "remove a region sequence from an editor renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = Self::parts(&instance, CALL)?;
        let function = { table.removeRegionSequence }.ok_or_else(|| {
            Error::malformed(CALL, "the editor renderer has no removeRegionSequence")
        })?;
        let (handle, sequence) = {
            let tables = instance.state.tables.lock();
            let (handle, entry) = tables.sequences.live(id).ok_or_else(|| {
                Error::in_call(
                    ErrorKind::NotFound,
                    CALL,
                    format_args!("the controller holds no region sequence {}", id.get()),
                )
            })?;
            if !instance.members.lock().editor_sequences.contains(&handle) {
                return Err(Error::invalid(
                    CALL,
                    "the editor renderer does not hold the sequence",
                ));
            }
            (handle, entry.plugin_ref)
        };
        let called = instance.state.call(CALL, || {
            // SAFETY: as for `add_sequence`.
            unsafe { function(from_raw(renderer), from_raw(sequence)) }
        });
        give_back_sequence(&instance, handle);
        called
    }
}

/// Refuses a region call when the renderer holds the other kind.
fn refuse_mix(
    instance: &Instance,
    call: &'static str,
    other: impl FnOnce(&Memberships) -> bool,
    kind: &str,
) -> Result<(), Error> {
    if other(&instance.members.lock()) {
        Err(Error::invalid(
            call,
            format_args!(
                "the editor renderer holds {kind}: playback regions and region sequences are not mixed on one instance"
            ),
        ))
    } else {
        Ok(())
    }
}

/// Finds the live region `id` and records the membership (and the count that makes its destroy
/// `Busy`).
fn take_region(
    instance: &Instance,
    id: PlaybackRegionId,
    call: &'static str,
    list: fn(&mut Memberships) -> &mut Vec<Handle>,
) -> Result<(Handle, usize), Error> {
    let mut tables = instance.state.tables.lock();
    let (handle, entry) = tables.regions.live(id).ok_or_else(|| {
        Error::in_call(
            ErrorKind::NotFound,
            call,
            format_args!("the controller holds no playback region {}", id.get()),
        )
    })?;
    let region = entry.plugin_ref;
    let mut members = instance.members.lock();
    let listed = list(&mut members);
    if listed.contains(&handle) {
        return Err(Error::invalid(
            call,
            "the renderer holds the region already",
        ));
    }
    listed.push(handle);
    drop(members);
    if let Some(entry) = tables.regions.get_mut(handle) {
        entry.meta.members += 1;
    }
    Ok((handle, region))
}

/// The region `id` when the renderer holds it.
fn member_region(
    instance: &Instance,
    id: PlaybackRegionId,
    call: &'static str,
    list: fn(&Memberships) -> &Vec<Handle>,
) -> Result<(Handle, usize), Error> {
    let tables = instance.state.tables.lock();
    let (handle, entry) = tables.regions.live(id).ok_or_else(|| {
        Error::in_call(
            ErrorKind::NotFound,
            call,
            format_args!("the controller holds no playback region {}", id.get()),
        )
    })?;
    if !list(&instance.members.lock()).contains(&handle) {
        return Err(Error::invalid(
            call,
            "the renderer does not hold the region",
        ));
    }
    Ok((handle, entry.plugin_ref))
}

fn give_back_region(
    instance: &Instance,
    handle: Handle,
    list: fn(&mut Memberships) -> &mut Vec<Handle>,
) {
    let mut tables = instance.state.tables.lock();
    let mut members = instance.members.lock();
    let listed = list(&mut members);
    if let Some(at) = listed.iter().position(|h| *h == handle) {
        listed.swap_remove(at);
        drop(members);
        if let Some(entry) = tables.regions.get_mut(handle) {
            entry.meta.members = entry.meta.members.saturating_sub(1);
        }
    }
}

fn give_back_sequence(instance: &Instance, handle: Handle) {
    let mut tables = instance.state.tables.lock();
    let mut members = instance.members.lock();
    if let Some(at) = members.editor_sequences.iter().position(|h| *h == handle) {
        members.editor_sequences.swap_remove(at);
        drop(members);
        if let Some(entry) = tables.sequences.get_mut(handle) {
            entry.meta.members = entry.meta.members.saturating_sub(1);
        }
    }
}

#[cfg(all(feature = "au", target_os = "macos"))]
impl Instance {
    /// Takes every region and sequence off the renderers of a plug-in that is alive and never used
    /// again: "The playback region must no longer be referred to by any plug-in extension" when it
    /// is destroyed (`ARAInterface.h`).
    ///
    /// Call it on the model thread, with the plug-in not active.
    pub(crate) fn take_from_renderers(&self) {
        const CALL: &str = "take the regions off a plug-in";
        let Some(extension) = self.extension.get() else {
            return;
        };
        // The refs are read first: the plug-in may call back into the tables.
        let regions = |list: fn(&Memberships) -> &Vec<Handle>| -> Vec<(Handle, usize)> {
            let mut tables = self.state.tables.lock();
            let members = self.members.lock();
            list(&members)
                .iter()
                .filter_map(|&handle| Some((handle, tables.regions.get_mut(handle)?.plugin_ref)))
                .collect()
        };
        if let Some((renderer, table)) = extension.playback
            && let Some(remove) = { table.removePlaybackRegion }
        {
            for (handle, region) in regions(|members| &members.playback) {
                // SAFETY: as in `PlaybackRenderer::remove_region`; the caller has the plug-in not active.
                let _ = self.state.call(CALL, || unsafe {
                    remove(from_raw(renderer), from_raw(region));
                });
                give_back_region(self, handle, |members| &mut members.playback);
            }
        }
        let Some((renderer, table)) = extension.editor_renderer else {
            return;
        };
        if let Some(remove) = { table.removePlaybackRegion } {
            for (handle, region) in regions(|members| &members.editor_regions) {
                // SAFETY: as in `EditorRenderer::remove_region`.
                let _ = self.state.call(CALL, || unsafe {
                    remove(from_raw(renderer), from_raw(region));
                });
                give_back_region(self, handle, |members| &mut members.editor_regions);
            }
        }
        if let Some(remove) = { table.removeRegionSequence } {
            let sequences: Vec<(Handle, usize)> = {
                let mut tables = self.state.tables.lock();
                let members = self.members.lock();
                members
                    .editor_sequences
                    .iter()
                    .filter_map(|&handle| {
                        Some((handle, tables.sequences.get_mut(handle)?.plugin_ref))
                    })
                    .collect()
            };
            for (handle, sequence) in sequences {
                // SAFETY: as in `EditorRenderer::remove_sequence`.
                let _ = self.state.call(CALL, || unsafe {
                    remove(from_raw(renderer), from_raw(sequence));
                });
                give_back_sequence(self, handle);
            }
        }
    }
}

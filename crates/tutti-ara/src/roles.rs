//! Plug-in instance roles: what a plug-in instance bound to a document controller does for it.
//!
//! A format glue (the `clap` and `vst3` modules of the cargo features of those names) binds a plug-in instance to a controller
//! with the `known` and `assigned` [`Roles`], and gets a [`Bound`]: the handle of the instance's role
//! interfaces. The binding checks what the plug-in answers (see [`Roles`]) before it gives the handle.
//!
//! # The views
//!
//! * [`PlaybackRenderer`]: which playback regions the instance renders. The calls "must only be made when the
//!   plug-in is not in render-state" (`ARAInterface.h` line 3484), which is *not active*, so the view holds the
//!   `&mut` borrow of the plug-in in its not-active type for as long as it lives: `activate` takes the plug-in
//!   by value, so it cannot run while a view exists. It is made by the glue's `playback_renderer` function.
//! * [`EditorRenderer`] (`Bound::editor_renderer`): regions or sequences, "may be called while active"
//!   (line 3542), so it needs no such borrow. Regions and sequences are not mixed on one instance
//!   ("Hosts should not mix both types of call on a single plug-in instance", line 3537): a mix is refused.
//! * [`EditorView`] (`Bound::editor_view`): the selection and the hidden sequences, for the plug-in's editor.
//!
//! A region or a sequence an instance names cannot be destroyed (`Busy`) until the instance stops naming it; "the
//! host is not required to remove the playback regions before destroying the plug-in" (line 3498), so the
//! memberships are cleared when the bound value drops, which is when the plug-in instance is destroyed.
//!
//! # Latency
//!
//! "The plug-in's latency must be read after the bind" (the ARA SDK's documentation, section "Rendering"): the
//! latency a plug-in reports before it is bound can differ, so read it with the format's own query (`tutti-clap`
//! and `tutti-vst3` say when) after the glue's `bind` and again after the first
//! [`add_region`](PlaybackRenderer::add_region) of a playback renderer.

use std::any::Any;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;

use crate::controller::DocumentController;
use crate::error::{Error, ErrorKind};
use crate::factory::Companion;
use crate::model::{range_ptr, range_raw};
use crate::record::{Record, array_ptr, from_raw, read_versioned, to_raw};
use crate::table::Handle;
use crate::value::{PlaybackRegionId, PlaybackTime, RegionSequenceId, TimeRange};

bitflags::bitflags! {
    /// The roles a plug-in instance may be assigned (`ARAPlugInInstanceRoleFlags`).
    ///
    /// A bind names two sets: the **known** roles ("all roles that the host considered in its implementation
    /// and will explicitly assign to some plug-in instance(s)") and the **assigned** ones, those of this
    /// instance. There is no default for `known`: claiming a role the app never assigns makes a plug-in withhold
    /// the interface of a role that is not assigned.
    ///
    /// The plug-in enables an interface when its role is not known or is assigned. The binding therefore
    /// refuses ([`Malformed`](ErrorKind::Malformed)) an assigned role whose interface is null, and a known role
    /// that is not assigned whose interface is not null; an interface of a role the app did not call known is
    /// accepted and unused.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Roles: i32 {
        /// Renders the playback regions it is given (`kARAPlaybackRendererRole`).
        const PLAYBACK_RENDERER = 1 << 0;
        /// Renders for the plug-in's editor, which may show regions or whole sequences (`kARAEditorRendererRole`).
        const EDITOR_RENDERER = 1 << 1;
        /// The plug-in's editor view, told what is selected (`kARAEditorViewRole`).
        const EDITOR_VIEW = 1 << 2;
    }
}

/// The interfaces and refs the plug-in gave for an instance: a copy of each interface table, of the part its
/// `structSize` covers.
struct Extension {
    playback: Option<(usize, sys::ARAPlaybackRendererInterface)>,
    editor_renderer: Option<(usize, sys::ARAEditorRendererInterface)>,
    editor_view: Option<(usize, sys::ARAEditorViewInterface)>,
}

/// What an instance names: the table handles of its regions and sequences.
#[derive(Default)]
struct Memberships {
    playback: Vec<Handle>,
    editor_regions: Vec<Handle>,
    editor_sequences: Vec<Handle>,
}

/// The bound value a plug-in instance keeps: a hold on the controller, the instance's interfaces and the
/// regions and sequences it names. Dropping it (the glue's format crate does, with the plug-in) clears the
/// memberships and releases the hold.
pub(crate) struct Instance {
    record: Arc<Record>,
    /// The hold on the controller was given back.
    released: AtomicBool,
    /// Set once the plug-in answered the bind.
    extension: OnceLock<Extension>,
    members: Mutex<Memberships>,
}

// SAFETY: the refs and interface tables in `extension` are the plug-in's, which ARA lets any thread hold; they
// are called only by `Bound`'s views, which are `!Send` and live on the controller's thread. Everything else
// is `Send + Sync` by its own type.
unsafe impl Send for Instance {}
// SAFETY: as for `Send`: shared access copies or compares them, or reaches the plug-in from that thread.
unsafe impl Sync for Instance {}

impl Drop for Instance {
    fn drop(&mut self) {
        let members = std::mem::take(&mut *self.members.lock());
        if !(members.playback.is_empty()
            && members.editor_regions.is_empty()
            && members.editor_sequences.is_empty())
        {
            let mut tables = self.record.tables.lock();
            for handle in members.playback.iter().chain(&members.editor_regions) {
                if let Some(entry) = tables.regions.get_mut(*handle) {
                    entry.meta.members = entry.meta.members.saturating_sub(1);
                }
            }
            for handle in &members.editor_sequences {
                if let Some(entry) = tables.sequences.get_mut(*handle) {
                    entry.meta.members = entry.meta.members.saturating_sub(1);
                }
            }
        }
        self.release_hold();
    }
}

impl Instance {
    fn release_hold(&self) {
        if !self.released.swap(true, Ordering::AcqRel) {
            self.record.release();
        }
    }
}

/// A bind in progress, made by the glue before it calls the plug-in: the checks that need no plug-in are done and
/// the controller is held. The glue stores [`value`](Self::value) in the plug-in (which refuses a plug-in past
/// its bind point), calls the plug-in's bind with [`controller_ref`](Self::controller_ref), and gives
/// the extension instance it answered to [`finish`](Self::finish).
pub(crate) struct Bind {
    instance: Arc<Instance>,
    plugin: u64,
    assigned: Roles,
}

impl Bind {
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for `assigned` that is not inside `known` and for a
    /// controller made for the other companion API, [`Gone`](ErrorKind::Gone) for a closing controller.
    pub(crate) fn new(
        document: &DocumentController,
        companion: Companion,
        plugin: u64,
        known: Roles,
        assigned: Roles,
    ) -> Result<Self, Error> {
        const CALL: &str = "bind a plug-in instance";
        let record = &document.record;
        if !known.contains(assigned) {
            return Err(Error::invalid(
                CALL,
                format_args!(
                    "the assigned roles {assigned:?} are not inside the known roles {known:?}"
                ),
            ));
        }
        if record.companion != companion {
            return Err(Error::invalid(
                CALL,
                format_args!(
                    "the controller was made for {:?} and this plug-in is of the other companion API",
                    record.companion
                ),
            ));
        }
        record.ensure_open(CALL)?;
        record
            .holders
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(Self {
            plugin,
            assigned,
            instance: Arc::new(Instance {
                record: Arc::clone(record),
                released: AtomicBool::new(false),
                extension: OnceLock::new(),
                members: Mutex::new_initialized(Memberships::default()),
            }),
        })
    }

    /// The plug-in's document controller ref, which its bind takes.
    pub(crate) fn controller_ref(&self) -> Result<sys::ARADocumentControllerRef, Error> {
        self.instance
            .record
            .instance("bind a plug-in instance")
            .map(|plugin| plugin.controller)
    }

    /// Runs the plug-in's bind call under the controller's panic guard.
    pub(crate) fn call<R>(&self, body: impl FnOnce() -> R) -> Result<R, Error> {
        self.instance.record.call("bind a plug-in instance", body)
    }

    /// The value the plug-in instance keeps.
    pub(crate) fn value(&self) -> Box<dyn Any + Send> {
        Box::new(Arc::clone(&self.instance))
    }

    /// Gives the hold on the controller back: the plug-in was not bound.
    pub(crate) fn abandon(self) {
        self.instance.release_hold();
    }

    /// Reads the plug-in's answer and gives the handle. On an error the hold on the controller is given back
    /// at once (the value the plug-in keeps then holds nothing).
    pub(crate) fn finish<F: Format>(
        self,
        known: Roles,
        extension: *const sys::ARAPlugInExtensionInstance,
    ) -> Result<Bound<F>, Error> {
        match read_extension(extension, known, self.assigned) {
            Ok(read) => {
                let _ = self.instance.extension.set(read);
                Ok(Bound {
                    binding: Binding {
                        instance: Arc::downgrade(&self.instance),
                        assigned: self.assigned,
                        plugin: self.plugin,
                        _not_send: std::ptr::null(),
                    },
                    _format: PhantomData,
                })
            }
            Err(error) => {
                self.instance.release_hold();
                Err(error)
            }
        }
    }
}

fn read_extension(
    extension: *const sys::ARAPlugInExtensionInstance,
    known: Roles,
    assigned: Roles,
) -> Result<Extension, Error> {
    const CALL: &str = "bind a plug-in instance";
    if extension.is_null() {
        return Err(Error::new(
            ErrorKind::Refused,
            CALL,
            "the plug-in answered null for the bind",
        ));
    }
    // SAFETY: the plug-in's answer is non-null; `structSize` is its first field.
    let size = unsafe { extension.cast::<usize>().read_unaligned() };
    if size < sys::kARAPlugInExtensionInstanceMinSize {
        return Err(Error::malformed(
            CALL,
            format_args!(
                "the extension instance's structSize {size} is below the first revision's"
            ),
        ));
    }
    // SAFETY: `size` bytes are readable by the plug-in's `structSize`.
    let instance = unsafe { read_versioned(extension, size) };
    // Every role is checked against what the host said: the interface is present when the role is assigned,
    // absent when it is known and not assigned, and unused when the host never knew the role.
    let check = |role: Roles, name: &str, interface: *const u8| -> Result<bool, Error> {
        match (
            assigned.contains(role),
            known.contains(role),
            interface.is_null(),
        ) {
            (true, _, true) => Err(Error::malformed(
                CALL,
                format_args!("the {name} role is assigned and its interface is null"),
            )),
            (false, true, false) => Err(Error::malformed(
                CALL,
                format_args!(
                    "the {name} role is known and not assigned and its interface is not null"
                ),
            )),
            (assigned, _, _) => Ok(assigned),
        }
    };
    let playback_interface = { instance.playbackRendererInterface };
    let editor_interface = { instance.editorRendererInterface };
    let view_interface = { instance.editorViewInterface };
    let playback = check(
        Roles::PLAYBACK_RENDERER,
        "playback renderer",
        playback_interface.cast(),
    )?;
    let editor = check(
        Roles::EDITOR_RENDERER,
        "editor renderer",
        editor_interface.cast(),
    )?;
    let view = check(Roles::EDITOR_VIEW, "editor view", view_interface.cast())?;
    let missing = |name: &'static str, function: &str| {
        Error::malformed(CALL, format_args!("the {name} interface has no {function}"))
    };
    let playback = if playback {
        // SAFETY: the interface is non-null, with its `structSize` first and that many bytes readable.
        let table = unsafe {
            let size = playback_interface.cast::<usize>().read_unaligned();
            read_versioned(playback_interface, size)
        };
        if { table.addPlaybackRegion }.is_none() {
            return Err(missing("playback renderer", "addPlaybackRegion"));
        }
        if { table.removePlaybackRegion }.is_none() {
            return Err(missing("playback renderer", "removePlaybackRegion"));
        }
        Some((to_raw({ instance.playbackRendererRef }), table))
    } else {
        None
    };
    let editor_renderer = if editor {
        // SAFETY: as above.
        let table = unsafe {
            let size = editor_interface.cast::<usize>().read_unaligned();
            read_versioned(editor_interface, size)
        };
        for (present, function) in [
            ({ table.addPlaybackRegion }.is_some(), "addPlaybackRegion"),
            (
                { table.removePlaybackRegion }.is_some(),
                "removePlaybackRegion",
            ),
            ({ table.addRegionSequence }.is_some(), "addRegionSequence"),
            (
                { table.removeRegionSequence }.is_some(),
                "removeRegionSequence",
            ),
        ] {
            if !present {
                return Err(missing("editor renderer", function));
            }
        }
        Some((to_raw({ instance.editorRendererRef }), table))
    } else {
        None
    };
    let editor_view = if view {
        // SAFETY: as above.
        let table = unsafe {
            let size = view_interface.cast::<usize>().read_unaligned();
            read_versioned(view_interface, size)
        };
        if { table.notifySelection }.is_none() {
            return Err(missing("editor view", "notifySelection"));
        }
        if { table.notifyHideRegionSequences }.is_none() {
            return Err(missing("editor view", "notifyHideRegionSequences"));
        }
        Some((to_raw({ instance.editorViewRef }), table))
    } else {
        None
    };
    Ok(Extension {
        playback,
        editor_renderer,
        editor_view,
    })
}

/// A plug-in format's binding glue: `tutti_ara::clap::Clap` or `tutti_ara::vst3::Vst3` (each behind its feature).
///
/// It marks a [`Bound`] with the format that bound it, so a value made by one format's glue cannot be given to the
/// other's `playback_renderer`: the plug-in ids of the two format crates are numbered alike and would collide.
/// The trait is sealed: only this crate's glue implements it, and it has no items.
pub trait Format: sealed::Sealed + 'static {}

pub(crate) mod sealed {
    /// Keeps [`Format`](super::Format) to this crate's glue.
    pub trait Sealed {}
}

/// The role interfaces of a plug-in instance bound to a [`DocumentController`], made by the glue of the format
/// `F`.
///
/// It is `!Send` (the views call the plug-in on the controller's thread) and holds the instance weakly: once the
/// plug-in instance is destroyed (its format crate drops the bound value) every role call answers
/// [`Gone`](ErrorKind::Gone). The controller cannot be closed while the instance lives.
///
/// Made by the glue's `bind` (`tutti_ara::clap::bind` gives a `Bound<Clap>`, `tutti_ara::vst3::bind` a
/// `Bound<Vst3>`); each glue's `playback_renderer` takes only its own. The views ([`PlaybackRenderer`],
/// [`EditorRenderer`], [`EditorView`]) borrow the value without `F`: once they exist the format no longer
/// matters for soundness.
pub struct Bound<F: Format> {
    binding: Binding,
    _format: PhantomData<fn() -> F>,
}

/// The binding of a plug-in instance to the document controller, whatever its format.
struct Binding {
    instance: Weak<Instance>,
    assigned: Roles,
    plugin: u64,
    _not_send: *const (),
}

impl<F: Format> std::fmt::Debug for Bound<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bound")
            .field("assigned", &self.binding.assigned)
            .finish_non_exhaustive()
    }
}

impl<F: Format> Bound<F> {
    /// The roles this instance was assigned.
    #[must_use]
    pub fn assigned(&self) -> Roles {
        self.binding.assigned
    }

    /// The editor renderer, `None` when the role was not assigned. May be used while the plug-in is active.
    pub fn editor_renderer(&mut self) -> Option<EditorRenderer<'_>> {
        self.binding
            .assigned
            .contains(Roles::EDITOR_RENDERER)
            .then_some(EditorRenderer {
                bound: &mut self.binding,
            })
    }

    /// The editor view, `None` when the role was not assigned.
    pub fn editor_view(&mut self) -> Option<EditorView<'_>> {
        self.binding
            .assigned
            .contains(Roles::EDITOR_VIEW)
            .then_some(EditorView {
                bound: &mut self.binding,
            })
    }
}

impl Binding {
    fn live(&self, call: &'static str) -> Result<Arc<Instance>, Error> {
        let instance = self.instance.upgrade().ok_or_else(|| {
            Error::new(
                ErrorKind::Gone,
                call,
                "the plug-in instance this was bound to has been destroyed",
            )
        })?;
        instance.record.ensure_open(call)?;
        Ok(instance)
    }
}

/// Which playback regions a plug-in instance renders, for a playback renderer role.
///
/// The view borrows the plug-in in its not-active type for as long as it lives (see the module docs of `roles`), so
/// the plug-in cannot be activated while it does. Made by `clap::playback_renderer` and `vst3::playback_renderer`.
///
pub struct PlaybackRenderer<'a> {
    bound: &'a mut Binding,
    _plugin: PhantomData<&'a mut ()>,
}

impl std::fmt::Debug for PlaybackRenderer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaybackRenderer").finish_non_exhaustive()
    }
}

impl<'a> PlaybackRenderer<'a> {
    /// Called by the glue's `playback_renderer`, from the `&'a mut` of a not-active plug-in it holds (`borrow`
    /// stands for it), with that plug-in's id.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) when `plugin` is not the instance `bound` was made for or
    /// the role was not assigned, [`Gone`](ErrorKind::Gone) for a destroyed instance.
    pub(crate) fn new<F: Format>(
        bound: &'a mut Bound<F>,
        plugin: u64,
        borrow: PhantomData<&'a mut ()>,
    ) -> Result<Self, Error> {
        const CALL: &str = "make a playback renderer view";
        let bound = &mut bound.binding;
        if bound.plugin != plugin {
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

    /// `addPlaybackRegion`: the instance renders `id` from now on.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for a region the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a region this renderer holds already,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn add_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "add a playback region to a playback renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = playback_of(&instance, CALL)?;
        let function = { table.addPlaybackRegion }.ok_or_else(|| {
            Error::malformed(CALL, "the playback renderer has no addPlaybackRegion")
        })?;
        let (handle, region) = take_region(&instance, id, CALL, |m| &mut m.playback)?;
        let called = instance.record.call(CALL, || {
            // SAFETY: the plug-in's function with the renderer ref it gave and the ref it gave for this region,
            // on the model thread, while the plug-in is not active (the view's borrow).
            unsafe { function(from_raw(renderer), from_raw(region)) }
        });
        if called.is_err() {
            give_back_region(&instance, handle, |m| &mut m.playback);
        }
        called
    }

    /// `removePlaybackRegion`: the instance stops rendering `id`.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a region this renderer does not hold,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn remove_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "remove a playback region from a playback renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = playback_of(&instance, CALL)?;
        let function = { table.removePlaybackRegion }.ok_or_else(|| {
            Error::malformed(CALL, "the playback renderer has no removePlaybackRegion")
        })?;
        let (handle, region) = held_region(&instance, id, CALL, |m| &m.playback)?;
        let called = instance.record.call(CALL, || {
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
        .ok_or_else(|| Error::new(ErrorKind::Gone, call, "the bind did not finish"))
}

/// The regions or sequences an editor renderer holds: `regions` and `sequences` are never both in use.
pub struct EditorRenderer<'a> {
    bound: &'a mut Binding,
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
            .ok_or_else(|| Error::new(ErrorKind::Gone, call, "the bind did not finish"))
    }

    /// `addPlaybackRegion` of the editor renderer.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) when the renderer holds sequences ("Hosts should not mix both
    /// types of call on a single plug-in instance") or holds the region already,
    /// [`NotFound`](ErrorKind::NotFound) for a region the controller does not hold,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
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
        let called = instance.record.call(CALL, || {
            // SAFETY: the plug-in's function with its renderer ref and the ref it gave for this region, on the
            // model thread.
            unsafe { function(from_raw(renderer), from_raw(region)) }
        });
        if called.is_err() {
            give_back_region(&instance, handle, |m| &mut m.editor_regions);
        }
        called
    }

    /// `removePlaybackRegion` of the editor renderer.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a region this renderer does not hold,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn remove_region(&mut self, id: PlaybackRegionId) -> Result<(), Error> {
        const CALL: &str = "remove a playback region from an editor renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = Self::parts(&instance, CALL)?;
        let function = { table.removePlaybackRegion }.ok_or_else(|| {
            Error::malformed(CALL, "the editor renderer has no removePlaybackRegion")
        })?;
        let (handle, region) = held_region(&instance, id, CALL, |m| &m.editor_regions)?;
        let called = instance.record.call(CALL, || {
            // SAFETY: as for `add_region`.
            unsafe { function(from_raw(renderer), from_raw(region)) }
        });
        give_back_region(&instance, handle, |m| &mut m.editor_regions);
        called
    }

    /// `addRegionSequence` of the editor renderer.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) when the renderer holds playback regions or holds the sequence
    /// already, [`NotFound`](ErrorKind::NotFound) for a sequence the controller does not hold,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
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
            let mut tables = instance.record.tables.lock();
            let (handle, entry) = tables.sequences.live(id).ok_or_else(|| {
                Error::new(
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
        let called = instance.record.call(CALL, || {
            // SAFETY: the plug-in's function with its renderer ref and the ref it gave for this sequence, on the
            // model thread.
            unsafe { function(from_raw(renderer), from_raw(sequence)) }
        });
        if called.is_err() {
            give_back_sequence(&instance, handle);
        }
        called
    }

    /// `removeRegionSequence` of the editor renderer.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a sequence this renderer does not hold,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn remove_sequence(&mut self, id: RegionSequenceId) -> Result<(), Error> {
        const CALL: &str = "remove a region sequence from an editor renderer";
        let instance = self.bound.live(CALL)?;
        let (renderer, table) = Self::parts(&instance, CALL)?;
        let function = { table.removeRegionSequence }.ok_or_else(|| {
            Error::malformed(CALL, "the editor renderer has no removeRegionSequence")
        })?;
        let (handle, sequence) = {
            let tables = instance.record.tables.lock();
            let (handle, entry) = tables.sequences.live(id).ok_or_else(|| {
                Error::new(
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
        let called = instance.record.call(CALL, || {
            // SAFETY: as for `add_sequence`.
            unsafe { function(from_raw(renderer), from_raw(sequence)) }
        });
        give_back_sequence(&instance, handle);
        called
    }
}

/// What the app selected, for an editor view.
///
/// Lists are ordered by importance (the most important first), and an empty selection is valid.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ViewSelection {
    /// The selected playback regions.
    pub regions: Vec<PlaybackRegionId>,
    /// The selected region sequences.
    pub sequences: Vec<RegionSequenceId>,
    /// The selected span of the song, if any.
    pub time_range: Option<TimeRange<PlaybackTime>>,
}

impl ViewSelection {
    /// The empty selection.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The selected playback regions.
    #[must_use]
    pub fn with_regions(mut self, regions: impl IntoIterator<Item = PlaybackRegionId>) -> Self {
        self.regions = regions.into_iter().collect();
        self
    }

    /// The selected region sequences.
    #[must_use]
    pub fn with_sequences(mut self, sequences: impl IntoIterator<Item = RegionSequenceId>) -> Self {
        self.sequences = sequences.into_iter().collect();
        self
    }

    /// The selected span of the song.
    #[must_use]
    pub fn with_time_range(mut self, range: TimeRange<PlaybackTime>) -> Self {
        self.time_range = Some(range);
        self
    }
}

/// The plug-in's editor view: told what the app selected and hid.
///
/// "The calls should only be made while the plug-in is showing its UI, or before" (`ARAInterface.h`
/// line 3585): the app sends the selection when the editor is opened (or reopened) and when it changes.
pub struct EditorView<'a> {
    bound: &'a mut Binding,
}

impl std::fmt::Debug for EditorView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorView").finish_non_exhaustive()
    }
}

impl EditorView<'_> {
    fn parts(
        instance: &Instance,
        call: &'static str,
    ) -> Result<(usize, sys::ARAEditorViewInterface), Error> {
        instance
            .extension
            .get()
            .and_then(|extension| extension.editor_view)
            .ok_or_else(|| Error::new(ErrorKind::Gone, call, "the bind did not finish"))
    }

    /// `notifySelection`: replaces the previous selection. A selected object the app has since destroyed is
    /// not an error for the plug-in ("selected objects may be deleted without updating the selection"), but
    /// the call names only objects the controller holds.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an id the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a time range the header does not allow,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn notify_selection(&mut self, selection: &ViewSelection) -> Result<(), Error> {
        const CALL: &str = "notify an editor view of the selection";
        let instance = self.bound.live(CALL)?;
        let (view, table) = Self::parts(&instance, CALL)?;
        let function = { table.notifySelection }
            .ok_or_else(|| Error::malformed(CALL, "the editor view has no notifySelection"))?;
        let range = range_raw(CALL, selection.time_range)?;
        let (regions, sequences) = {
            let tables = instance.record.tables.lock();
            let regions = selection
                .regions
                .iter()
                .map(|id| {
                    tables
                        .regions
                        .live(*id)
                        .map(|(_, entry)| from_raw(entry.plugin_ref))
                        .ok_or_else(|| {
                            Error::new(
                                ErrorKind::NotFound,
                                CALL,
                                format_args!(
                                    "the controller holds no playback region {}",
                                    id.get()
                                ),
                            )
                        })
                })
                .collect::<Result<Vec<sys::ARAPlaybackRegionRef>, _>>()?;
            let sequences = selection
                .sequences
                .iter()
                .map(|id| {
                    tables
                        .sequences
                        .live(*id)
                        .map(|(_, entry)| from_raw(entry.plugin_ref))
                        .ok_or_else(|| {
                            Error::new(
                                ErrorKind::NotFound,
                                CALL,
                                format_args!(
                                    "the controller holds no region sequence {}",
                                    id.get()
                                ),
                            )
                        })
                })
                .collect::<Result<Vec<sys::ARARegionSequenceRef>, _>>()?;
            (regions, sequences)
        };
        let raw = sys::ARAViewSelection {
            structSize: size_of::<sys::ARAViewSelection>(),
            playbackRegionRefsCount: regions.len(),
            playbackRegionRefs: array_ptr(&regions),
            regionSequenceRefsCount: sequences.len(),
            regionSequenceRefs: array_ptr(&sequences),
            timeRange: range_ptr(&range),
        };
        instance.record.call(CALL, || {
            // SAFETY: the plug-in's function with the view ref it gave; the selection and the arrays it points
            // to live through the call, and the plug-in copies what it keeps ("the data is only valid during
            // the call").
            unsafe { function(from_raw(view), &raw const raw) }
        })
    }

    /// `notifyHideRegionSequences`: the sequences the editor hides; it un-hides what was hidden before.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for a sequence the controller does not hold,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn notify_hide_sequences(&mut self, sequences: &[RegionSequenceId]) -> Result<(), Error> {
        const CALL: &str = "notify an editor view of the hidden region sequences";
        let instance = self.bound.live(CALL)?;
        let (view, table) = Self::parts(&instance, CALL)?;
        let function = { table.notifyHideRegionSequences }.ok_or_else(|| {
            Error::malformed(CALL, "the editor view has no notifyHideRegionSequences")
        })?;
        let refs = {
            let tables = instance.record.tables.lock();
            sequences
                .iter()
                .map(|id| {
                    tables
                        .sequences
                        .live(*id)
                        .map(|(_, entry)| from_raw(entry.plugin_ref))
                        .ok_or_else(|| {
                            Error::new(
                                ErrorKind::NotFound,
                                CALL,
                                format_args!(
                                    "the controller holds no region sequence {}",
                                    id.get()
                                ),
                            )
                        })
                })
                .collect::<Result<Vec<sys::ARARegionSequenceRef>, _>>()?
        };
        instance.record.call(CALL, || {
            // SAFETY: as for `notify_selection`.
            unsafe { function(from_raw(view), refs.len(), array_ptr(&refs)) }
        })
    }
}

/// Refuses a region call when the renderer holds the other kind.
fn refuse_mix(
    instance: &Instance,
    call: &'static str,
    other: impl FnOnce(&Memberships) -> bool,
    held: &str,
) -> Result<(), Error> {
    if other(&instance.members.lock()) {
        Err(Error::invalid(
            call,
            format_args!(
                "the editor renderer holds {held}: playback regions and region sequences are not mixed on one instance"
            ),
        ))
    } else {
        Ok(())
    }
}

/// Finds the live region `id` and records the membership (and the count that makes its destroy `Busy`).
fn take_region(
    instance: &Instance,
    id: PlaybackRegionId,
    call: &'static str,
    list: fn(&mut Memberships) -> &mut Vec<Handle>,
) -> Result<(Handle, usize), Error> {
    let mut tables = instance.record.tables.lock();
    let (handle, entry) = tables.regions.live(id).ok_or_else(|| {
        Error::new(
            ErrorKind::NotFound,
            call,
            format_args!("the controller holds no playback region {}", id.get()),
        )
    })?;
    let region = entry.plugin_ref;
    let mut members = instance.members.lock();
    let held = list(&mut members);
    if held.contains(&handle) {
        return Err(Error::invalid(
            call,
            "the renderer holds the region already",
        ));
    }
    held.push(handle);
    drop(members);
    if let Some(entry) = tables.regions.get_mut(handle) {
        entry.meta.members += 1;
    }
    Ok((handle, region))
}

/// The region `id` when the renderer holds it.
fn held_region(
    instance: &Instance,
    id: PlaybackRegionId,
    call: &'static str,
    list: fn(&Memberships) -> &Vec<Handle>,
) -> Result<(Handle, usize), Error> {
    let tables = instance.record.tables.lock();
    let (handle, entry) = tables.regions.live(id).ok_or_else(|| {
        Error::new(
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
    let mut tables = instance.record.tables.lock();
    let mut members = instance.members.lock();
    let held = list(&mut members);
    if let Some(at) = held.iter().position(|h| *h == handle) {
        held.swap_remove(at);
        drop(members);
        if let Some(entry) = tables.regions.get_mut(handle) {
            entry.meta.members = entry.meta.members.saturating_sub(1);
        }
    }
}

fn give_back_sequence(instance: &Instance, handle: Handle) {
    let mut tables = instance.record.tables.lock();
    let mut members = instance.members.lock();
    if let Some(at) = members.editor_sequences.iter().position(|h| *h == handle) {
        members.editor_sequences.swap_remove(at);
        drop(members);
        if let Some(entry) = tables.sequences.get_mut(handle) {
            entry.meta.members = entry.meta.members.saturating_sub(1);
        }
    }
}

/// Checks that the factory a plug-in instance gave is the one the controller was made from: "must be equal"
/// (`ARACLAP.h` line 79, `ARAVST3.h` line 111).
///
/// # Safety
///
/// `given` is null or the `ARAFactory` the plug-in gave, valid for the call.
#[cfg(any(feature = "clap", feature = "vst3"))]
pub(crate) unsafe fn check_factory(
    document: &DocumentController,
    given: *const sys::ARAFactory,
    call: &'static str,
) -> Result<(), Error> {
    if given.is_null() {
        return Err(Error::malformed(
            call,
            "the plug-in's get_factory answered null",
        ));
    }
    // SAFETY: the plug-in's factory has at least the first revision's size, which holds `factoryID`; the
    // struct is packed, so the pointer is read unaligned.
    let id = unsafe { (&raw const (*given).factoryID).read_unaligned() };
    if id.is_null() {
        return Err(Error::malformed(call, "the plug-in's factoryID is null"));
    }
    // SAFETY: a non-null `factoryID` is a NUL-terminated string valid as long as the factory.
    let id = unsafe { std::ffi::CStr::from_ptr(id) };
    if id.to_bytes() == document.record.factory.factory_id().as_bytes() {
        Ok(())
    } else {
        Err(Error::malformed(
            call,
            format_args!(
                "the plug-in instance's factory {id:?} is not the controller's {:?}",
                document.record.factory.factory_id()
            ),
        ))
    }
}

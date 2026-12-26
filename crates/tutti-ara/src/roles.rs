mod editor_view;
mod renderer;

pub use editor_view::{EditorView, ViewSelection};
pub use renderer::{EditorRenderer, PlaybackRenderer};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;

use crate::controller::DocumentController;
use crate::controller_state::{ControllerState, read_versioned, to_raw};
use crate::error::{Error, ErrorKind};
use crate::factory::Companion;
use crate::table::Handle;

bitflags::bitflags! {
    /// What a plug-in instance is for (`ARAPlugInInstanceRoleFlags`).
    ///
    /// One plug-in can be loaded several times over one document. An instance may play some of the
    /// regions, help its editor window preview them, and show that window. A *bind* says which of
    /// these an instance does, with two sets: the **known** roles ("all roles that the host
    /// considered in its implementation and will explicitly assign to some plug-in instance(s)")
    /// and the **assigned** ones, those of this instance.
    ///
    /// There is no default for `known`: claiming a role your application never assigns makes a
    /// plug-in withhold the interface of a role that is not assigned.
    ///
    /// # Examples
    ///
    /// An application with no editor preview, which gives its one instance playback and the window:
    ///
    /// ```
    /// use tutti_ara::Roles;
    ///
    /// let known = Roles::PLAYBACK_RENDERER | Roles::EDITOR_VIEW;
    /// let assigned = known;
    /// assert!(known.contains(assigned));
    /// assert!(!assigned.contains(Roles::EDITOR_RENDERER));
    /// ```
    ///
    /// # What is checked
    ///
    /// The plug-in enables an interface when its role is not known or is assigned. The bind
    /// therefore refuses ([`Malformed`](ErrorKind::Malformed)) an assigned role whose interface is
    /// null, and a known role that is not assigned whose interface is not null. An interface of a
    /// role you did not call known is accepted and unused.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Roles: i32 {
        /// Renders the playback regions it is given (`kARAPlaybackRendererRole`).
        const PLAYBACK_RENDERER = 1 << 0;
        /// Renders for the plug-in's editor, which may show regions or whole sequences
        /// (`kARAEditorRendererRole`).
        const EDITOR_RENDERER = 1 << 1;
        /// The plug-in's editor view, told what is selected (`kARAEditorViewRole`).
        const EDITOR_VIEW = 1 << 2;
    }
}

/// The interfaces and refs the plug-in gave for an instance: a copy of each interface table, of the
/// part its `structSize` covers.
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

/// The kept value a plug-in instance keeps: a hold on the controller, the instance's interfaces and
/// the regions and sequences it names. Dropping it (the glue's format crate does, with the plug-in)
/// clears the memberships and releases the hold. A plug-in that lives on, as an Audio Unit does for
/// a moment, has them taken off it first (`Instance::take_from_renderers`).
pub(crate) struct Instance {
    state: Arc<ControllerState>,
    /// The hold on the controller was given back.
    released: AtomicBool,
    /// Set once the plug-in answered the bind.
    extension: OnceLock<Extension>,
    members: Mutex<Memberships>,
}

// SAFETY: the refs and interface tables in `extension` are the plug-in's, which ARA lets any thread hold; they
// are called only on the controller's thread: by `ExtensionInstance`'s views, which are `!Send`, and by the drop of what
// an Audio Unit keeps, whose plugin is `!Send`. Everything else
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
            let mut tables = self.state.tables.lock();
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
            self.state.release();
        }
    }
}

/// A bind in progress, made by the glue before it calls the plug-in: the checks that need no
/// plug-in are done and the controller is kept. The glue stores [`value`](Self::value) in the
/// plug-in (which refuses a plug-in that has been used), calls the plug-in's bind with
/// [`controller_ref`](Self::controller_ref), and gives the extension instance it answered to
/// [`finish`](Self::finish).
pub(crate) struct Bind {
    instance: Arc<Instance>,
    companion: Companion,
    plugin: u64,
    assigned: Roles,
}

impl Bind {
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for `assigned` that is not inside `known` and for
    /// a controller made for the other companion API, [`Gone`](ErrorKind::Gone) for a closing
    /// controller.
    pub(crate) fn new(
        document: &DocumentController,
        companion: Companion,
        plugin: u64,
        known: Roles,
        assigned: Roles,
    ) -> Result<Self, Error> {
        const CALL: &str = "bind a plug-in instance";
        let state = &document.state;
        if !known.contains(assigned) {
            return Err(Error::invalid(
                CALL,
                format_args!(
                    "the assigned roles {assigned:?} are not inside the known roles {known:?}"
                ),
            ));
        }
        let made_for = state.factory.info().companion();
        if made_for != companion {
            return Err(Error::invalid(
                CALL,
                format_args!(
                    "the controller was made for {made_for:?} and this plug-in is of the other companion API"
                ),
            ));
        }
        state.ensure_open(CALL)?;
        state.lifetime.add_holder();
        Ok(Self {
            companion,
            plugin,
            assigned,
            instance: Arc::new(Instance {
                state: Arc::clone(state),
                released: AtomicBool::new(false),
                extension: OnceLock::new(),
                members: Mutex::new_initialized(Memberships::default()),
            }),
        })
    }

    /// The plug-in's document controller ref, which its bind takes.
    pub(crate) fn controller_ref(&self) -> Result<sys::ARADocumentControllerRef, Error> {
        self.instance
            .state
            .instance("bind a plug-in instance")
            .map(|plugin| plugin.controller)
    }

    /// Runs the plug-in's bind call under the controller's panic guard.
    pub(crate) fn call<R>(&self, body: impl FnOnce() -> R) -> Result<R, Error> {
        self.instance.state.call("bind a plug-in instance", body)
    }

    /// The plug-in has only the bind without roles, which gives it every one.
    #[cfg(all(feature = "au", target_os = "macos"))]
    pub(crate) fn assign_every_role(&mut self) {
        self.assigned = Roles::all();
    }

    /// The value the plug-in instance keeps.
    #[cfg(any(feature = "clap", feature = "vst3", test))]
    pub(crate) fn value(&self) -> Box<dyn std::any::Any + Send> {
        Box::new(self.instance())
    }

    pub(crate) fn instance(&self) -> Arc<Instance> {
        Arc::clone(&self.instance)
    }

    /// Gives the hold on the controller back: the plug-in was not bound.
    pub(crate) fn abandon(self) {
        self.instance.release_hold();
    }

    /// Reads the plug-in's answer and gives the handle. On an error the hold on the controller is
    /// given back at once (the value the plug-in keeps then holds nothing).
    pub(crate) fn finish(
        self,
        known: Roles,
        extension: *const sys::ARAPlugInExtensionInstance,
    ) -> Result<ExtensionInstance, Error> {
        match read_extension(extension, known, self.assigned) {
            Ok(read) => {
                let _ = self.instance.extension.set(read);
                Ok(ExtensionInstance {
                    instance: Arc::downgrade(&self.instance),
                    assigned: self.assigned,
                    companion: self.companion,
                    plugin: self.plugin,
                    #[cfg(feature = "vst3")]
                    deprecated_entry: false,
                    _not_send: std::ptr::null(),
                })
            }
            Err(error) => {
                self.instance.release_hold();
                Err(error)
            }
        }
    }
}

const READ_CALL: &str = "bind a plug-in instance";

fn read_extension(
    extension: *const sys::ARAPlugInExtensionInstance,
    known: Roles,
    assigned: Roles,
) -> Result<Extension, Error> {
    if extension.is_null() {
        return Err(Error::in_call(
            ErrorKind::Refused,
            READ_CALL,
            "the plug-in answered null for the bind",
        ));
    }
    // SAFETY: the plug-in's answer is non-null; `structSize` is its first field.
    let size = unsafe { extension.cast::<usize>().read_unaligned() };
    if size < sys::kARAPlugInExtensionInstanceMinSize {
        return Err(Error::malformed(
            READ_CALL,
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
                READ_CALL,
                format_args!("the {name} role is assigned and its interface is null"),
            )),
            (false, true, false) => Err(Error::malformed(
                READ_CALL,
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
    let playback = if playback {
        // SAFETY: the role's interface was checked non-null, and it is the plug-in's: `structSize` first and
        // that many bytes readable.
        Some(unsafe { read_playback_renderer(&instance) }?)
    } else {
        None
    };
    let editor_renderer = if editor {
        // SAFETY: as above.
        Some(unsafe { read_editor_renderer(&instance) }?)
    } else {
        None
    };
    let editor_view = if view {
        // SAFETY: as above.
        Some(unsafe { read_editor_view(&instance) }?)
    } else {
        None
    };
    Ok(Extension {
        playback,
        editor_renderer,
        editor_view,
    })
}

/// A role interface of the plug-in's, as far as its `structSize` covers it.
///
/// # Safety
///
/// `interface` is non-null, with its `structSize` first and that many bytes readable.
unsafe fn read_interface<T: sys::Versioned>(interface: *const T) -> T {
    // SAFETY: the caller's contract.
    unsafe {
        let size = interface.cast::<usize>().read_unaligned();
        read_versioned(interface, size)
    }
}

fn missing(role: &str, function: &str) -> Error {
    Error::malformed(
        READ_CALL,
        format_args!("the {role} interface has no {function}"),
    )
}

/// The playback renderer's ref and interface.
///
/// # Safety
///
/// `instance.playbackRendererInterface` meets [`read_interface`]'s contract.
unsafe fn read_playback_renderer(
    instance: &sys::ARAPlugInExtensionInstance,
) -> Result<(usize, sys::ARAPlaybackRendererInterface), Error> {
    // SAFETY: the caller's contract.
    let table = unsafe { read_interface({ instance.playbackRendererInterface }) };
    if { table.addPlaybackRegion }.is_none() {
        return Err(missing("playback renderer", "addPlaybackRegion"));
    }
    if { table.removePlaybackRegion }.is_none() {
        return Err(missing("playback renderer", "removePlaybackRegion"));
    }
    Ok((to_raw({ instance.playbackRendererRef }), table))
}

/// The editor renderer's ref and interface.
///
/// # Safety
///
/// `instance.editorRendererInterface` meets [`read_interface`]'s contract.
unsafe fn read_editor_renderer(
    instance: &sys::ARAPlugInExtensionInstance,
) -> Result<(usize, sys::ARAEditorRendererInterface), Error> {
    // SAFETY: the caller's contract.
    let table = unsafe { read_interface({ instance.editorRendererInterface }) };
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
    Ok((to_raw({ instance.editorRendererRef }), table))
}

/// The editor view's ref and interface.
///
/// # Safety
///
/// `instance.editorViewInterface` meets [`read_interface`]'s contract.
unsafe fn read_editor_view(
    instance: &sys::ARAPlugInExtensionInstance,
) -> Result<(usize, sys::ARAEditorViewInterface), Error> {
    // SAFETY: the caller's contract.
    let table = unsafe { read_interface({ instance.editorViewInterface }) };
    if { table.notifySelection }.is_none() {
        return Err(missing("editor view", "notifySelection"));
    }
    if { table.notifyHideRegionSequences }.is_none() {
        return Err(missing("editor view", "notifyHideRegionSequences"));
    }
    Ok((to_raw({ instance.editorViewRef }), table))
}

/// The ARA side of one plug-in instance, once it is bound to a [`DocumentController`].
///
/// It is how you say which parts of the document the instance works on, one view per [role](Roles).
/// The `bind` of the `clap`, `vst3` or `au` module makes it (each behind its feature).
///
/// It is `!Send` (the views call the plug-in on the controller's thread) and holds the instance
/// weakly: once the plug-in instance is destroyed (its format crate drops the kept value) every
/// role call answers [`Gone`](ErrorKind::Gone). The controller cannot be closed while the instance
/// lives.
///
/// It records which plug-in it was made for, the companion API included: the `playback_renderer`
/// functions refuse any other.
///
/// Destroying the plug-in clears what the instance was given, so "the host is not required to
/// remove the playback regions before destroying the plug-in" (`ARAInterface.h` line 3498). Until
/// then, a region or sequence it was given cannot be destroyed ([`Busy`](ErrorKind::Busy)) before
/// it is removed again.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::{Error, ExtensionInstance, PlaybackRegionId, ViewSelection};
///
/// fn show(bound: &mut ExtensionInstance, chorus: PlaybackRegionId) -> Result<(), Error> {
///     if let Some(mut preview) = bound.editor_renderer() {
///         preview.add_region(chorus)?;
///     }
///     if let Some(mut view) = bound.editor_view() {
///         view.notify_selection(&ViewSelection::new().with_regions([chorus]))?;
///     }
///     Ok(())
/// }
/// ```
pub struct ExtensionInstance {
    instance: Weak<Instance>,
    assigned: Roles,
    /// The companion API of the plug-in, and its format crate's instance id: the format crates
    /// number their instances alike, so the id names a plug-in only within its companion API.
    companion: Companion,
    plugin: u64,
    /// The bind went through VST 3's deprecated entry point.
    #[cfg(feature = "vst3")]
    pub(crate) deprecated_entry: bool,
    _not_send: *const (),
}

impl std::fmt::Debug for ExtensionInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtensionInstance")
            .field("companion", &self.companion)
            .field("assigned", &self.assigned)
            .finish_non_exhaustive()
    }
}

impl ExtensionInstance {
    /// Returns the roles this instance was assigned.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_ara::{ExtensionInstance, Roles};
    ///
    /// fn has_window(bound: &ExtensionInstance) -> bool {
    ///     bound.assigned().contains(Roles::EDITOR_VIEW)
    /// }
    /// ```
    #[must_use]
    pub fn assigned(&self) -> Roles {
        self.assigned
    }

    /// The companion API of the plug-in this was made for.
    #[cfg(feature = "vst3")]
    pub(crate) fn companion(&self) -> Companion {
        self.companion
    }

    /// Returns the editor renderer view, `None` when the role was not assigned.
    ///
    /// It may be used while the plug-in is active. See [`ExtensionInstance`] for an example.
    pub fn editor_renderer(&mut self) -> Option<EditorRenderer<'_>> {
        self.assigned
            .contains(Roles::EDITOR_RENDERER)
            .then_some(EditorRenderer { bound: self })
    }

    /// Returns the editor view, `None` when the role was not assigned.
    ///
    /// See [`ExtensionInstance`] for an example.
    pub fn editor_view(&mut self) -> Option<EditorView<'_>> {
        self.assigned
            .contains(Roles::EDITOR_VIEW)
            .then_some(EditorView { bound: self })
    }

    fn live(&self, call: &'static str) -> Result<Arc<Instance>, Error> {
        let instance = self.instance.upgrade().ok_or_else(|| {
            Error::in_call(
                ErrorKind::Gone,
                call,
                "the plug-in instance this was bound to has been destroyed",
            )
        })?;
        instance.state.ensure_open(call)?;
        Ok(instance)
    }
}

/// Checks that the factory a plug-in instance gave is the one the controller was made from: "must
/// be equal" (`ARACLAP.h` line 79, `ARAVST3.h` line 111).
///
/// # Safety
///
/// `given` is null or the `ARAFactory` the plug-in gave, valid for the call.
#[cfg(any(
    feature = "clap",
    feature = "vst3",
    all(feature = "au", target_os = "macos")
))]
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
    if id.to_bytes() == document.state.factory.info().factory_id().as_bytes() {
        Ok(())
    } else {
        Err(Error::malformed(
            call,
            format_args!(
                "the plug-in instance's factory {id:?} is not the controller's {:?}",
                document.state.factory.info().factory_id()
            ),
        ))
    }
}

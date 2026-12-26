//! Making a plugin: the factory's `create_plugin` and the plugin's `init`.

use super::descriptor::{Descriptor, read_descriptor};
use super::states::Inactive;
use super::{Inner, InstanceId, Plugin, PluginPtr};
use crate::callbacks::{HostHandle, MainState};
use crate::entry::Entry;
use crate::error::{Error, ErrorKind};
use crate::ext::Extensions;
use crate::ext::MAX_ITEMS;
use crate::ext::gui::GuiSlot;
use crate::ext::track_info::TrackInfo;
use crate::host::{Host, MAX_LOG_CAPACITY};
use crate::host_state::HostState;
use crate::logs::Logs;
use crate::process::Flusher;
use clap_sys::factory::plugin_factory::clap_plugin_factory;
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use std::ffi::{CStr, c_char};
use std::ptr::NonNull;
use std::sync::Arc;

/// Whether a descriptor of `factory` has the id `id`. The ids are compared as bytes, so a
/// descriptor that [`read_descriptor`] refuses still counts.
///
/// # Safety
///
/// `factory` is a plugin factory of a loaded library.
unsafe fn has_plugin(factory: NonNull<clap_plugin_factory>, id: &CStr) -> bool {
    // SAFETY: the caller's contract.
    let vtable = unsafe { factory.as_ref() };
    let (Some(count), Some(get)) = (vtable.get_plugin_count, vtable.get_plugin_descriptor) else {
        return false;
    };
    // SAFETY: the factory's own functions with its own pointer; CLAP makes them thread-safe.
    let count = unsafe { count(factory.as_ptr()) };
    // A count above what a host lists is as broken as a factory with no count: it lists nothing.
    count <= MAX_ITEMS
        && (0..count).any(|index| {
            // SAFETY: as above; the descriptor is null or a static of the library.
            let descriptor = unsafe { get(factory.as_ptr(), index).as_ref() };
            descriptor.is_some_and(|d| {
                // SAFETY: a descriptor's id is null or a NUL-terminated static of the library.
                !d.id.is_null() && unsafe { CStr::from_ptr(d.id) } == id
            })
        })
}

/// The factory's `create_plugin`.
type CreateFn = unsafe extern "C" fn(
    *const clap_plugin_factory,
    *const clap_host,
    *const c_char,
) -> *const clap_plugin;

/// Asks the factory for the plugin `id`, made for the host `block`.
///
/// # Safety
///
/// `create` is the `create_plugin` of `factory`, a plugin factory of a loaded library, and `block`
/// outlives the plugin.
unsafe fn new_plugin(
    factory: NonNull<clap_plugin_factory>,
    create: CreateFn,
    block: &HostHandle,
    id: &CStr,
) -> Result<PluginPtr, Error> {
    // SAFETY: CLAP makes `create_plugin` thread-safe; the host block outlives the plugin (the caller's
    // contract) and `id` is NUL-terminated.
    let raw = unsafe { create(factory.as_ptr(), block.clap_host(), id.as_ptr()) };
    if let Some(plugin) = NonNull::new(raw.cast_mut()).map(PluginPtr) {
        return Ok(plugin);
    }
    // CLAP answers null both for an id the factory does not have and for a plugin it could not make.
    // SAFETY: the caller's contract.
    if !unsafe { has_plugin(factory, id) } {
        return Err(Error::new(
            ErrorKind::NotFound,
            "create the plugin",
            "the factory has no plugin with this id",
        ));
    }
    Err(Error::new(
        ErrorKind::Refused,
        "create the plugin",
        "the factory refused to create the plugin",
    ))
}

/// The plugin's `init`, then its descriptor. A plugin that fails either is destroyed here.
///
/// # Safety
///
/// `plugin` was just made by its factory, this is its main thread and nothing else calls it.
unsafe fn init_plugin(plugin: PluginPtr) -> Result<Descriptor, Error> {
    let init = || {
        let error = |kind, what| Error::new(kind, "create the plugin", what);
        let Some(init) = plugin.get().init else {
            return Err(error(ErrorKind::Malformed, "the plugin has no init"));
        };
        // SAFETY: the plugin's own `init`, on the main thread, right after creation.
        if !unsafe { init(plugin.0.as_ptr()) } {
            return Err(error(
                ErrorKind::Refused,
                "the plugin's init returned false",
            ));
        }
        // SAFETY: `desc` is the plugin's descriptor, valid while the plugin lives.
        unsafe { read_descriptor(plugin.get().desc) }?
            .ok_or_else(|| error(ErrorKind::Malformed, "the plugin has no descriptor"))
    };
    let descriptor = init();
    if descriptor.is_err()
        && let Some(destroy) = plugin.get().destroy
    {
        // SAFETY: the plugin's own `destroy`, once, with no call outstanding.
        unsafe { destroy(plugin.0.as_ptr()) };
    }
    descriptor
}

impl Plugin<Inactive> {
    /// Makes a plugin: the factory's `create_plugin` and the plugin's `init`.
    pub(crate) fn create(
        entry: &Entry,
        factory: NonNull<clap_plugin_factory>,
        host: &Host,
        plugin_id: &str,
        track_info: Option<TrackInfo>,
    ) -> Result<Self, Error> {
        let fail = |kind, what| Error::new(kind, "create the plugin", what);
        let id = std::ffi::CString::new(plugin_id).map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "create the plugin",
                "the plugin id holds a NUL byte",
                e,
            )
        })?;
        if !host.main.thread().is_current() {
            return Err(fail(
                ErrorKind::WrongThread,
                "not on the host's main thread",
            ));
        }
        // SAFETY: the factory lives as long as the entry, which the caller borrows.
        let Some(create) = (unsafe { factory.as_ref() }).create_plugin else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "create the plugin",
                "the factory has no create_plugin",
            ));
        };
        let stored = track_info.as_ref().map(TrackInfo::to_c).transpose()?;
        let (flusher, flush_refused) = Flusher::new(host.flush_capacity).map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "create the plugin",
                "the flush capacity needs more memory than there is",
                e,
            )
        })?;
        let main = MainState::new(host.command_capacity(), stored);
        if host.log_capacity() > MAX_LOG_CAPACITY {
            return Err(fail(
                ErrorKind::InvalidInput,
                "the log capacity is above MAX_LOG_CAPACITY",
            ));
        }
        let (log, receiver) = tutti_rt_log::channel(host.log_capacity());
        #[cfg_attr(not(feature = "unstable-drafts"), allow(unused_mut))]
        let mut host_state = HostState::new(InstanceId::next(), host.main.thread(), log);
        #[cfg(feature = "unstable-drafts")]
        {
            host_state.scratch = host
                .scratch
                .clone()
                .map(crate::ext::scratch_memory::ScratchReservation::new);
        }
        let host_state = Arc::new(host_state);
        let logs = Arc::new(Logs::new(receiver, Arc::clone(&host_state)));
        let block = HostHandle::new(host, Arc::clone(&host_state), main);
        // From here the plugin may log: every failure carries what it did.
        let failed = |error: Error| error.with_logs(&logs);
        // SAFETY: `create` is this factory's `create_plugin`, and the host block outlives the plugin (it is
        // dropped after `destroy`).
        let plugin = unsafe { new_plugin(factory, create, &block, &id) }.map_err(failed)?;
        // SAFETY: the plugin was made just above, on this, its main thread, and nothing else has it.
        let descriptor = unsafe { init_plugin(plugin) }.map_err(failed)?;
        Ok(Self::wrap(Box::new(Inner {
            plugin,
            extensions: Extensions::lookup(plugin),
            descriptor,
            host_state,
            logs,
            activation: None,
            flusher,
            flush_refused,
            gui: GuiSlot::default(),
            #[cfg(feature = "unstable-drafts")]
            mini_curve_observed: false,
            #[cfg(feature = "unstable-drafts")]
            transition: None,
            kept: None,
            host: block,
            entry: entry.clone(),
        })))
    }
}

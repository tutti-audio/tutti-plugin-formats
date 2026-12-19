//! `thread-pool.h`: the host's threads running a plugin's tasks during `process`.
//!
//! The plugin's side, `exec`, is called by the binding inside the host's `request_exec`; the app implements the
//! host's side, [`HostThreadPool`], and registers it with
//! [`Host::offer_thread_pool`](crate::host::Host::offer_thread_pool).

use clap_sys::ext::thread_pool::{CLAP_EXT_THREAD_POOL, clap_plugin_thread_pool};
use clap_sys::plugin::clap_plugin;

use crate::ext::View;
use crate::plugin::{InstanceId, PluginPtr};

/// The app's threads, running the tasks a plugin asks for from inside its `process` (`clap_host_thread_pool`).
///
/// Offered to a plugin by [`Host::offer_thread_pool`](crate::host::Host::offer_thread_pool); it is called on the audio
/// thread, so it must not allocate, lock or wait beyond what the hand-off to its threads takes (CLAP warns that
/// a pool may break hard real-time rules).
///
/// The binding checks CLAP's conditions before it calls the pool, and answers the plugin `false` without
/// calling it when one fails: the calling thread holds the plugin's audio-thread role inside `process`, no
/// other `request_exec` of this plugin is running, and the call is not from one of its own tasks.
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::thread_pool::HostThreadPool;
/// use tutti_clap::plugin::InstanceId;
///
/// /// Runs the tasks on the calling thread, in order.
/// struct Inline;
///
/// impl HostThreadPool for Inline {
///     fn request_exec(&self, _plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
///         (0..tasks).for_each(task);
///         true
///     }
/// }
/// ```
pub trait HostThreadPool: Send + Sync {
    /// Runs `task(0..tasks)`, each index exactly once and on any of the app's threads, and returns when all
    /// are done: true, or `false` if the pool rejected the request.
    ///
    /// `task` is the plugin's `exec`, run under the panic guard. The binding counts the tasks that
    /// completed and answers the plugin false if fewer than `tasks` did, whatever this returns, and it ignores
    /// an index outside `0..tasks`. It does not detect an index run twice: that is a bug against this
    /// contract, which the count can hide.
    fn request_exec(&self, plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool;
}

/// The plugin's thread-pool hook (`clap_plugin_thread_pool`), handed to the host's `request_exec`.
///
/// It is `Send + Sync`: the host's pool runs `exec` on its own threads, which CLAP allows (`[thread-safe]`).
pub(crate) struct PluginThreadPool {
    plugin: PluginPtr,
    ext: &'static clap_plugin_thread_pool,
}

impl PluginThreadPool {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        let view =
            View::<'static, clap_plugin_thread_pool>::lookup(plugin, &[CLAP_EXT_THREAD_POOL])?;
        Some(Self {
            plugin: view.plugin_ptr(),
            ext: view.ext(),
        })
    }

    /// Runs task `index` (`exec`), on the thread that calls it.
    pub(crate) fn exec(&self, index: u32) -> bool {
        let Some(exec) = self.ext.exec else {
            return false;
        };
        let plugin: *const clap_plugin = self.plugin.0.as_ptr();
        // SAFETY: the plugin's own function, called by the host's pool inside the host's `request_exec`,
        // which only a `process` of this plugin makes while its caller holds the role.
        unsafe { exec(plugin, index) };
        true
    }
}

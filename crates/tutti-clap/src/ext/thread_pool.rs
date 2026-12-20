//! `thread-pool.h`: the host's threads running a plugin's tasks during `process`.
//!
//! A plugin that can split its work into independent tasks asks the host to run them on the host's own
//! threads, so it does not start threads of its own. This extension is host-side only: the app implements
//! [`HostThreadPool`] and registers it with [`Host::offer_thread_pool`](crate::host::Host::offer_thread_pool).
//! The plugin's side, `exec`, is called by the binding inside the host's `request_exec`; the crate has no
//! public view of it.
//!
//! # Using it
//!
//! 1. Implement [`HostThreadPool::request_exec`]: run `task(i)` for each `i` in `0..tasks`, on any of the app's
//!    threads, and return when all of them have returned.
//! 2. Register the pool with [`Host::offer_thread_pool`](crate::host::Host::offer_thread_pool) before the plugins
//!    are made. A plugin that asks for tasks from `process` then calls the pool on the audio thread.
//!
//! # What the host must do
//!
//! There is no [`HostExtensions`](crate::host::HostExtensions) flag and nothing to re-read: the duty is the
//! trait's. The pool runs on the audio thread, so it takes no lock, allocates nothing and waits only on the
//! hand-off to its own threads (thread-pool.h warns that a pool may break hard real-time rules). The binding
//! answers the plugin `false`, without calling the pool, when the calling thread does not hold the plugin's
//! audio-thread role, when another `request_exec` of the plugin is running, or when the call comes from one of
//! its own tasks.
//!
//! # Examples
//!
//! A pool that runs the tasks on the calling thread:
//!
//! ```
//! use tutti_clap::ext::thread_pool::HostThreadPool;
//! use tutti_clap::host::{Host, HostInfo};
//! use tutti_clap::plugin::InstanceId;
//! use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
//!
//! struct Inline;
//!
//! impl HostThreadPool for Inline {
//!     fn request_exec(&self, _plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
//!         (0..tasks).for_each(task);
//!         true
//!     }
//! }
//!
//! // SAFETY: this example's thread stands in for the main thread.
//! let main = unsafe { MainThreadMarker::new_unchecked() };
//! let host = Host::new(main, &HostInfo::new("my-host", "0.1"))
//!     .expect("a host with plain strings")
//!     .offer_thread_pool(Inline);
//! # let _ = host;
//! ```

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

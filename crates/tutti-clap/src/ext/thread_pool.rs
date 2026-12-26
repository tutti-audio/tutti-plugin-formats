use clap_sys::ext::thread_pool::{CLAP_EXT_THREAD_POOL, clap_plugin_thread_pool};
use clap_sys::plugin::clap_plugin;

use crate::ext::View;
use crate::plugin::{InstanceId, PluginPtr};

/// The app's threads, running the tasks a plugin asks for from inside its `process`
/// (`clap_host_thread_pool`).
///
/// Offered to a plugin by [`Host::with_thread_pool`](crate::Host::with_thread_pool); it is called
/// on the audio thread, so it must not allocate, lock or wait beyond what the hand-off to its
/// threads takes (CLAP warns that a pool may break hard real-time rules).
///
/// The binding checks CLAP's conditions before it calls the pool, and answers the plugin `false`
/// without calling it when one fails: the calling thread holds the plugin's audio-thread role
/// inside `process`, no other `request_exec` of this plugin is running, and the call is not from
/// one of its own tasks.
///
/// # Examples
///
/// ```
/// use tutti_clap::HostThreadPool;
/// use tutti_clap::InstanceId;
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
///
/// A plugin with much to compute in one block, such as one voice per note, hands the work to these
/// threads. The user notices that it uses more than one processor core.
///
/// # Using it
///
/// A plugin that can split its work into independent tasks asks for the host's threads, so it
/// starts none of its own. This is host-side only: implement [`request_exec`](Self::request_exec)
/// and register the pool with [`Host::with_thread_pool`](crate::Host::with_thread_pool) before the
/// plugins are made. The plugin's side, `exec`, is called by the binding inside `request_exec`; the
/// crate has no public view of it.
///
/// # What the host must do
///
/// There is no [`HostExtensions`](crate::HostExtensions) flag and nothing to re-read: the duty is
/// the trait's. The pool takes no lock, allocates nothing and waits only on the hand-off to its own
/// threads (thread-pool.h warns that a pool may break hard real-time rules).
///
/// A host with a pool:
///
/// ```
/// use tutti_clap::HostThreadPool;
/// use tutti_clap::Host;
/// use tutti_clap::InstanceId;
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
///
/// struct Inline;
///
/// impl HostThreadPool for Inline {
///     fn request_exec(&self, _plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
///         (0..tasks).for_each(task);
///         true
///     }
/// }
///
/// // SAFETY: this example's thread stands in for the main thread.
/// let main = unsafe { MainThreadMarker::new_unchecked() };
/// let host = Host::new(main, "my-host", "0.1")
///     .expect("a host with plain strings")
///     .with_thread_pool(Inline);
/// # let _ = host;
/// ```
pub trait HostThreadPool: Send + Sync {
    /// Runs `task(0..tasks)`, each index exactly once and on any of the app's threads, and returns
    /// when all are done: true, or `false` if the pool rejected the request.
    ///
    /// `task` is the plugin's `exec`, run under the panic guard. The binding counts the tasks that
    /// completed and answers the plugin false if fewer than `tasks` did, whatever this returns, and
    /// it ignores an index outside `0..tasks`. It does not detect an index run twice: that is a bug
    /// against this contract, which the count can hide.
    fn request_exec(&self, plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool;
}

/// The plugin's thread-pool hook (`clap_plugin_thread_pool`), handed to the host's `request_exec`.
///
/// It is `Send + Sync`: the host's pool runs `exec` on its own threads, which CLAP allows
/// (`[thread-safe]`).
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

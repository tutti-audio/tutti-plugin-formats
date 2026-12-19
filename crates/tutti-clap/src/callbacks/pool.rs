//! `clap_host_thread_pool`: runs a plugin's `exec` tasks on the app's threads, after CLAP's conditions.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};

use clap_sys::ext::thread_pool::clap_host_thread_pool;
use clap_sys::host::clap_host;

use super::block;
use crate::ext::thread_pool::PluginThreadPool;
use crate::plugin::PluginPtr;
use crate::shared::Shared;

pub(super) static THREAD_POOL: clap_host_thread_pool = clap_host_thread_pool {
    request_exec: Some(request_exec),
};

/// Frees the claim on `request_exec` however the call ends.
struct Claim<'a>(&'a Shared);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.end_exec();
    }
}

/// `[audio-thread]`: allocation-free. Answers false, without calling the pool, unless the calling thread holds
/// this instance's role inside `process`, no other `request_exec` of it is running (which also refuses a call
/// from one of its own tasks) and the plugin has the extension; and false if fewer than `tasks` tasks
/// completed.
unsafe extern "C" fn request_exec(host: *const clap_host, tasks: u32) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    let shared = &*block.shared;
    shared.guarded(false, || {
        let Some(pool) = &block.facts.thread_pool else {
            return false;
        };
        let Some(plugin) = shared
            .processing_here()
            .and_then(|p| NonNull::new(p.cast_mut()))
        else {
            return shared.refuse_thread();
        };
        let Some(hook) = PluginThreadPool::new(PluginPtr(plugin)) else {
            return false;
        };
        if !shared.begin_exec() {
            return false;
        }
        let _claim = Claim(shared);
        if tasks == 0 {
            return true;
        }
        let completed = AtomicU32::new(0);
        let task = |index: u32| {
            // A plugin task is audio-thread work wherever the pool runs it: its logs and panics take the
            // realtime paths (no allocation, no lock).
            let _realtime = tutti_rt_scope::RealtimeScope::enter();
            // An index the pool invents is not one of the plugin's tasks; a task that panics did not complete.
            #[cfg(feature = "unstable-drafts")]
            let _scope = crate::call_scope::CallScope::enter(shared.id);
            if index < tasks && shared.guarded_parked(false, || hook.exec(index)) {
                completed.fetch_add(1, Ordering::AcqRel);
            }
        };
        let accepted = pool.request_exec(shared.id, tasks, &task);
        accepted && completed.load(Ordering::Acquire) == tasks
    })
}

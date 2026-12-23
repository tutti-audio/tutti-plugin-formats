//! `clap_host_thread_pool`: runs a plugin's `exec` tasks on the app's threads, after CLAP's conditions.

use std::ptr::NonNull;

use clap_sys::ext::thread_pool::clap_host_thread_pool;
use clap_sys::host::clap_host;

use super::block;
use crate::completion::Completion;
use crate::ext::thread_pool::PluginThreadPool;
use crate::host_state::HostState;
use crate::plugin::PluginPtr;

pub(super) static THREAD_POOL: clap_host_thread_pool = clap_host_thread_pool {
    request_exec: Some(request_exec),
};

/// Frees the claim on `request_exec` however the call ends.
struct Claim<'a>(&'a HostState);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.threads.exec.end();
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
    let host_state = &*block.host_state;
    host_state.guarded(false, || {
        let Some(pool) = &block.facts.thread_pool else {
            return false;
        };
        let Some(plugin) = host_state
            .threads
            .processing_here()
            .and_then(|p| NonNull::new(p.cast_mut()))
        else {
            return host_state.refusals.refuse_audio_thread();
        };
        let Some(hook) = PluginThreadPool::new(PluginPtr(plugin)) else {
            return false;
        };
        if !host_state.threads.exec.begin() {
            return false;
        }
        let _claim = Claim(host_state);
        if tasks == 0 {
            return true;
        }
        let completed = Completion::new();
        let task = |index: u32| {
            // A plugin task is audio-thread work wherever the pool runs it: its logs and panics take the
            // realtime paths (no allocation, no lock).
            let _realtime = host_state.threads.realtime_scope();
            // An index the pool invents is not one of the plugin's tasks; a task that panics did not complete.
            #[cfg(feature = "unstable-drafts")]
            let _scope = crate::call_scope::CallScope::enter(host_state.id);
            if index < tasks && host_state.guarded_parked(false, || hook.exec(index)) {
                completed.done();
            }
        };
        let accepted = pool.request_exec(host_state.id, tasks, &task);
        accepted && completed.all(tasks)
    })
}

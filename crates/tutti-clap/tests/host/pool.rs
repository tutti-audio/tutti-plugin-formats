//! `clap.thread-pool`: the binding checks CLAP's conditions, runs the plugin's tasks on the app's pool under
//! the panic guard, and answers by what completed.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread::ThreadId;

use tutti_clap::{Active, HostThreadPool, InstanceId, Plugin, Processor};
use tutti_clap_test_plugin::{LOG_TEXT, mode, op};
use tutti_rt_scope::RealtimeScope;

use crate::alloc_count::count;
use crate::fixture::{INSTRUMENT, Lib, activate, host, make_with};
use crate::notices::{Capture, Seen};
use crate::process::{run_silent_block, start, start_here};

/// What a pool was asked.
#[derive(Default)]
struct Asked {
    calls: AtomicU32,
    tasks: AtomicU32,
    /// The thread of each call, and the threads that ran tasks.
    caller: Mutex<Option<ThreadId>>,
    runners: Mutex<HashSet<ThreadId>>,
    plugin: Mutex<Option<InstanceId>>,
}

/// Runs the tasks on the calling thread, in order.
struct Inline(Arc<Asked>);

impl HostThreadPool for Inline {
    fn request_exec(&self, plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        self.0.tasks.store(tasks, Ordering::SeqCst);
        let _ = plugin;
        (0..tasks).for_each(task);
        true
    }
}

/// Runs the tasks on two threads of its own that meet at a barrier before they start and again after their
/// first task, so the tasks cannot all have run on one thread.
struct TwoThreads(Arc<Asked>);

impl HostThreadPool for TwoThreads {
    fn request_exec(&self, plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        assert!(tasks >= 2, "the barriers need a task for each thread");
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        self.0.tasks.store(tasks, Ordering::SeqCst);
        *self.0.plugin.lock().unwrap() = Some(plugin);
        *self.0.caller.lock().unwrap() = Some(std::thread::current().id());
        let (start, middle) = (Barrier::new(2), Barrier::new(2));
        let next = AtomicU32::new(0);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    let mut first = true;
                    loop {
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        if index >= tasks {
                            break;
                        }
                        self.0
                            .runners
                            .lock()
                            .unwrap()
                            .insert(std::thread::current().id());
                        task(index);
                        if std::mem::take(&mut first) {
                            middle.wait();
                        }
                    }
                });
            }
        });
        true
    }
}

/// Runs all but the last task, and says it ran them all.
struct Lying(Arc<Asked>);

impl HostThreadPool for Lying {
    fn request_exec(&self, _plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        (0..tasks.saturating_sub(1)).for_each(task);
        true
    }
}

/// Rejects every request.
struct Rejecting(Arc<Asked>);

impl HostThreadPool for Rejecting {
    fn request_exec(&self, _: InstanceId, _: u32, _: &(dyn Fn(u32) + Sync)) -> bool {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        false
    }
}

/// Runs a task twice and an index that is no task, and skips the others.
struct Inventing;

impl HostThreadPool for Inventing {
    fn request_exec(&self, _: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        task(0);
        task(0);
        task(tasks + 5);
        true
    }
}

/// Asks the plugin's `request_exec` from a thread that holds no role, while its own request is running.
struct Concurrent(extern "C" fn(u32, u32, i64) -> i64, Arc<AtomicU32>);

impl HostThreadPool for Concurrent {
    fn request_exec(&self, _: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        let call = self.0;
        let answer = std::thread::spawn(move || call(1, op::REQUEST_EXEC, 2))
            .join()
            .unwrap();
        self.1.store(answer as u32, Ordering::SeqCst);
        (0..tasks).for_each(task);
        true
    }
}

/// Runs every task on a thread of its own, which has no role and no scope of the app's, and reports what that
/// thread logged: what went to `tracing`, and what its realtime log batch held.
struct Elsewhere(Arc<Mutex<Option<Logged>>>);

/// What a pool thread logged: the events `tracing` got, and the texts of its realtime batch.
type Logged = (usize, Vec<String>);

impl HostThreadPool for Elsewhere {
    fn request_exec(&self, _: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        let seen = Seen::default();
        let batch = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    // The level is per thread: this pool thread logs at it, as the app's would.
                    tutti_rt_log::set_max_level(tutti_rt_log::LevelFilter::DEBUG);
                    tracing::subscriber::with_default(Capture(seen.clone()), || {
                        (0..tasks).for_each(task);
                    });
                    let (mut tx, mut rx) = tutti_rt_log::channel(8);
                    tx.flush(1, 0);
                    rx.try_iter()
                        .filter_map(|r| r.text().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .join()
                .unwrap()
        });
        let to_tracing = seen.0.lock().unwrap().len();
        *self.0.lock().unwrap() = Some((to_tracing, batch));
        true
    }
}

#[test]
fn a_plugins_log_from_a_pool_thread_takes_the_realtime_path_like_its_panics() {
    let reported = Arc::new(Mutex::new(None));
    let (lib, mut plugin, mut processor) = rig(Elsewhere(Arc::clone(&reported)));
    block_asking(&lib, &mut plugin, &mut processor, 2, mode::EXEC_LOGS);
    assert_eq!(lib.exec_answer(0), 1);
    let (to_tracing, batch) = reported.lock().unwrap().take().unwrap();
    assert_eq!(to_tracing, 0, "nothing allocating on a pool thread");
    assert_eq!(batch, [LOG_TEXT.to_str().unwrap(); 2]);
}

struct Panicking;

impl HostThreadPool for Panicking {
    fn request_exec(&self, _: InstanceId, _: u32, _: &(dyn Fn(u32) + Sync)) -> bool {
        panic!("the app's pool panics");
    }
}

fn rig(pool: impl HostThreadPool + 'static) -> (Lib, Plugin<Active>, Processor) {
    let lib = Lib::plain();
    let plugin = make_with(&lib, &host().with_thread_pool(pool), INSTRUMENT, None);
    let (plugin, processor) = activate(plugin);
    (lib, plugin, processor)
}

fn asked() -> Arc<Asked> {
    Arc::default()
}

/// One block of the instrument that asks for `tasks` tasks.
fn block_asking(
    lib: &Lib,
    plugin: &mut Plugin<Active>,
    processor: &mut Processor,
    tasks: u32,
    extra: u32,
) {
    lib.set_exec_tasks(tasks);
    let mut audio = start_here(plugin, processor, lib);
    lib.set_mode(mode::EXEC_IN_PROCESS | extra);
    run_silent_block(&mut audio);
}

fn runs(lib: &Lib, tasks: u32) -> Vec<u32> {
    (0..tasks).map(|i| lib.exec_runs(i)).collect()
}

#[test]
fn every_task_runs_exactly_once_on_the_pools_two_threads_and_the_plugin_is_told_true() {
    let asked = asked();
    let (lib, mut plugin, mut processor) = rig(TwoThreads(Arc::clone(&asked)));
    block_asking(&lib, &mut plugin, &mut processor, 8, 0);
    assert_eq!(lib.exec_answer(0), 1);
    assert_eq!(runs(&lib, 9), [1, 1, 1, 1, 1, 1, 1, 1, 0]);
    let runners = asked.runners.lock().unwrap();
    assert_eq!(runners.len(), 2, "both threads ran tasks");
    assert!(!runners.contains(&asked.caller.lock().unwrap().unwrap()));
    assert_eq!(asked.tasks.load(Ordering::SeqCst), 8);
    assert_eq!(*asked.plugin.lock().unwrap(), Some(plugin.id()));
}

#[test]
fn a_task_run_inline_is_one_too() {
    let asked = asked();
    let (lib, mut plugin, mut processor) = rig(Inline(Arc::clone(&asked)));
    block_asking(&lib, &mut plugin, &mut processor, 5, 0);
    assert_eq!(lib.exec_answer(0), 1);
    assert_eq!(runs(&lib, 5), [1; 5]);
    assert_eq!(asked.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_request_for_no_tasks_is_true_without_the_pool() {
    let asked = asked();
    let (lib, mut plugin, mut processor) = rig(Inline(Arc::clone(&asked)));
    block_asking(&lib, &mut plugin, &mut processor, 0, 0);
    assert_eq!(lib.exec_answer(0), 1);
    assert_eq!(asked.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn fewer_tasks_than_asked_is_false_whatever_the_pool_says() {
    let asked = asked();
    let (lib, mut plugin, mut processor) = rig(Lying(Arc::clone(&asked)));
    block_asking(&lib, &mut plugin, &mut processor, 4, 0);
    assert_eq!(lib.exec_answer(0), 0);
    assert_eq!(runs(&lib, 4), [1, 1, 1, 0]);
}

#[test]
fn an_index_the_pool_invents_is_not_a_task_and_is_not_run() {
    let (lib, mut plugin, mut processor) = rig(Inventing);
    block_asking(&lib, &mut plugin, &mut processor, 3, 0);
    assert_eq!(
        lib.exec_runs(8),
        0,
        "an index past the plugin's tasks never reaches `exec`"
    );
    assert_eq!(
        lib.exec_answer(0),
        0,
        "task 0 ran twice and 1 and 2 never ran: two of three completed"
    );
}

#[test]
fn a_pool_that_rejects_runs_nothing_and_the_plugin_is_told_false() {
    let asked = asked();
    let (lib, mut plugin, mut processor) = rig(Rejecting(Arc::clone(&asked)));
    block_asking(&lib, &mut plugin, &mut processor, 4, 0);
    assert_eq!(lib.exec_answer(0), 0);
    assert_eq!(runs(&lib, 4), [0; 4]);
    assert_eq!(asked.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_panic_in_the_pool_answers_false_and_is_counted() {
    let (lib, mut plugin, mut processor) = rig(Panicking);
    std::panic::set_hook(Box::new(|_| {}));
    block_asking(&lib, &mut plugin, &mut processor, 4, 0);
    let _ = std::panic::take_hook();
    assert_eq!(lib.exec_answer(0), 0);
    assert_eq!(processor.counts().panics, 1);
    assert_eq!(
        plugin.counts().panics,
        0,
        "an audio-side panic is not counted twice"
    );
}

#[test]
fn a_host_without_a_pool_does_not_offer_the_extension() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make_with(&lib, &host(), INSTRUMENT, None));
    block_asking(&lib, &mut plugin, &mut processor, 4, 0);
    assert_eq!(lib.exec_answer(0), -1);
}

#[test]
fn a_request_from_inside_a_task_is_refused_on_a_pool_thread_and_on_the_calling_thread() {
    for pool in [0, 1] {
        let asked = asked();
        let (lib, mut plugin, mut processor) = if pool == 0 {
            rig(TwoThreads(Arc::clone(&asked)))
        } else {
            rig(Inline(Arc::clone(&asked)))
        };
        block_asking(&lib, &mut plugin, &mut processor, 4, mode::EXEC_NESTED);
        assert_eq!(lib.exec_answer(0), 1, "the outer request completes");
        assert_eq!(runs(&lib, 4), [1; 4]);
        assert_eq!(
            lib.exec_answer(1),
            0,
            "pool {pool}: no second request from a task, on any thread"
        );
        assert_eq!(
            asked.calls.load(Ordering::SeqCst),
            1,
            "the pool saw only the outer request"
        );
    }
}

#[test]
fn a_request_outside_process_is_refused_without_calling_the_pool() {
    let asked = asked();
    let (lib, mut plugin, mut processor) = rig(Inline(Arc::clone(&asked)));
    assert_eq!(
        lib.host_call(1, op::REQUEST_EXEC, 4),
        0,
        "no thread holds the audio-thread role"
    );
    {
        let _audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        assert_eq!(
            lib.host_call(1, op::REQUEST_EXEC, 4),
            0,
            "holding the role is not being inside `process`"
        );
        assert_eq!(lib.host_call_elsewhere(op::REQUEST_EXEC, 4), 0);
    }
    assert_eq!(asked.calls.load(Ordering::SeqCst), 0);
    assert_eq!(runs(&lib, 4), [0; 4]);
}

#[test]
fn a_request_from_process_allocates_and_frees_nothing() {
    let asked = asked();
    let (lib, _plugin, mut processor) = rig(Inline(Arc::clone(&asked)));
    lib.set_exec_tasks(4);
    lib.set_mode(mode::QUIET | mode::EXEC_IN_PROCESS);
    let counts = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut audio = start(&mut processor, &lib);
                // A first block takes the thread's one-time setup out of the counted one.
                run_silent_block(&mut audio);
                let ((), counts) = count(|| {
                    let _scope = RealtimeScope::enter();
                    run_silent_block(&mut audio);
                });
                counts
            })
            .join()
            .unwrap()
    });
    assert_eq!((counts.allocs, counts.frees), (0, 0), "{counts:?}");
    assert_eq!(lib.exec_answer(0), 1);
    assert_eq!(runs(&lib, 4), [2; 4], "both blocks ran every task once");
    assert_eq!(asked.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn a_request_from_a_thread_without_the_role_while_one_runs_is_refused() {
    let lib = Lib::plain();
    let answer = Arc::new(AtomicU32::new(9));
    let pool = Concurrent(lib.host_call_fn(), Arc::clone(&answer));
    let plugin = make_with(&lib, &host().with_thread_pool(pool), INSTRUMENT, None);
    let (mut plugin, mut processor) = activate(plugin);
    block_asking(&lib, &mut plugin, &mut processor, 3, 0);
    assert_eq!(answer.load(Ordering::SeqCst), 0);
    assert_eq!(lib.exec_answer(0), 1, "the running request completed");
    assert_eq!(runs(&lib, 3), [1; 3]);
}

#[test]
fn a_plugin_without_the_thread_pool_extension_is_refused() {
    let asked = asked();
    let (lib, mut plugin, mut processor) = rig(Inline(Arc::clone(&asked)));
    lib.set_exts(
        tutti_clap_test_plugin::ext::ALL & !tutti_clap_test_plugin::ext::THREAD_POOL,
        0,
    );
    block_asking(&lib, &mut plugin, &mut processor, 4, 0);
    assert_eq!(lib.exec_answer(0), 0);
    assert_eq!(asked.calls.load(Ordering::SeqCst), 0);
}

/// The processor's audio-side counts are its activation's: nothing from before it, and nothing after it.
#[test]
fn the_processors_counts_are_one_activations() {
    let (lib, plugin, first) = rig(Inline(asked()));
    // `request_exec` outside `process`: an `[audio-thread]` call, refused and counted.
    let refused = || assert_eq!(lib.host_call(1, op::REQUEST_EXEC, 1), 0);
    refused();
    refused();
    assert_eq!(first.counts().wrong_thread_calls, 2);
    let inactive = plugin.deactivate().unwrap();
    refused();
    let (_plugin, second) = activate(inactive);
    assert_eq!(second.counts().wrong_thread_calls, 0, "a new activation");
    refused();
    assert_eq!(second.counts().wrong_thread_calls, 1);
    assert_eq!(first.counts().wrong_thread_calls, 2, "final");
}

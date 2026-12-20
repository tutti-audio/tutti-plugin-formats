//! How many of a `request_exec`'s tasks have completed.
//!
//! The pool's own join orders the tasks before the requester, but the count is the host's evidence that
//! each task ran to its end: a task's `done` releases what it wrote and the requester's `all` acquires it,
//! so a requester that counts every task has seen every task's writes. The `loom_` tests check that against
//! the shipped [`Completion`], with loom's cell for the writes.

use sync::{AtomicU32, Ordering};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicU32, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicU32, Ordering};
}

/// The tasks that completed.
pub(crate) struct Completion(AtomicU32);

impl Completion {
    pub(crate) fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// One task completed.
    pub(crate) fn done(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether `tasks` tasks have completed.
    pub(crate) fn all(&self, tasks: u32) -> bool {
        self.0.load(Ordering::Acquire) == tasks
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::cell::UnsafeCell;
    use loom::sync::Arc;
    use loom::thread;

    use super::*;

    struct Results(Vec<UnsafeCell<u32>>);

    // SAFETY: each cell is written by its own task and read after the count says every task completed, which
    // is what the model checks: loom's cell reports an unordered access.
    unsafe impl Sync for Results {}

    /// Two tasks each write their cell and count themselves; a requester that reads the full count reads
    /// both writes, ordered by the count alone (loom's cell reports the race otherwise).
    #[test]
    fn loom_a_full_count_has_every_tasks_writes() {
        loom::model(|| {
            let completed = Arc::new(Completion::new());
            let results = Arc::new(Results((0..2).map(|_| UnsafeCell::new(0)).collect()));
            let tasks: Vec<_> = (0..2)
                .map(|index| {
                    let (completed, results) = (Arc::clone(&completed), Arc::clone(&results));
                    thread::spawn(move || {
                        results.0[index].with_mut(|cell| {
                            // SAFETY: the task's own cell; no one reads it before the count is full.
                            unsafe { *cell = 7 };
                        });
                        completed.done();
                    })
                })
                .collect();
            if completed.all(2) {
                for cell in &results.0 {
                    // SAFETY: a full count follows both tasks' writes; loom reports it if it does not.
                    assert_eq!(cell.with(|cell| unsafe { *cell }), 7);
                }
            }
            for task in tasks {
                task.join().unwrap();
            }
            assert!(completed.all(2), "both tasks are counted");
        });
    }
}

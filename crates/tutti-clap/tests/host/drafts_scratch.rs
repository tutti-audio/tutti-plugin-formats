//! `clap.scratch-memory/1` on the host: a pool of fixed slots a plugin claims inside `process` and a pool
//! task, a reservation only while activating, and nothing allocated on the audio thread.

use std::error::Error as _;

use tutti_clap::ErrorKind;
use tutti_clap::ext::scratch_memory::ScratchPool;
use tutti_clap::ext::thread_pool::HostThreadPool;
use tutti_clap::plugin::InstanceId;
use tutti_clap::tutti_units::Losses;
use tutti_clap_test_plugin::drafts::{ext, kind, mode, op};

use crate::alloc_count::count;
use crate::events::block;
use crate::fixture::{FRAMES, INSTRUMENT, Lib, activate, host, make_with};
use crate::process::start_here;

const POOL: usize = 4096;

fn lib() -> Lib {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    lib
}

fn scratch_records(lib: &Lib) -> Vec<[i64; 4]> {
    lib.of_kind(kind::D_SCRATCH)
        .iter()
        .map(|r| [r.i[0], r.i[1], r.i[2], r.i[3]])
        .collect()
}

#[test]
fn the_slot_is_one_aligned_writable_pointer_for_the_whole_call_and_costs_no_allocation() {
    let lib = lib();
    let host = host().with_scratch(ScratchPool::new(POOL, 2).unwrap());
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE | mode::ACCESS_IN_PROCESS);
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    let (result, counts) = count(|| block(&mut audio, FRAMES, &[], None));
    result.unwrap();
    assert_eq!((counts.allocs, counts.frees), (0, 0), "{counts:?}");
    // Both blocks: a pointer, the same one the second time asked, 16-byte aligned, and what was written.
    assert_eq!(scratch_records(&lib), [[1, 1, 1, 0xAB], [1, 1, 1, 0xAB]]);
}

#[test]
fn a_claimed_slot_is_released_at_the_end_of_the_call_so_a_one_slot_pool_serves_every_block() {
    let lib = lib();
    let host = host().with_scratch(ScratchPool::new(POOL, 1).unwrap());
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE | mode::ACCESS_IN_PROCESS);
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    for _ in 0..3 {
        block(&mut audio, FRAMES, &[], None).unwrap();
    }
    let seen: Vec<i64> = scratch_records(&lib).iter().map(|r| r[0]).collect();
    assert_eq!(seen, [1, 1, 1]);
}

#[test]
fn a_call_past_the_last_slot_gets_null_while_the_other_holds_it() {
    let lib = lib();
    let pool = ScratchPool::new(POOL, 1).unwrap();
    assert_eq!((pool.bytes(), pool.slots()), (POOL, 1));
    let host = host().with_scratch(pool);
    let first = make_with(&lib, &host, INSTRUMENT, None);
    let second = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE);
    let (_first, mut first_processor) = activate(first);
    let (mut second, mut second_processor) = activate(second);
    lib.set_draft_mode(mode::ACCESS_IN_PROCESS | mode::BLOCK_AFTER_ACCESS);
    lib.set_draft_arg(1, 1);
    lib.gate(0);
    let mut audio = start_here(&mut second, &mut second_processor, &lib);
    std::thread::scope(|s| {
        let holder = s.spawn(|| {
            let mut audio = first_processor.enter().unwrap();
            audio.start_processing().unwrap();
            block(&mut audio, FRAMES, &[], None).unwrap();
        });
        // The first instance has claimed the only slot and waits on the gate.
        lib.gate(1);
        block(&mut audio, FRAMES, &[], None).unwrap();
        lib.gate(2);
        holder.join().unwrap();
    });
    let records = lib.records();
    let seen: Vec<(u32, i64)> = records
        .iter()
        .filter(|r| r.kind == kind::D_SCRATCH)
        .map(|r| (r.instance, r.i[0]))
        .collect();
    assert!(seen.contains(&(1, 1)), "the holder got the slot: {seen:?}");
    assert!(seen.contains(&(2, 0)), "the other got null: {seen:?}");
    // With the slot free again the second instance gets one.
    lib.set_draft_mode(mode::ACCESS_IN_PROCESS);
    block(&mut audio, FRAMES, &[], None).unwrap();
    assert_eq!(scratch_records(&lib)[0][0], 1);
    lib.gate(0);
}

/// Two instances hold the two slots of one pool at once, each filling the whole slot with its own byte.
fn two_holders_fill(pool_bytes: usize) -> Vec<[i64; 3]> {
    let lib = lib();
    let host = host().with_scratch(ScratchPool::new(pool_bytes, 2).unwrap());
    let first = make_with(&lib, &host, INSTRUMENT, None);
    let second = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, pool_bytes as i64);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE);
    let (_first, mut first_processor) = activate(first);
    let (mut second, mut second_processor) = activate(second);
    lib.set_draft_mode(mode::FILL_SCRATCH | mode::BLOCK_AFTER_ACCESS);
    lib.set_draft_arg(1, 1);
    lib.gate(0);
    let mut audio = start_here(&mut second, &mut second_processor, &lib);
    std::thread::scope(|s| {
        let holder = s.spawn(|| {
            let mut audio = first_processor.enter().unwrap();
            audio.start_processing().unwrap();
            block(&mut audio, FRAMES, &[], None).unwrap();
        });
        // The first instance holds its slot, filled, and waits on the gate while the second fills its own.
        lib.gate(1);
        block(&mut audio, FRAMES, &[], None).unwrap();
        lib.gate(2);
        holder.join().unwrap();
    });
    let mut fills: Vec<(u32, [i64; 3])> = lib
        .of_kind(kind::D_SCRATCH_FILL)
        .iter()
        .map(|r| (r.instance, [r.i[0], r.i[1], r.i[2]]))
        .collect();
    fills.sort_by_key(|f| f.0);
    fills.into_iter().map(|f| f.1).collect()
}

#[test]
fn two_holders_get_slots_that_are_aligned_apart_by_the_size_and_keep_their_whole_fill() {
    // 1000 and 17 are not multiples of the 16-byte slot alignment; 4096 is.
    for bytes in [1000, 17, POOL, 1] {
        let fills = two_holders_fill(bytes);
        assert_eq!(fills.len(), 2, "{bytes} bytes: {fills:?}");
        for [address, lost, filled] in &fills {
            assert_ne!(*address, 0, "{bytes} bytes: a slot");
            assert_eq!(address % 16, 0, "{bytes} bytes: aligned");
            assert_eq!(*filled, bytes as i64);
            assert_eq!(
                *lost, 0,
                "{bytes} bytes: the other holder wrote into this slot"
            );
        }
        let apart = fills[0][0].abs_diff(fills[1][0]);
        assert!(apart >= bytes as u64, "{bytes} bytes: slots {apart} apart");
    }
}

#[test]
fn without_a_reservation_access_is_null_even_inside_process() {
    let lib = lib();
    let host = host().with_scratch(ScratchPool::new(POOL, 2).unwrap());
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    let (mut plugin, mut processor) = activate(plugin);
    lib.set_draft_mode(mode::ACCESS_IN_PROCESS);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    assert_eq!(scratch_records(&lib)[0][0], 0);
}

#[test]
fn outside_a_process_or_pool_call_access_is_null_and_without_a_pool_nothing_is_offered() {
    let lib = lib();
    let host = host().with_scratch(ScratchPool::new(POOL, 2).unwrap());
    let (plugin, processor) = activate(make_with(&lib, &host, INSTRUMENT, None));
    assert_eq!(processor.counts().wrong_thread_calls, 0);
    assert_eq!(
        lib.host_call(1, op::SCRATCH_ACCESS, 0),
        0,
        "the main thread, no call scope"
    );
    assert_eq!(
        processor.counts().wrong_thread_calls,
        1,
        "an access outside any call is a wrong thread"
    );
    assert_eq!(
        plugin.counts().wrong_thread_calls,
        0,
        "counted on the audio side only"
    );
    assert_eq!(plugin.counts().host_events_lost, Losses::default());
    let bare = Lib::plain();
    bare.set_draft_exts(ext::ALL);
    let _plain = make_with(&bare, &super::fixture::host(), INSTRUMENT, None);
    assert_eq!(
        bare.host_call(1, op::SCRATCH_ACCESS, 0),
        -1,
        "no pool, no extension"
    );
}

#[test]
fn a_reservation_is_taken_only_while_activating_and_within_the_pools_size() {
    let cases = [(1000, 1), (POOL as i64, 1), (POOL as i64 + 1, 0), (0, 0)];
    for (bytes, expected) in cases {
        let lib = lib();
        let host = host().with_scratch(ScratchPool::new(POOL, 2).unwrap());
        let plugin = make_with(&lib, &host, INSTRUMENT, None);
        lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE);
        lib.set_draft_arg(0, bytes);
        let _ = lib.records();
        let (_plugin, _processor) = activate(plugin);
        let answers: Vec<_> = lib
            .of_kind(kind::D_ANSWER)
            .iter()
            .filter(|r| r.i[0] == i64::from(op::SCRATCH_RESERVE))
            .map(|r| r.i[1])
            .collect();
        assert_eq!(answers, [expected], "{bytes} bytes");
        assert_eq!(
            lib.host_call(1, op::SCRATCH_RESERVE, 100),
            0,
            "no reservation outside an activation"
        );
    }
}

/// The answers `reserve` gave the plugin while it activated, in order.
fn reserve_answers(lib: &Lib) -> Vec<i64> {
    lib.of_kind(kind::D_ANSWER)
        .iter()
        .filter(|r| r.i[0] == i64::from(op::SCRATCH_RESERVE))
        .map(|r| r.i[1])
        .collect()
}

#[test]
fn the_last_reservation_replaces_the_ones_before_and_a_refused_one_ends_them() {
    // (first, second, the answers, whether `access` gives a slot afterwards)
    let cases = [
        (1000, 500, [1, 1], true),
        (1000, POOL as i64 + 1, [1, 0], false),
        (1000, 0, [1, 0], false),
        (POOL as i64 + 1, 500, [0, 1], true),
    ];
    for (first, second, answers, slot) in cases {
        let lib = lib();
        let host = host().with_scratch(ScratchPool::new(POOL, 2).unwrap());
        let plugin = make_with(&lib, &host, INSTRUMENT, None);
        lib.set_draft_arg(0, first);
        lib.set_draft_arg(2, second);
        lib.set_draft_mode(
            mode::RESERVE_ON_ACTIVATE | mode::RESERVE_TWICE_ON_ACTIVATE | mode::ACCESS_IN_PROCESS,
        );
        let (mut plugin, mut processor) = activate(plugin);
        assert_eq!(reserve_answers(&lib), answers, "{first} then {second}");
        let mut audio = start_here(&mut plugin, &mut processor, &lib);
        block(&mut audio, FRAMES, &[], None).unwrap();
        assert_eq!(
            scratch_records(&lib)[0][0],
            i64::from(slot),
            "{first} then {second}: a slot after the last reservation"
        );
    }
}

#[test]
fn deactivating_releases_the_reservation_and_a_new_activation_starts_with_none() {
    let lib = lib();
    let host = host().with_scratch(ScratchPool::new(POOL, 2).unwrap());
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE | mode::ACCESS_IN_PROCESS);
    let (mut plugin, mut processor) = activate(plugin);
    {
        let mut audio = start_here(&mut plugin, &mut processor, &lib);
        block(&mut audio, FRAMES, &[], None).unwrap();
        assert_eq!(scratch_records(&lib)[0][0], 1, "reserved: a slot");
    }
    drop(processor);
    let plugin = plugin.deactivate().unwrap();
    // The plugin reserves nothing the second time.
    lib.set_draft_mode(mode::ACCESS_IN_PROCESS);
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    assert_eq!(
        scratch_records(&lib)[0][0],
        0,
        "the earlier reservation does not carry over"
    );
}

/// Runs every task on the calling thread, inside the `process` that asked.
struct Inline;

impl HostThreadPool for Inline {
    fn request_exec(&self, _: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        (0..tasks).for_each(task);
        true
    }
}

/// Runs every task on one thread of its own, one after the other.
struct Elsewhere;

impl HostThreadPool for Elsewhere {
    fn request_exec(&self, _: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        std::thread::scope(|scope| {
            scope.spawn(|| (0..tasks).for_each(task));
        });
        true
    }
}

/// What `process` and its tasks were given: `(who, slot address, thread)`, in the order they asked.
fn task_slots(pool: impl HostThreadPool + 'static, slots: usize) -> Vec<(i64, i64, i64)> {
    let lib = lib();
    let host = host()
        .with_scratch(ScratchPool::new(POOL, slots).unwrap())
        .with_thread_pool(pool);
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE | mode::ACCESS_IN_TASK);
    let (mut plugin, mut processor) = activate(plugin);
    lib.set_exec_tasks(2);
    lib.set_mode(tutti_clap_test_plugin::mode::EXEC_IN_PROCESS);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    lib.of_kind(kind::D_SCRATCH_TASK)
        .iter()
        .map(|r| (r.i[1], r.i[0], r.i[2]))
        .collect()
}

#[test]
fn a_task_run_inline_in_process_claims_a_slot_of_its_own_and_leaves_the_calls_alone() {
    let seen = task_slots(Inline, 3);
    // Before the request, the two tasks, after it.
    assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), [-1, 0, 1, -2]);
    let (outer, first, second, after) = (seen[0].1, seen[1].1, seen[2].1, seen[3].1);
    assert_ne!(outer, 0, "the call holds a slot");
    assert_ne!(first, 0, "a task is a call of its own");
    assert_ne!(first, outer, "and gets a slot that is not the call's");
    assert_eq!(
        second, first,
        "a task's slot is released when it ends, so the next claims it again"
    );
    assert_eq!(after, outer, "the call still holds the slot it had");
}

#[test]
fn a_task_run_inline_gets_null_when_the_call_holds_the_only_slot() {
    let seen = task_slots(Inline, 1);
    let (outer, first, second, after) = (seen[0].1, seen[1].1, seen[2].1, seen[3].1);
    assert_ne!(outer, 0);
    assert_eq!((first, second), (0, 0), "no slot is free for the tasks");
    assert_eq!(after, outer, "the call's own slot is untouched");
}

#[test]
fn a_task_on_another_thread_is_a_call_of_its_own_with_its_own_slot() {
    let seen = task_slots(Elsewhere, 2);
    let (outer, first, second, after) = (seen[0], seen[1], seen[2], seen[3]);
    assert_ne!(outer.1, 0);
    for task in [first, second] {
        assert_ne!(task.1, 0, "task {} has a slot", task.0);
        assert_ne!(task.1, outer.1, "task {} is not the call's slot", task.0);
        assert_ne!(task.2, outer.2, "task {} ran on another thread", task.0);
    }
    assert_eq!(after.1, outer.1);
}

#[test]
fn a_scratch_pool_refuses_what_cannot_be_made_with_a_named_error() {
    let max = u32::MAX as usize;
    let size = "create a scratch pool: the size is outside 1..=u32::MAX";
    let no_slot = "create a scratch pool: the pool needs a slot";
    // (bytes, slots, whether the error has a source, the reason)
    let mut cases = vec![
        (0, 4, false, size),
        (1, 0, false, no_slot),
        (0, 0, false, size),
        // `stride * slots` overflows.
        (
            max,
            usize::MAX,
            false,
            "create a scratch pool: the pool is too large",
        ),
    ];
    #[cfg(target_pointer_width = "64")]
    {
        cases.push((max + 1, 1, false, size));
        // 2^28 chunks of 16 bytes a slot, 2^30 slots: 2^62 bytes, which no allocator has.
        cases.push((
            max,
            1 << 30,
            true,
            "create a scratch pool: the pool needs more memory than there is",
        ));
    }
    for (bytes, slots, source, reason) in cases {
        let error = ScratchPool::new(bytes, slots).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{bytes} x {slots}");
        assert_eq!(error.reason(), reason, "{bytes} x {slots}");
        assert_eq!(
            error.source().is_some(),
            source,
            "{bytes} x {slots}: {error}"
        );
    }
    let pool = ScratchPool::new(1, 1).unwrap();
    assert_eq!((pool.bytes(), pool.slots()), (1, 1));
}

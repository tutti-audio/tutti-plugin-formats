//! `clap.scratch-memory/1` on the host: a pool of fixed slots a plugin claims inside `process` and a pool
//! task, a reservation only while activating, and nothing allocated on the audio thread.

use tutti_clap::ext::scratch_memory::ScratchPool;
use tutti_clap_test_plugin::drafts::{ext, kind, mode, op};
use tutti_clap_test_plugin::kind as base_kind;

use crate::alloc_count::count;
use crate::events::block;
use crate::fixture::{FRAMES, INSTRUMENT, Lib, activate, host, make_with};
use crate::process::start;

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
    let host = host().offer_scratch(ScratchPool::new(POOL, 2).unwrap());
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE | mode::ACCESS_IN_PROCESS);
    let (_plugin, mut processor) = activate(plugin);
    let mut audio = start(&mut processor, &lib);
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
    let host = host().offer_scratch(ScratchPool::new(POOL, 1).unwrap());
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE | mode::ACCESS_IN_PROCESS);
    let (_plugin, mut processor) = activate(plugin);
    let mut audio = start(&mut processor, &lib);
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
    let host = host().offer_scratch(pool);
    let first = make_with(&lib, &host, INSTRUMENT, None);
    let second = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, 1000);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE);
    let (_first, mut first_processor) = activate(first);
    let (_second, mut second_processor) = activate(second);
    lib.set_draft_mode(mode::ACCESS_IN_PROCESS | mode::BLOCK_AFTER_ACCESS);
    lib.set_draft_arg(1, 1);
    lib.gate(0);
    let mut audio = start(&mut second_processor, &lib);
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
    let host = host().offer_scratch(ScratchPool::new(pool_bytes, 2).unwrap());
    let first = make_with(&lib, &host, INSTRUMENT, None);
    let second = make_with(&lib, &host, INSTRUMENT, None);
    lib.set_draft_arg(0, pool_bytes as i64);
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE);
    let (_first, mut first_processor) = activate(first);
    let (_second, mut second_processor) = activate(second);
    lib.set_draft_mode(mode::FILL_SCRATCH | mode::BLOCK_AFTER_ACCESS);
    lib.set_draft_arg(1, 1);
    lib.gate(0);
    let mut audio = start(&mut second_processor, &lib);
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
    let host = host().offer_scratch(ScratchPool::new(POOL, 2).unwrap());
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    let (_plugin, mut processor) = activate(plugin);
    lib.set_draft_mode(mode::ACCESS_IN_PROCESS);
    let mut audio = start(&mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    assert_eq!(scratch_records(&lib)[0][0], 0);
}

#[test]
fn outside_a_process_or_pool_call_access_is_null_and_without_a_pool_nothing_is_offered() {
    let lib = lib();
    let host = host().offer_scratch(ScratchPool::new(POOL, 2).unwrap());
    let _plugin = make_with(&lib, &host, INSTRUMENT, None);
    assert_eq!(
        lib.host_call(1, op::SCRATCH_ACCESS, 0),
        0,
        "the main thread, no call scope"
    );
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
        let host = host().offer_scratch(ScratchPool::new(POOL, 2).unwrap());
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
    let _ = base_kind::PROCESS;
}

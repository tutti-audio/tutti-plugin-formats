//! The host side of `IDataExchangeHandler`: a plugin opens a queue, fills blocks from `process` and sends
//! them; the app gets them on the main thread (or, for a receiver that asked, on a thread of its own).
//!
//! The answers are the SDK's `tresult` constants; the figures are the test plugin's script.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tutti_rt_scope::RealtimeScope;
use tutti_vst3::ext::data_exchange::{DataDispatch, DataExchangeLimit};
use tutti_vst3::host::{Changed, Host, HostExtensions};
use tutti_vst3::plugin::{Active, Inactive, Plugin, Processor};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kOutOfMemory, kResultFalse, kResultOk, tresult};
use tutti_vst3_test_plugin::{
    GAIN_CLASS, INSTRUMENT_CLASS, Record, dx_call, dx_ext, dx_fault, ext, kind,
};

use crate::alloc_count::count;
use crate::blocks;
use crate::fixture::{FRAMES, Lib, capacities, host, make_with, setup};

const CONTEXT: u32 = 7;
const BLOCK: u32 = 64;

fn offering() -> Host {
    host().offer(HostExtensions::DATA_EXCHANGE)
}

/// A library whose plugin answers the receiver as the script says, with the default queue (7, 4 blocks of 64
/// bytes, one lock per `process`).
fn lib_with(dx: u32, faults: u64) -> Lib {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::QUIET);
    lib.dx_script(dx, faults);
    lib.dx_config(BLOCK, 4, 0, CONTEXT, 1);
    lib
}

fn instrument(lib: &Lib, host: &Host) -> Plugin<Inactive> {
    make_with(lib, INSTRUMENT_CLASS, host)
}

fn activate(plugin: Plugin<Inactive>) -> (Plugin<Active>, Processor) {
    let mut plugin = plugin.configure::<f32>(setup()).expect("configure");
    plugin.activate_default_buses().expect("default buses");
    let (events, changes) = capacities();
    plugin.activate(events, changes).expect("activate")
}

/// Runs `blocks` instrument blocks.
fn process(processor: &mut Processor, blocks: usize) {
    let mut out = Vec::<f32>::new();
    let mut audio = processor.enter().expect("the audio thread");
    audio.start_processing().expect("start");
    for _ in 0..blocks {
        blocks::synth::<f32>(&mut audio, FRAMES, &[], &mut out).expect("a block");
    }
    audio.stop_processing().expect("stop");
}

fn of(records: &[Record], k: u32) -> Vec<Record> {
    records.iter().filter(|r| r.kind == k).cloned().collect()
}

/// The `DX_BLOCK` records' (sequence number, intact, alignment bits).
fn delivered(records: &[Record]) -> Vec<(i64, bool, u32)> {
    of(records, kind::DX_BLOCK)
        .iter()
        .map(|r| (r.c, r.x == 1.0, r.y as u32))
        .collect()
}

fn open(lib: &Lib) -> (tresult, i64) {
    let (answer, record) = lib.dx_call(dx_call::OPEN, 0);
    (answer, record.c)
}

#[test]
fn a_queue_opens_and_closes_and_the_receiver_hears_both() {
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let plugin = instrument(&lib, &offering());
    let _ = lib.records();
    let (answer, id) = open(&lib);
    assert_eq!(answer, kResultOk);
    let queues: Vec<_> = plugin.data_queues().collect();
    assert_eq!(queues.len(), 1);
    let (queue, info) = queues[0];
    assert_eq!(i64::from(queue.get()), id);
    assert_eq!(
        (info.user_context, info.block_size, info.blocks),
        (CONTEXT, BLOCK, 4)
    );
    assert_eq!(
        info.alignment,
        tutti_vst3::ext::data_exchange::DEFAULT_ALIGNMENT,
        "an alignment of 0 is the default"
    );
    assert_eq!((info.background, info.pending), (false, 0));
    let opened = of(&lib.records(), kind::DX_OPENED);
    assert_eq!(
        opened.iter().map(|r| (r.a, r.b, r.c)).collect::<Vec<_>>(),
        [(i64::from(CONTEXT), i64::from(BLOCK), 0)]
    );

    assert_eq!(lib.dx_call(dx_call::CLOSE, id).0, kResultOk);
    assert_eq!(plugin.data_queues().count(), 0);
    let closed = of(&lib.records(), kind::DX_CLOSED);
    assert_eq!(closed.iter().map(|r| r.a).collect::<Vec<_>>(), [7]);
    assert_eq!(
        lib.dx_call(dx_call::CLOSE, id).0,
        kResultFalse,
        "a queue closes once"
    );
    assert_eq!(plugin.data_malformed(), 1);
    assert_eq!(plugin.data_refused(), 0);
}

#[test]
fn a_queue_the_receiver_never_asked_to_close_is_dropped_with_the_plugin_without_a_call() {
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let _ = lib.records();
    drop(plugin);
    let records = lib.records();
    assert!(
        of(&records, kind::DX_CLOSED).is_empty(),
        "queueClosed is a reply to closeQueue, not to the end of the plugin"
    );
}

#[test]
fn blocks_sent_from_process_reach_the_receiver_on_the_main_thread_in_order() {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_SEND, 0);
    lib.dx_config(BLOCK, 4, 64, CONTEXT, 2);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (mut plugin, mut processor) = {
        let (p, q) = activate(plugin);
        (p, q)
    };
    let _ = lib.records();
    process(&mut processor, 2);
    let (_, info) = plugin.data_queues().next().expect("the queue");
    assert_eq!(info.pending, 4);
    let notices = plugin.take_notices();
    assert!(notices.changed.contains(Changed::DATA_BLOCKS));
    assert!(
        plugin.take_notices().changed.is_empty(),
        "a notice is read once"
    );
    let _ = lib.records();

    let got = plugin.dispatch_data();
    assert_eq!((got.blocks, got.queues), (4, 1));
    assert!(!got.is_empty());
    let records = lib.records();
    let calls = of(&records, kind::DX_BLOCKS);
    assert_eq!(calls.len(), 1, "one call for the batch");
    assert_eq!(
        (calls[0].a, calls[0].b, calls[0].c),
        (i64::from(CONTEXT), 4, 0),
        "the user context, the count, not a background call"
    );
    assert_eq!(calls[0].thread, lib.current_thread(), "on the main thread");
    let blocks = delivered(&records);
    assert_eq!(
        blocks.iter().map(|b| b.0).collect::<Vec<_>>(),
        [1, 2, 3, 4],
        "in the order they were sent"
    );
    assert!(blocks.iter().all(|b| b.1), "every pattern intact");
    assert!(blocks.iter().all(|b| b.2 >= 6), "aligned to 64 bytes");
    assert_eq!(of(&records, kind::DX_BLOCK)[0].b, i64::from(BLOCK));

    assert_eq!(plugin.dispatch_data(), DataDispatch::default());
    // The delivered blocks are free again.
    process(&mut processor, 2);
    assert_eq!(plugin.dispatch_data().blocks, 4);
    assert_eq!(plugin.data_blocks_lost().lost, 0);
    assert_eq!((plugin.data_malformed(), plugin.data_refused()), (0, 0));
}

#[test]
fn a_discarded_block_is_not_delivered_and_is_free_at_once() {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_DISCARD, 0);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (mut plugin, mut processor) = activate(plugin);
    process(&mut processor, 12);
    assert_eq!(plugin.data_queues().next().unwrap().1.pending, 0);
    assert!(plugin.take_notices().changed.is_empty());
    assert!(plugin.dispatch_data().is_empty());
    assert_eq!(plugin.data_blocks_lost().lost, 0, "12 locks of 4 blocks");
}

#[test]
fn a_receiver_that_asks_for_a_thread_of_its_own_is_delivered_by_a_job() {
    let lib = lib_with(
        dx_ext::RECEIVER | dx_ext::PROCESS_SEND | dx_ext::BACKGROUND,
        0,
    );
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (mut plugin, mut processor) = activate(plugin);
    assert!(plugin.data_queues().next().unwrap().1.background);
    assert!(plugin.take_data_job().is_none(), "nothing waits");
    process(&mut processor, 3);
    assert!(plugin.take_notices().changed.contains(Changed::DATA_BLOCKS));
    let _ = lib.records();
    assert!(
        plugin.dispatch_data().is_empty(),
        "a background queue is not delivered on the main thread"
    );
    let job = plugin.take_data_job().expect("blocks wait");
    let report = std::thread::scope(|s| s.spawn(|| job.run()).join().unwrap());
    assert_eq!((report.blocks, report.queues), (3, 1));
    let records = lib.records();
    let calls = of(&records, kind::DX_BLOCKS);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].c, 1, "onBackgroundThread");
    assert_ne!(calls[0].thread, lib.current_thread());
    assert_eq!(
        delivered(&records).iter().map(|b| b.0).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(plugin.take_data_job().is_none(), "it was delivered");
}

#[test]
fn deactivating_delivers_what_waits_on_the_main_thread_even_for_a_background_queue() {
    let lib = lib_with(
        dx_ext::RECEIVER | dx_ext::PROCESS_SEND | dx_ext::BACKGROUND,
        0,
    );
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (plugin, mut processor) = activate(plugin);
    process(&mut processor, 2);
    let job = {
        let mut plugin = plugin;
        let job = plugin.take_data_job().expect("blocks wait");
        let _ = lib.records();
        let (plugin, refusal) = plugin.deactivate().expect("deactivate");
        assert!(refusal.is_none());
        let records = lib.records();
        let calls = of(&records, kind::DX_BLOCKS);
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0].b, calls[0].c), (2, 0), "not a background call");
        assert_eq!(calls[0].thread, lib.current_thread());
        assert_eq!(plugin.data_queues().next().unwrap().1.pending, 0);
        assert_eq!(plugin.data_queues().count(), 1, "the queue stays open");
        job
    };
    assert_eq!(job.run().blocks, 0, "the job finds it delivered");
}

#[test]
fn a_job_that_outlives_its_plugin_delivers_nothing() {
    let lib = lib_with(
        dx_ext::RECEIVER | dx_ext::PROCESS_SEND | dx_ext::BACKGROUND,
        0,
    );
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (mut plugin, mut processor) = activate(plugin);
    process(&mut processor, 1);
    let job = plugin.take_data_job().expect("a block waits");
    drop(processor);
    drop(plugin);
    let _ = lib.records();
    assert_eq!(job.run().blocks, 0);
    assert!(of(&lib.records(), kind::DX_BLOCKS).is_empty());
}

#[test]
fn the_wake_comes_once_the_app_has_been_told() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_SEND, 0);
    let plugin = instrument(
        &lib,
        &offering().with_notify(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    assert_eq!(open(&lib).0, kResultOk);
    let (plugin, mut processor) = activate(plugin);
    let _ = plugin.take_notices();
    let before = wakes.load(Ordering::SeqCst);
    process(&mut processor, 1);
    assert!(wakes.load(Ordering::SeqCst) > before, "the app was woken");
    assert!(plugin.take_notices().changed.contains(Changed::DATA_BLOCKS));
}

#[test]
fn a_queue_refused_for_its_state_or_size_says_so_and_counts() {
    // Active.
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let plugin = instrument(&lib, &offering());
    let (plugin, _processor) = activate(plugin);
    let (answer, _) = open(&lib);
    assert_eq!(
        answer, kResultFalse,
        "a queue opens while the plugin is inactive"
    );
    assert_eq!(plugin.data_refused(), 1);
    assert_eq!(plugin.data_queues().count(), 0);
    drop(plugin);

    // Over the bytes limit: 4 blocks of 64 bytes do not fit in 100.
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let limited = offering().with_data_exchange_limit(DataExchangeLimit::new(100, 4));
    let plugin = instrument(&lib, &limited);
    assert_eq!(open(&lib).0, kOutOfMemory);
    assert_eq!(plugin.data_refused(), 1);
    lib.dx_config(BLOCK, 1, 0, CONTEXT, 1);
    assert_eq!(open(&lib).0, kResultOk, "a block of 64 does");
    drop(plugin);

    // Over the queue count.
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let limited = offering().with_data_exchange_limit(DataExchangeLimit::default().with_queues(1));
    let plugin = instrument(&lib, &limited);
    assert_eq!(open(&lib).0, kResultOk);
    assert_eq!(open(&lib).0, kOutOfMemory);
    assert_eq!(plugin.data_refused(), 1);
    assert_eq!(plugin.data_queues().count(), 1);
}

#[test]
fn a_plugin_whose_controller_cannot_receive_is_refused_even_if_its_component_could() {
    let lib = lib_with(dx_ext::RECEIVER_ON_GAIN_COMPONENT, 0);
    let plugin = make_with(&lib, GAIN_CLASS, &offering());
    assert_eq!(open(&lib).0, kInvalidArgument);
    assert_eq!(plugin.data_refused(), 1);
    assert_eq!(plugin.data_malformed(), 0);
    assert_eq!(plugin.data_queues().count(), 0);

    let lib = lib_with(0, 0);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kInvalidArgument, "no receiver at all");
    assert_eq!(plugin.data_refused(), 1);
}

#[test]
fn an_open_that_breaks_the_header_is_malformed_not_refused() {
    let faults = [
        dx_fault::BLOCK_SIZE_ZERO,
        dx_fault::BLOCKS_ZERO,
        dx_fault::BLOCKS_ABOVE_CAP,
        dx_fault::ALIGNMENT_NOT_POWER_OF_TWO,
        dx_fault::ALIGNMENT_ABOVE_CAP,
        dx_fault::OUT_ID_NULL,
        dx_fault::PROCESSOR_NULL,
    ];
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let plugin = instrument(&lib, &offering());
    for (n, fault) in faults.into_iter().enumerate() {
        lib.dx_script(dx_ext::RECEIVER, fault);
        assert_eq!(open(&lib).0, kInvalidArgument, "fault {fault:#x}");
        assert_eq!(plugin.data_malformed(), n as u64 + 1, "fault {fault:#x}");
        assert_eq!(plugin.data_queues().count(), 0, "fault {fault:#x}");
    }
    assert_eq!(plugin.data_refused(), 0);
    lib.dx_script(dx_ext::RECEIVER, 0);
    assert_eq!(open(&lib).0, kResultOk, "a header-true call is taken");
}

#[test]
fn a_close_of_a_queue_that_is_not_open_is_malformed() {
    let lib = lib_with(dx_ext::RECEIVER, dx_fault::CLOSE_UNKNOWN_QUEUE);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    assert_eq!(lib.dx_call(dx_call::CLOSE, -1).0, kResultFalse);
    assert_eq!(plugin.data_malformed(), 1);
    assert_eq!(plugin.data_queues().count(), 1, "the queue is still open");
}

/// Runs one `process` with the fault and reads its `DX_LOCK` record.
fn process_with(fault: u64) -> (Record, u64, u64) {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_SEND, fault);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (plugin, mut processor) = activate(plugin);
    let _ = lib.records();
    process(&mut processor, 1);
    let lock = of(&lib.records(), kind::DX_LOCK)[0];
    (lock, plugin.data_malformed(), plugin.data_refused())
}

#[test]
fn a_lock_or_free_that_breaks_the_header_is_malformed_and_answered_by_name() {
    // lockBlock on a queue that is not open.
    let (lock, malformed, refused) = process_with(dx_fault::LOCK_UNKNOWN_QUEUE);
    assert_eq!(lock.a, i64::from(kInvalidArgument));
    assert_eq!((malformed, refused), (1, 0));

    // lockBlock with a null block.
    let (lock, malformed, _) = process_with(dx_fault::LOCK_NULL_BLOCK);
    assert_eq!(lock.a, i64::from(kInvalidArgument));
    assert_eq!(malformed, 1);

    // freeBlock twice: the first frees, the second names a block that is not locked.
    let (lock, malformed, _) = process_with(dx_fault::FREE_TWICE);
    assert_eq!(
        (lock.a, lock.c),
        (i64::from(kResultOk), i64::from(kResultOk))
    );
    assert_eq!(lock.y as i64, i64::from(kResultFalse));
    assert_eq!(malformed, 1);

    // freeBlock of a block id the queue does not have.
    let (lock, malformed, _) = process_with(dx_fault::FREE_UNKNOWN_BLOCK);
    assert_eq!(lock.y as i64, i64::from(kResultFalse));
    assert_eq!(
        lock.c,
        i64::from(kResultOk),
        "the real block is still freed"
    );
    assert_eq!(malformed, 1);

    // freeBlock of a queue that is not open.
    let (lock, malformed, _) = process_with(dx_fault::FREE_UNKNOWN_QUEUE);
    assert_eq!(lock.c, i64::from(kInvalidArgument));
    assert_eq!(malformed, 1);

    // freeBlock of a block that was never locked.
    let (lock, malformed, _) = process_with(dx_fault::FREE_NOT_LOCKED);
    assert_eq!(lock.y as i64, i64::from(kResultFalse));
    assert_eq!(malformed, 1);
}

#[test]
fn a_block_freed_to_send_twice_is_delivered_once() {
    let lib = lib_with(
        dx_ext::RECEIVER | dx_ext::PROCESS_SEND,
        dx_fault::FREE_TWICE,
    );
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (mut plugin, mut processor) = activate(plugin);
    process(&mut processor, 1);
    assert_eq!(plugin.dispatch_data().blocks, 1);
}

#[test]
fn a_lock_with_every_block_taken_is_out_of_memory_and_counted_as_lost() {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_HOLD, 0);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (plugin, mut processor) = activate(plugin);
    let _ = lib.records();
    process(&mut processor, 6);
    let locks = of(&lib.records(), kind::DX_LOCK);
    assert_eq!(
        locks.iter().map(|r| r.a).collect::<Vec<_>>(),
        [0, 0, 0, 0, i64::from(kOutOfMemory), i64::from(kOutOfMemory)]
    );
    assert_eq!(
        locks[..4].iter().map(|r| r.b).collect::<Vec<_>>(),
        [0, 1, 2, 3],
        "four different blocks"
    );
    assert_eq!(plugin.data_blocks_lost().lost, 2);
    assert_eq!(plugin.data_malformed(), 0, "a full queue is not malformed");
}

#[test]
fn a_call_from_the_wrong_thread_is_misthreaded_not_malformed() {
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let plugin = instrument(&lib, &offering());
    assert_eq!(
        lib.dx_call_elsewhere(dx_call::OPEN, 0),
        kResultFalse,
        "openQueue is a main-thread call"
    );
    assert_eq!(plugin.misthreaded(), 1);
    assert_eq!(plugin.data_queues().count(), 0);
    assert_eq!(open(&lib).0, kResultOk);
    assert_eq!(lib.dx_call_elsewhere(dx_call::CLOSE, -1), kResultFalse);
    assert_eq!(plugin.misthreaded(), 2);
    assert_eq!(plugin.data_queues().count(), 1, "still open");

    let (plugin, mut processor) = activate(plugin);
    let audio = processor.enter().expect("the audio thread");
    assert_eq!(lib.dx_call_elsewhere(dx_call::LOCK, 0), kResultFalse);
    assert_eq!(plugin.misthreaded(), 3);
    let (locked, record) = lib.dx_call(dx_call::LOCK, 0);
    assert_eq!(locked, kResultOk, "the audio thread may lock");
    assert_eq!(
        lib.dx_call_elsewhere(dx_call::FREE, record.c),
        kResultFalse,
        "and only it may free"
    );
    assert_eq!(plugin.misthreaded(), 4);
    assert_eq!(lib.dx_call(dx_call::FREE, record.c).0, kResultOk);
    assert_eq!((plugin.data_malformed(), plugin.data_refused()), (0, 0));
    drop(audio);
}

#[test]
fn a_receiver_that_closes_its_queue_from_the_delivery_is_refused() {
    let lib = lib_with(
        dx_ext::RECEIVER | dx_ext::PROCESS_SEND | dx_ext::CLOSE_IN_RECEIVER,
        0,
    );
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (mut plugin, mut processor) = activate(plugin);
    process(&mut processor, 1);
    let _ = lib.records();
    assert_eq!(plugin.dispatch_data().blocks, 1);
    let calls = of(&lib.records(), kind::DX_CALL);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].b,
        i64::from(kResultFalse),
        "closeQueue from inside"
    );
    assert_eq!(plugin.data_queues().count(), 1);
    assert_eq!(plugin.data_refused(), 1);
}

#[test]
fn a_plugin_that_opens_in_setup_and_closes_with_set_active_off_works_as_the_sdk_helper_does() {
    let lib = lib_with(
        dx_ext::RECEIVER
            | dx_ext::OPEN_IN_SET_ACTIVE
            | dx_ext::CLOSE_IN_SET_ACTIVE_OFF
            | dx_ext::PROCESS_SEND,
        0,
    );
    let plugin = instrument(&lib, &offering());
    let (mut plugin, mut processor) = activate(plugin);
    let opened = of(&lib.records(), kind::DX_CALL);
    assert_eq!(
        opened.iter().map(|r| (r.a, r.b)).collect::<Vec<_>>(),
        [(i64::from(dx_call::OPEN), i64::from(kResultOk))],
        "openQueue inside setActive(true) is taken"
    );
    assert_eq!(plugin.data_queues().count(), 1);
    process(&mut processor, 1);
    let (mut plugin2, refusal) = {
        assert_eq!(plugin.dispatch_data().blocks, 1);
        plugin.deactivate().expect("deactivate")
    };
    assert!(refusal.is_none());
    let records = lib.records();
    let closes: Vec<_> = of(&records, kind::DX_CALL)
        .into_iter()
        .filter(|r| r.a == i64::from(dx_call::CLOSE))
        .map(|r| r.b)
        .collect();
    assert_eq!(
        closes,
        [i64::from(kResultOk)],
        "closeQueue inside setActive(false) is taken"
    );
    assert_eq!(plugin2.data_queues().count(), 0);
    assert_eq!(of(&records, kind::DX_CLOSED).len(), 1);
    let _ = plugin2.dispatch_data();
}

#[test]
fn a_host_that_offers_no_exchange_does_not_answer_the_interface_and_the_fallback_reaches_the_plugin()
 {
    let lib = lib_with(dx_ext::RECEIVER, 0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    assert_eq!(
        lib.dx_call(dx_call::OPEN, 0).0,
        dx_call::NO_HANDLER,
        "the context does not answer IDataExchangeHandler"
    );
    assert_eq!(plugin.data_queues().count(), 0);

    // The SDK helper's fallback: a message with the user context and the data, to the controller.
    let _ = lib.records();
    let (answer, _) = lib.dx_call(dx_call::SEND_FALLBACK, 0);
    assert_eq!(answer, kResultOk);
    let records = lib.records();
    let seen = of(&records, kind::DX_MESSAGE);
    assert_eq!(seen.len(), 1, "{records:?}");
    assert_eq!(
        (seen[0].a, seen[0].b, seen[0].x),
        (i64::from(CONTEXT), i64::from(BLOCK), 1.0),
        "the user context, the bytes, intact"
    );
    assert!(plugin.dispatch_data().is_empty(), "the app sees nothing");
    assert!(plugin.take_notices().changed.is_empty());
    assert_eq!((plugin.data_malformed(), plugin.data_refused()), (0, 0));
}

#[test]
fn the_exchange_offered_is_the_one_answer_that_changes() {
    for (offered, expected) in [(false, dx_call::NO_HANDLER), (true, kResultOk)] {
        let lib = lib_with(dx_ext::RECEIVER, 0);
        let host = if offered { offering() } else { host() };
        let _plugin = instrument(&lib, &host);
        assert_eq!(open(&lib).0, expected, "offered: {offered}");
    }
}

#[test]
fn the_process_path_of_a_queue_allocates_nothing() {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_SEND, 0);
    lib.dx_config(BLOCK, 8, 0, CONTEXT, 1);
    let plugin = instrument(&lib, &offering());
    assert_eq!(open(&lib).0, kResultOk);
    let (mut plugin, mut processor) = activate(plugin);
    let mut out = Vec::<f32>::new();
    let mut audio = processor.enter().expect("the audio thread");
    audio.start_processing().expect("start");
    // The first block warms what a block may build lazily.
    blocks::synth::<f32>(&mut audio, FRAMES, &[], &mut out).expect("a block");
    let ((), counted) = count(|| {
        let _scope = RealtimeScope::enter();
        for _ in 0..4 {
            blocks::synth::<f32>(&mut audio, FRAMES, &[], &mut out).expect("a block");
        }
    });
    assert_eq!((counted.allocs, counted.frees), (0, 0));
    drop(audio);
    assert_eq!(plugin.dispatch_data().blocks, 5);
}

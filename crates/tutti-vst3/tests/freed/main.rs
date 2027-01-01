//! What a plugin's life leaves allocated once it and its processor are gone, in every order of the
//! two. Bytes are counted over the whole process, so this binary has one test: nothing else may
//! allocate while it counts, under `cargo test` as under nextest.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tutti_vst3::{Active, BlockCapacity, ChangeCapacity, EventCapacity, Plugin, Processor};
use tutti_vst3_test_plugin::{GAIN_CLASS, ext};

use crate::blocks::{GAIN, Io, Opts, point, queue};
use crate::fixture::*;

#[allow(
    dead_code,
    reason = "shared with the `host` tests, which use all of it"
)]
#[path = "../host/blocks.rs"]
mod blocks;
#[allow(
    dead_code,
    reason = "shared with the `host` tests, which use all of it"
)]
#[path = "../host/fixture.rs"]
mod fixture;

static LIVE: AtomicUsize = AtomicUsize::new(0);

/// The system's allocator, counting the bytes allocated and not yet freed on every thread.
struct Live;

// SAFETY: every call is forwarded to `System`, which upholds `GlobalAlloc`'s contract.
unsafe impl GlobalAlloc for Live {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::SeqCst);
        // SAFETY: the caller's contract is `System`'s.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
        // SAFETY: the caller's contract is `System`'s.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::SeqCst);
        // SAFETY: the caller's contract is `System`'s.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(new_size, Ordering::SeqCst);
        LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
        // SAFETY: the caller's contract is `System`'s.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Live = Live;

fn live_bytes() -> usize {
    LIVE.load(Ordering::SeqCst)
}

/// The lives before the first count: what the binding keeps once, such as its tables, is there
/// after them.
const WARM: usize = 3;
/// The lives between the two counts.
const LIVES: usize = 20;
/// Less than any one set of process-time objects.
const SLACK: usize = 4096;

fn activated(lib: &Lib) -> (Plugin<Active>, Processor) {
    let mut plugin = make(lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .expect("set up processing");
    plugin.activate_default_buses().expect("default buses");
    let (block, _) = capacities();
    plugin.activate(block, block).expect("activate")
}

/// One order to end a life in.
type End = fn(Plugin<Active>, Processor);

/// Every order one life can end in.
const ENDS: [(&str, End); 8] = [
    (
        "drop the plugin, then the processor",
        |plugin, processor| {
            drop(plugin);
            drop(processor);
        },
    ),
    ("close, then the processor", |plugin, processor| {
        plugin.close().expect("close");
        drop(processor);
    }),
    (
        "the processor, then drop the plugin",
        |plugin, processor| {
            drop(processor);
            drop(plugin);
        },
    ),
    ("the processor, then close", |plugin, processor| {
        drop(processor);
        plugin.close().expect("close");
    }),
    ("deactivate, the processor, close", |plugin, processor| {
        let plugin = plugin.deactivate().expect("deactivate").plugin;
        drop(processor);
        plugin.close().expect("close");
    }),
    ("deactivate, close, the processor", |plugin, processor| {
        let plugin = plugin.deactivate().expect("deactivate").plugin;
        plugin.close().expect("close");
        drop(processor);
    }),
    ("two activations, the old processor last", |plugin, old| {
        let plugin = plugin.deactivate().expect("deactivate").plugin;
        let (block, _) = capacities();
        let (plugin, new) = plugin.activate(block, block).expect("activate again");
        drop(plugin);
        drop(new);
        drop(old);
    }),
    (
        "close, then the processor on another thread",
        |plugin, processor| {
            plugin.close().expect("close");
            std::thread::scope(|s| {
                s.spawn(move || drop(processor));
            });
        },
    ),
];

/// The bytes `LIVES` runs of `life` leave behind.
fn left_by(mut life: impl FnMut()) -> usize {
    for _ in 0..WARM {
        life();
    }
    let before = live_bytes();
    for _ in 0..LIVES {
        life();
    }
    live_bytes().saturating_sub(before)
}

fn in_any_order_of_plugin_and_processor(failed: &mut Vec<String>) {
    let lib = Lib::new();
    for (name, end) in ENDS {
        let left = left_by(|| {
            let (plugin, processor) = activated(&lib);
            end(plugin, processor);
            lib.records();
        });
        if left > SLACK {
            failed.push(format!("{name}: {left} bytes after {LIVES} lives"));
        }
    }
}

// With another instance the module stays loaded, and a plugin may still hold an object it was lent:
// each life's set waits for the module. Once the module is gone, nothing is left.
fn beside_another_instance(failed: &mut Vec<String>) {
    let lib = Lib::new();
    for (name, end) in ENDS {
        let left = left_by(|| {
            let keeper = activated(&lib);
            for _ in 0..3 {
                let (plugin, processor) = activated(&lib);
                end(plugin, processor);
            }
            end(keeper.0, keeper.1);
            lib.records();
        });
        if left > SLACK {
            failed.push(format!(
                "beside another, {name}: {left} bytes after {LIVES} lives"
            ));
        }
    }
}

fn two_processors_after_the_last_instance(failed: &mut Vec<String>) {
    let lib = Lib::new();
    let left = left_by(|| {
        let (first, old) = activated(&lib);
        let (second, other) = activated(&lib);
        first.close().expect("close");
        second.close().expect("close");
        // The module is gone: both processors come after it.
        drop(other);
        drop(old);
        lib.records();
    });
    if left > SLACK {
        failed.push(format!(
            "two processors after the last instance: {left} bytes"
        ));
    }
}

// The drop of the processor and the end of the module run at once: the set is either parked before
// the lot closes, and freed with it, or finds it closed. Every other run holds the processor back, so
// that the module tends to end first.
fn while_the_module_ends(failed: &mut Vec<String>) {
    let lib = Lib::new();
    let left = left_by(|| {
        for run in 0..10 {
            let (plugin, processor) = activated(&lib);
            let start = Barrier::new(2);
            std::thread::scope(|s| {
                s.spawn(|| {
                    start.wait();
                    if run % 2 == 1 {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    drop(processor);
                });
                start.wait();
                drop(plugin);
            });
            lib.records();
        }
    });
    if left > SLACK {
        failed.push(format!("dropped while the module ends: {left} bytes"));
    }
}

/// A life in which the plugin keeps a counted reference to each list and queue of its block.
fn a_life_that_keeps_the_lists(lib: &Lib, processor_first: bool) {
    let (mut plugin, mut processor) = activated(lib);
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut audio = plugin
        .enter_on_main_thread(&mut processor)
        .expect("enter")
        .0;
    audio.start_processing().expect("start");
    let opts = Opts {
        changes: &queues,
        ..Opts::default()
    };
    blocks::gain(&mut audio, &mut io, opts).expect("a block");
    drop(audio);
    assert!(lib.hold_kept() > 0, "nothing was kept");
    if processor_first {
        drop(processor);
        drop(plugin);
    } else {
        drop(plugin);
        drop(processor);
    }
    lib.records();
}

// A set the plugin holds a count on is never freed, and it is all that is left: not the set of
// another instance, what else is parked in a lot, or the module's state.
fn with_the_lists_kept_by_the_plugin(failed: &mut Vec<String>) {
    const LIMIT: usize = 64 * 1024;
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::RETAIN);
    for processor_first in [false, true] {
        let alone = left_by(|| a_life_that_keeps_the_lists(&lib, processor_first));
        let among_others = left_by(|| {
            let (mut other, processor) = activated(&lib);
            other
                .state()
                .save_component(&mut Vec::new())
                .expect("save the state");
            a_life_that_keeps_the_lists(&lib, processor_first);
            drop(processor);
            drop(other);
        });
        let order = format!("kept lists, processor first {processor_first}");
        if alone == 0 {
            failed.push(format!("{order}: a held set was freed"));
        }
        if alone / LIVES > LIMIT {
            failed.push(format!("{order}: {} bytes a life", alone / LIVES));
        }
        if among_others > alone + SLACK {
            failed.push(format!(
                "{order}: {among_others} bytes beside another instance, {alone} alone"
            ));
        }
    }
}

// While another instance keeps the module loaded, an ended instance's set stays parked, without the
// arrays its objects held: little is left of it, however large its blocks were. These are the sizes
// the plugin host asks for with blocks of 4,096 frames, whose arrays are 13 MB.
fn beside_another_instance_while_it_lives(failed: &mut Vec<String>) {
    const LIMIT: usize = 200 * 1024;
    let lib = Lib::new();
    let keeper = activated(&lib);
    let block = |points| BlockCapacity {
        events: EventCapacity::new(2048, 64 * 1024),
        changes: ChangeCapacity::new(128, points),
    };
    let left = left_by(|| {
        let mut plugin = make(&lib, GAIN_CLASS)
            .setup_processing::<f32>(setup())
            .expect("set up processing");
        plugin.activate_default_buses().expect("default buses");
        let (plugin, processor) = plugin.activate(block(4096), block(2048)).expect("activate");
        drop(plugin);
        drop(processor);
        lib.records();
    });
    drop(keeper);
    if left / LIVES > LIMIT {
        failed.push(format!(
            "each life beside a live instance leaves {} bytes",
            left / LIVES
        ));
    }
}

#[test]
fn a_life_leaves_nothing_once_its_module_is_gone() {
    let mut failed = Vec::new();
    in_any_order_of_plugin_and_processor(&mut failed);
    beside_another_instance(&mut failed);
    two_processors_after_the_last_instance(&mut failed);
    while_the_module_ends(&mut failed);
    with_the_lists_kept_by_the_plugin(&mut failed);
    beside_another_instance_while_it_lives(&mut failed);
    assert!(failed.is_empty(), "{failed:#?}");
}

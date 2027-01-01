//! What a plugin's life leaves allocated once it and its processor are gone, in every order of the
//! two. Bytes are counted over the whole process, which holds one test under nextest.

use std::sync::Barrier;
use std::time::Duration;

use tutti_vst3::{Active, Plugin, Processor};
use tutti_vst3_test_plugin::GAIN_CLASS;

use crate::alloc_count::live_bytes;
use crate::fixture::*;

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

#[test]
fn a_life_leaves_nothing_in_any_order_of_plugin_and_processor() {
    let lib = Lib::new();
    let mut failed = Vec::new();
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
    assert!(failed.is_empty(), "{failed:#?}");
}

// With another instance the module stays loaded, and a plugin may still hold an object it was lent:
// each life's set waits for the module. Once the module is gone, nothing is left.
#[test]
fn lives_beside_another_instance_leave_nothing_once_the_module_is_gone() {
    let lib = Lib::new();
    let mut failed = Vec::new();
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
            failed.push(format!("{name}: {left} bytes after {LIVES} lives"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn a_processor_that_outlives_the_last_instance_of_its_module_leaves_nothing() {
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
    assert!(left <= SLACK, "{left} bytes after {LIVES} lives");
}

// The drop of the processor and the end of the module run at once: the set is either parked before
// the lot closes, and freed with it, or finds it closed. Every other run holds the processor back, so
// that the module tends to end first.
#[test]
fn a_processor_dropped_while_the_module_ends_leaves_nothing() {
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
    assert!(left <= SLACK, "{left} bytes after {LIVES} rounds of 10");
}

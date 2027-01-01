//! The host binding against `tutti-vst3-test-plugin`, an independent VST 3 plugin that records what the host
//! did. Every test copies the plugin's library into a bundle of its own, so its globals are the test's alone.
//!
//! A few tests set the plugin's script (faults, results, interfaces) and leave it set when they fail: nextest
//! runs each test in a process of its own, as the repository's rules require, so nothing leaks to another
//! test; `cargo test` would share the process, and is not how this suite runs. Build the plugin first
//! (`cargo build -p tutti-vst3-test-plugin`).

mod alloc_count;
mod auto_traits;
mod blocks;
mod buses;
mod context_menu;
mod controller_extras;
mod controller_lifecycle;
mod data_exchange;
mod docs_buffers;
mod docs_callbacks;
mod docs_changes;
mod docs_events;
mod docs_guide;
mod docs_module;
mod factory;
mod faults;
mod fixture;
mod freed;
mod gui;
mod host_calls;
mod kept;
mod legacy_midi;
mod lifecycle;
mod messaging;
mod midi_mapping;
mod not_implemented;
mod note_expression;
mod note_expression_values;
mod over_release;
mod params;
mod preset;
mod process;
mod realtime;
mod realtime_scope;
#[cfg(target_os = "linux")]
mod run_loop;
mod state;
mod ui;
mod units;

#[global_allocator]
static ALLOCATOR: alloc_count::Counting = alloc_count::Counting;

//! The host binding against `tutti-clap-test-plugin`, an independent CLAP plugin that records what the
//! host did. Every test loads its own copy of the library, so its globals are the test's alone.
//!
//! A few tests set process-global state (`std::panic::set_hook`, `tutti_rt_log::set_max_level`) and leave it
//! set when they fail: nextest runs each test in a process of its own, as the repository's rules require, so
//! nothing leaks to another test; `cargo test` would share it, and is not how this suite runs.

mod activation_layout;
mod alloc_count;
mod audio_allocs;
mod auto_traits;
mod bound;
mod conformance;
mod display;
#[cfg(feature = "unstable-drafts")]
mod drafts_background;
#[cfg(feature = "unstable-drafts")]
mod drafts_factory;
#[cfg(feature = "unstable-drafts")]
mod drafts_host;
#[cfg(feature = "unstable-drafts")]
mod drafts_plugin;
#[cfg(feature = "unstable-drafts")]
mod drafts_scratch;
mod entry;
mod errors;
mod events;
mod factory;
mod fixture;
mod gui;
mod host_calls;
mod host_side;
mod inactive_ports;
mod lifecycle;
mod menu;
mod notices;
mod params;
mod pool;
mod ports;
mod preset_discovery;
mod process;
mod queries;
mod ranges;
mod realtime_scope;
mod registrations;
mod robust;
#[cfg(feature = "serde")]
mod serde_feature;
mod soundness;
mod state;
mod ui;

#[global_allocator]
static ALLOCATOR: alloc_count::Counting = alloc_count::Counting;

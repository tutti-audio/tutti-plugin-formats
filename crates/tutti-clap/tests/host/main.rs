//! The host binding against `tutti-clap-test-plugin`, an independent CLAP plugin that records what the
//! host did. Every test loads its own copy of the library, so its globals are the test's alone.

mod alloc_count;
mod auto_traits;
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
mod registrations;
mod robust;
#[cfg(feature = "serde")]
mod serde_feature;
mod soundness;
mod state;

#[global_allocator]
static ALLOCATOR: alloc_count::Counting = alloc_count::Counting;

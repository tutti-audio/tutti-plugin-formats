//! The host binding against `tutti-clap-test-plugin`, an independent CLAP plugin that records what the
//! host did. Every test loads its own copy of the library, so its globals are the test's alone.

mod alloc_count;
mod entry;
mod events;
mod factory;
mod fixture;
mod host_calls;
mod host_side;
mod lifecycle;
mod notices;
mod params;
mod ports;
mod process;
mod queries;
mod ranges;
mod robust;
mod state;

#[global_allocator]
static ALLOCATOR: alloc_count::Counting = alloc_count::Counting;

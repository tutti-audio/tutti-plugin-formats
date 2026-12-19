//! The host binding against `tutti-clap-test-plugin`, an independent CLAP plugin that records what the
//! host did. Every test loads its own copy of the library, so its globals are the test's alone.

mod alloc_count;
mod entry;
mod events;
mod factory;
mod fixture;
mod lifecycle;
mod notices;
mod process;
mod ranges;
mod robust;

#[global_allocator]
static ALLOCATOR: alloc_count::Counting = alloc_count::Counting;

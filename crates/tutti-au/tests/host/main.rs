//! The binding against real units: the test plugin's, registered in this process, and Apple's own version 2 units.
#![cfg(target_os = "macos")]

mod allocations;
mod events;
mod kept;
mod load;
mod notices;
mod parameters;
mod render;
mod state;
mod support;

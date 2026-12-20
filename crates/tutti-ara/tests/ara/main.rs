//! `tutti-ara` against an independent C plug-in that records what its host sent.
//!
//! The plug-in's state is global: every test takes it through `rig::plug`, and nextest runs each test in
//! its own process.
#![allow(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "every `unsafe` here is a call into the C test plug-in, whose globals the rig's lock serialises; the plug-in's functions say what each does"
)]

mod edit;
mod host_side;
mod init;
mod rig;

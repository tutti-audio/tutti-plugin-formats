//! Private: the host side of `IDataExchangeHandler`.
//!
//! [`flow`] is the wait-free block flow of one queue and [`table`] the table of open queues the audio thread
//! reads; both have `loom_` tests that run the shipped code.

#![cfg_attr(
    not(test),
    allow(dead_code, reason = "the handler that uses them is the next change")
)]

mod flow;
mod table;

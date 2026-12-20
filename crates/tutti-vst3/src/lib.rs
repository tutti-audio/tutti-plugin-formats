#![cfg_attr(docsrs, feature(doc_cfg))]
//! A safe Rust host binding to VST® 3 (SDK 3.8.0) audio plugins.
//!
//! VST is a registered trademark of Steinberg Media Technologies GmbH.
//!
//! The crate is for the author of a *host*: it loads a `.vst3` module ([`module`]), lists its classes
//! ([`factory`]), creates a plugin ([`plugin`]), processes blocks of audio, events and parameter changes
//! ([`process`]) and records what a plugin asked of its host ([`host`]). Raw COM stays in the private
//! `tutti-vst3-sys` layer.
//!
//! This is the first piece: modules, factory, lifecycle, processing and the host side. The controller views,
//! state, messaging, the editor and units arrive in later pieces.

pub use tutti_buffers;
pub use tutti_events;
pub use tutti_midi1;
pub use tutti_rt_main_thread;
pub use tutti_units;

mod callbacks;
mod main_cell;
mod notifier;
mod objects;
mod role_token;
mod shared;
mod stream;
mod text;
mod thread_id;
mod tresult;

pub mod audio_buffer;
pub mod bus;
pub mod compat;
mod error;
pub mod events;
pub mod factory;
pub mod host;
pub mod id;
pub mod module;
pub mod param_changes;
pub mod plugin;
pub mod process;

pub use error::{
    ActivateError, CloseError, ConfigureError, DeactivateError, Error, ErrorKind, Operation,
};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

#![doc = include_str!("../README.md")]
//!
//! # Modules
//!
//! The modules are CLAP's header tree: [`entry`], [`factory::plugin_factory`], [`plugin`], [`host`],
//! [`process`], [`audio_buffer`], [`events`], [`fixedpoint`], [`id`], [`version`], [`string_sizes`],
//! [`timestamp`], [`universal_plugin_id`], [`color`], [`ext`] (one module per extension header) and [`plugin_features`]. Every item has one path, its header's module; the crate root holds only the errors.
//!
//! # Trust
//!
//! A plugin library is native code. Loading one with [`entry::Entry::open`] and calling it trusts it to
//! follow CLAP, as running any program does; the binding makes every call a plugin can mishandle checkable
//! from safe Rust, but it cannot make a plugin's own code safe.

#[cfg(feature = "unstable-drafts")]
mod call_scope;
mod callbacks;
mod codec;
mod error;
mod notifier;
mod shared;
mod stream;
mod thread_id;

pub mod audio_buffer;
pub mod color;
pub mod entry;
pub mod events;
pub mod ext;
pub mod factory;
pub mod fixedpoint;
pub mod host;
pub mod id;
pub mod plugin;
pub mod plugin_features;
pub mod process;
pub mod string_sizes;
pub mod timestamp;
pub mod universal_plugin_id;
pub mod version;

pub use raw_window_handle;
pub use rgb;

pub use error::{ActivateError, DeactivateError, Error, ErrorKind, Operation};

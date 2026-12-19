#![doc = include_str!("../README.md")]
//!
//! # Modules
//!
//! The modules are CLAP's header tree: [`entry`], [`factory::plugin_factory`], [`plugin`], [`host`],
//! [`process`], [`audio_buffer`], [`events`], [`fixedpoint`], [`id`], [`version`], [`string_sizes`],
//! [`timestamp`], [`universal_plugin_id`], [`color`], [`ext`] (one module per extension header) and [`plugin_features`]. Every item has one path, its header's module; the crate root holds only the errors.
//!
//! # Threads
//!
//! CLAP's thread annotations are checked by the types. A handle that runs `[main-thread]` calls stays on
//! its thread: [`Host`](host::Host), [`Plugin`](plugin::Plugin), every extension view
//! (`ext::*::Plugin*<'_, C>`, whichever context `C` it was taken in) and the errors that hand a plugin back are
//! `!Send` and `!Sync`; [`AudioThread`](plugin::AudioThread) and the views taken from it are too. What CLAP
//! makes `[thread-safe]` or hands to the audio callback is `Send` (and `Sync` where its rustdoc says so):
//! [`Entry`](entry::Entry), [`Processor`](plugin::Processor), the factories, [`Error`] and the plain data
//! records. Each type's rustdoc states its own answer; `tests/host/auto_traits.rs` asserts the positive ones
//! and the doctests below pin the negative ones.
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::plugin::Plugin<tutti_clap::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::host::Host>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::ext::state::PluginState<'static, tutti_clap::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_sync<T: Sync>() {}
//! is_sync::<tutti_clap::ext::state::PluginState<'static, tutti_clap::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::ext::params::PluginParams<'static, tutti_clap::plugin::Audio>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::plugin::AudioThread<'static>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_sync<T: Sync>() {}
//! is_sync::<tutti_clap::plugin::AudioThread<'static>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::ActivateError>();
//! ```
//!
//! # Trust
//!
//! A plugin library is native code. Loading one with [`entry::Entry::open`] and calling it trusts it to
//! follow CLAP, as running any program does; the binding makes every call a plugin can mishandle checkable
//! from safe Rust, but it cannot make a plugin's own code safe.
//!
//! The binding reads a plugin's `bool` fields and `bool` returns as Rust `bool`s, as `clap-sys` types them. A
//! plugin's C code that stores a byte other than 0 or 1 there makes the read undefined behaviour before the
//! binding can look at it, so that is part of what loading a plugin trusts it not to do.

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

pub use error::{
    ActivateError, CloseError, DeactivateError, Error, ErrorKind, IncompatibleVersion, Operation,
};

/// Without the `unstable-drafts` feature none of the draft items exist: each block names one and fails to
/// compile for that reason (E0432 an unresolved import, E0599 a missing variant, constant or method).
///
/// ```compile_fail,E0432
/// use tutti_clap::events::space;
/// ```
///
/// ```compile_fail,E0432
/// use tutti_clap::ext::scratch_memory::ScratchPool;
/// ```
///
/// ```compile_fail,E0599
/// let _ = tutti_clap::host::HostExtensions::UNDO;
/// ```
///
/// ```compile_fail,E0599
/// let _ = tutti_clap::ext::gui::WindowApi::Webview;
/// ```
///
/// ```compile_fail,E0599
/// fn triggers(entry: &tutti_clap::entry::Entry) {
///     let _ = entry.plugin_invalidation_factory();
/// }
/// ```
///
/// ```compile_fail,E0599
/// fn background(plugin: tutti_clap::plugin::Plugin<tutti_clap::plugin::Inactive>) {
///     let _ = plugin.save_in_background(Vec::<u8>::new(), todo!());
/// }
/// ```
#[cfg(not(feature = "unstable-drafts"))]
const _DRAFTS_ARE_ABSENT: () = ();

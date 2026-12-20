//! The factories of a CLAP library (`factory/`).
//!
//! A `.clap` library is opened as an [`Entry`](crate::entry::Entry), and the entry hands out factories: objects
//! with a CLAP-defined id that each answer one kind of question about the library. Every method of a factory is
//! `[thread-safe]`, so the factory types are `Send + Sync`, and each borrows the entry it came from, which keeps
//! the library loaded.
//!
//! - [`plugin_factory`] lists the plugins in the library and makes them
//!   ([`Entry::plugin_factory`](crate::entry::Entry::plugin_factory)). Every library has one.
//! - [`preset_discovery`] lists the preset providers and lets an app index presets without loading a plugin
//!   ([`Entry::preset_discovery_factory`](crate::entry::Entry::preset_discovery_factory)).
//! - With the `unstable-drafts` feature, `plugin_invalidation` says where else a library's plugins may be
//!   found and `plugin_state_converter` converts other formats' state to CLAP's.
//!
//! A factory this crate does not model is reached with
//! [`Entry::raw_factory`](crate::entry::Entry::raw_factory), whose use is the caller's `unsafe`.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::entry::Entry;
//!
//! let entry = Entry::open("/usr/lib/clap/example.clap")?;
//! println!("plugins: {}", entry.plugin_factory().map_or(0, |f| f.descriptors().len()));
//! println!("preset providers: {}", entry.preset_discovery_factory().is_some());
//! # Ok::<(), tutti_clap::Error>(())
//! ```

pub mod plugin_factory;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod plugin_invalidation;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod plugin_state_converter;
pub mod preset_discovery;

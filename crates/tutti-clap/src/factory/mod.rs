//! The factories of a CLAP library (`factory/`).

pub mod plugin_factory;
pub mod preset_discovery;
#[cfg(feature = "unstable-drafts")]
pub mod plugin_invalidation;
#[cfg(feature = "unstable-drafts")]
pub mod plugin_state_converter;

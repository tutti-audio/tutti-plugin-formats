//! The factories of a CLAP library (`factory/`).

pub mod plugin_factory;
#[cfg(feature = "unstable-drafts")]
pub mod plugin_invalidation;
#[cfg(feature = "unstable-drafts")]
pub mod plugin_state_converter;
pub mod preset_discovery;

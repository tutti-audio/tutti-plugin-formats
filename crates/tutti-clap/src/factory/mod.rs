pub(crate) mod plugin_factory;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod plugin_invalidation;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod plugin_state_converter;
pub(crate) mod preset_discovery;

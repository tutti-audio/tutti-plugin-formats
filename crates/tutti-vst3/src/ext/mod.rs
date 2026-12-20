//! The plugin's interfaces beyond the component: one module per header, one view type per interface family.
//!
//! A view is borrowed from a [`Plugin`](crate::plugin::Plugin) (`plugin.params()`, `plugin.state()`,
//! `plugin.messaging()`), is `!Send` and `!Sync`, and carries the plugin's typestate as its context `C`
//! ([`Inactive`](crate::plugin::Inactive), [`SetUp`](crate::plugin::SetUp) or
//! [`Active`](crate::plugin::Active)). Every controller call is `[UI-thread]` in the headers, and the view
//! stays on the thread of the plugin it came from.
//!
//! The headers annotate each controller interface "Initialized", "Connected" or both. A plugin made by
//! [`Factory::create_plugin`](crate::factory::Factory::create_plugin) is initialized and connected, and the
//! connection persists through activation, so every view is offered in every state.
//!
//! - [`controller`]: `IEditController`, `IEditController2`, `IEditControllerHostEditing`: the parameters;
//! - [`state`]: the component's and the controller's state;
//! - [`messaging`]: `IMessage`, `IAttributeList` and `IConnectionPoint`.
//!
//! The views of the editor, the units and the rest of the `vst/` interfaces arrive in later pieces.

pub mod controller;
pub mod messaging;
pub mod state;

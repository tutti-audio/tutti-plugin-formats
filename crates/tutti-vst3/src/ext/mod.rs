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
//! - [`messaging`]: `IMessage`, `IAttributeList` and `IConnectionPoint`;
//! - [`gui`]: the editor, `IPlugView` and its frame;
//! - [`context_menu`]: `IContextMenu`, the menu a plugin asks the host for;
//! - `run_loop` (Linux only): `Linux::IRunLoop`, the timers and descriptors a plugin asks the host to run.
//! - [`mod@unit`]: `IUnitInfo`, `IProgramListData`, `IUnitData`: the units, the program lists and their data;
//! - [`note_expression`]: `INoteExpressionController`, `IKeyswitchController`,
//!   `INoteExpressionPhysicalUIMapping`;
//! - [`midi_mapping`]: `IMidiMapping`, `IMidiMapping2`, `IMidiLearn`, `IMidiLearn2`;
//! - [`channel_context`]: `IInfoListener`; [`representation`]: `IXmlRepresentationController`;
//!   [`automation_state`]: `IAutomationState`; [`prefetch`]: `IPrefetchableSupport`; [`param_names`]:
//!   `IParameterFunctionName` and `IRemapParamID`.
//! - [`data_exchange`]: `IDataExchangeHandler` and `IDataExchangeReceiver`: the blocks a plugin's processor sends its
//!   controller, and the app's part in delivering them.

pub mod automation_state;
pub mod channel_context;
pub mod context_menu;
pub mod controller;
pub mod data_exchange;
pub mod gui;
mod io;
pub mod messaging;
pub mod midi_mapping;
pub mod note_expression;
pub mod param_names;
pub mod prefetch;
pub mod representation;
#[cfg(target_os = "linux")]
#[cfg_attr(docsrs, doc(cfg(target_os = "linux")))]
pub mod run_loop;
pub mod state;
pub mod unit;
mod walk;

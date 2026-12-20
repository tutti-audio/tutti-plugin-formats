//! `param-hovered.h` (draft, `clap.param-hovered/1`): the parameter whose control the user's pointer is over.
//!
//! The extension is the host's: a plugin tells the host with `update`, which arrives in
//! [`Notices::hovered`](crate::host::Notices::hovered) as the last call ([`Hover::Nothing`](crate::host::Hover::Nothing) is a call with
//! `CLAP_INVALID_ID`: nothing hovered). The host offers it with
//! [`HostExtensions::PARAM_HOVERED`](crate::host::HostExtensions::PARAM_HOVERED).
//!
//! The module has no items: a host shows what the plugin points at (a highlight on its own control, a help
//! line) when it is told.
//!
//! # What the host must do
//!
//! After [`Plugin::take_notices`](crate::plugin::Plugin::take_notices), look at
//! [`Notices::hovered`](crate::host::Notices::hovered). `None` is no call since the last take;
//! `Some(Hover::Nothing)` is a call with `CLAP_INVALID_ID`, so nothing is hovered now; `Some(Hover::Param(id))`
//! is the [`ParamId`] under the pointer. A notice is a level: only the last call is kept.
//!
//! ```no_run
//! use tutti_clap::host::{Hover, Notices};
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! fn hovered(plugin: &Plugin<Inactive>) -> Option<Hover> {
//!     let notices: Notices = plugin.take_notices();
//!     notices.hovered
//! }
//! ```
//!
//! [`ParamId`]: crate::tutti_units::ParamId

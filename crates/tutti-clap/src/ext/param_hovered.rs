//! `param-hovered.h` (draft, `clap.param-hovered/1`): the parameter whose control the user's pointer is over.
//!
//! The extension is the host's: a plugin tells the host with `update`, which arrives in
//! [`Notices::hovered`](crate::host::Notices::hovered) as the last call (`Some(None)` is a call with
//! `CLAP_INVALID_ID`: nothing hovered). The host offers it with
//! [`HostExtensions::PARAM_HOVERED`](crate::host::HostExtensions::PARAM_HOVERED).

//! `posix-fd-support.h`: file descriptors a plugin asks the host to watch (unix).
//!
//! The binding keeps the registrations ([`Plugin::fds`](crate::plugin::Plugin::fds)) and raises
//! [`Changed::FDS`](crate::host::Changed::FDS) when they change; it never polls. The app watches the
//! descriptors in its own loop and calls [`PluginPosixFdSupport::on_fd`] when one is ready.
//!
//! A plugin that waits on a socket or a pipe on the main thread asks the host to watch the descriptor in the
//! host's own event loop instead of blocking. The module exists on unix only.
//!
//! # Using it
//!
//! 1. Offer [`HostExtensions::POSIX_FD_SUPPORT`](crate::host::HostExtensions::POSIX_FD_SUPPORT) with
//!    [`Host::offer`](crate::host::Host::offer).
//! 2. After [`Changed::FDS`](crate::host::Changed::FDS) shows in
//!    [`Notices::changed`](crate::host::Notices::changed), read [`Plugin::fds`](crate::plugin::Plugin::fds)
//!    and set the app's watches to match: each entry is a descriptor and the [`PosixFdFlags`] the plugin
//!    wants (a registration, a modification and an unregistration all raise the same flag).
//! 3. When a descriptor is ready, call [`PluginPosixFdSupport::on_fd`] with it and the flags that happened,
//!    on the main thread. Get the view from
//!    [`Plugin::posix_fd_support`](crate::plugin::Plugin::posix_fd_support) on an
//!    [`Inactive`](crate::plugin::Inactive) or [`Active`](crate::plugin::Active) plugin.
//!
//! # What the host must do
//!
//! The flag promises the plugin its descriptors are watched until it unregisters them. The callback is
//! level-triggered ([`PosixFdFlags`]): a descriptor that stays writable keeps producing `on_fd` until the
//! plugin modifies its registration to drop [`WRITE`](PosixFdFlags::WRITE). The binding never closes a
//! descriptor: it belongs to the plugin.
//!
//! The [`Fds`] guard holds the table: while it lives, the plugin's `register_fd`, `modify_fd` and
//! `unregister_fd` are refused, and so is every other main-thread host call that needs the same state
//! (`track_info.get`, the mini-curve hints, any command a plugin queues); each is counted in
//! [`Plugin::refused_while_borrowed`](crate::plugin::Plugin::refused_while_borrowed).
//!
//! # Examples
//!
//! Report every watched descriptor as readable:
//!
//! ```no_run
//! use tutti_clap::ext::posix_fd_support::PosixFdFlags;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! fn ready(plugin: &mut Plugin<Inactive>) {
//!     let watched: Vec<_> = plugin
//!         .fds()
//!         .iter()
//!         .filter(|(_, wanted)| wanted.contains(PosixFdFlags::READ))
//!         .map(|&(fd, _)| fd)
//!         .collect();
//!     if let Some(mut support) = plugin.posix_fd_support() {
//!         for fd in watched {
//!             support.on_fd(fd, PosixFdFlags::READ);
//!         }
//!     }
//! }
//! ```

use std::cell::Ref;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::os::fd::RawFd;

use bitflags::bitflags;
use clap_sys::ext::posix_fd_support::{
    CLAP_EXT_POSIX_FD_SUPPORT, CLAP_POSIX_FD_ERROR, CLAP_POSIX_FD_READ, CLAP_POSIX_FD_WRITE,
    clap_plugin_posix_fd_support,
};

use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

bitflags! {
    /// The events of a descriptor: what a plugin is interested in, and what happened.
    ///
    /// The callback is level-triggered: a writable descriptor keeps producing `on_fd` until the plugin
    /// modifies its registration to drop [`WRITE`](Self::WRITE).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct PosixFdFlags: u32 {
        /// The descriptor is readable.
        const READ = CLAP_POSIX_FD_READ;
        /// The descriptor is writable.
        const WRITE = CLAP_POSIX_FD_WRITE;
        /// The descriptor has an error.
        const ERROR = CLAP_POSIX_FD_ERROR;
    }
}

/// The descriptors a plugin registered with the events it wants, read through
/// [`Plugin::fds`](crate::plugin::Plugin::fds): a guard that dereferences to the slice, in registration order.
///
/// While the guard is alive the plugin's `register_fd`, `modify_fd` and `unregister_fd` are refused (they
/// answer false), and so is every other main-thread host call that needs the instance's main-thread state
/// (`track_info.get`, the mini-curve hints, the commands a plugin queues, the timer registrations). Each is
/// counted in [`Plugin::refused_while_borrowed`](crate::plugin::Plugin::refused_while_borrowed), because a
/// plugin may call them from its own event handling. Drop the guard before the app's event loop
/// runs, and read again after [`Changed::FDS`](crate::host::Changed::FDS).
///
/// It is not `Send`: a plugin's main-thread tables stay on the main thread.
pub struct Fds<'a>(pub(crate) Ref<'a, [(RawFd, PosixFdFlags)]>);

impl Deref for Fds<'_> {
    type Target = [(RawFd, PosixFdFlags)];

    fn deref(&self) -> &[(RawFd, PosixFdFlags)] {
        &self.0
    }
}

impl fmt::Debug for Fds<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The plugin's descriptor hook (`clap_plugin_posix_fd_support`): [`on_fd`](Self::on_fd), `[main-thread]`.
///
/// The module docs are the guide.
#[derive(Debug)]
pub struct PluginPosixFdSupport<'a, C> {
    view: View<'a, clap_plugin_posix_fd_support>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginPosixFdSupport<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_POSIX_FD_SUPPORT])?,
            _context: PhantomData,
        })
    }

    /// Tells the plugin descriptor `fd` has the events `flags` (`on_fd`, `[main-thread]`). The descriptor is
    /// one of [`Plugin::fds`](crate::plugin::Plugin::fds); a plugin with no `on_fd` is not called.
    pub fn on_fd(&mut self, fd: RawFd, flags: PosixFdFlags) {
        if let Some(call) = self.view.ext().on_fd {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), fd, flags.bits()) };
        }
    }
}

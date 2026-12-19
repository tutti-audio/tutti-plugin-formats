//! `posix-fd-support.h`: file descriptors a plugin asks the host to watch (unix).
//!
//! The binding keeps the registrations ([`Plugin::fds`](crate::plugin::Plugin::fds)) and raises
//! [`Changed::FDS`](crate::host::Changed::FDS) when they change; it never polls. The app watches the
//! descriptors in its own loop and calls [`PluginPosixFdSupport::on_fd`] when one is ready.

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
/// answer false and are counted in [`Plugin::host_events_lost`](crate::plugin::Plugin::host_events_lost)),
/// because a plugin may call them from its own event handling. Drop the guard before the app's event loop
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

/// The plugin's descriptor hook (`clap_plugin_posix_fd_support`).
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

    /// Tells the plugin descriptor `fd` has the events `flags` (`on_fd`, `[main-thread]`).
    pub fn on_fd(&mut self, fd: RawFd, flags: PosixFdFlags) {
        if let Some(call) = self.view.ext().on_fd {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), fd, flags.bits()) };
        }
    }
}

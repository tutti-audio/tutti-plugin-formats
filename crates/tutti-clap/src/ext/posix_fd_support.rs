use std::cell::Ref;
use std::fmt;
use std::marker::PhantomData;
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
/// [`Plugin::fds`](crate::Plugin::fds): a guard that reads them in registration order ([`iter`](Fds::iter), [`as_slice`](Fds::as_slice)).
///
/// While the guard is alive the plugin's `register_fd`, `modify_fd` and `unregister_fd` are refused (they
/// answer false), and so is every other main-thread host call that needs the instance's main-thread state
/// (`track_info.get`, the mini-curve hints, the commands a plugin queues, the timer registrations). Each is
/// counted in [`Counts::busy_calls`](crate::Counts::busy_calls), because a
/// plugin may call them from its own event handling. Drop the guard before the app's event loop
/// runs, and read again after [`Changed::FDS`](crate::Changed::FDS).
///
/// It is not `Send`: a plugin's main-thread tables stay on the main thread.
pub struct Fds<'a>(pub(crate) Ref<'a, [(RawFd, PosixFdFlags)]>);

impl Fds<'_> {
    /// The descriptors, in registration order.
    #[must_use]
    pub fn as_slice(&self) -> &[(RawFd, PosixFdFlags)] {
        &self.0
    }

    /// An iterator over the descriptors, in registration order.
    pub fn iter(&self) -> std::slice::Iter<'_, (RawFd, PosixFdFlags)> {
        self.0.iter()
    }

    /// How many descriptors there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'g> IntoIterator for &'g Fds<'_> {
    type Item = &'g (RawFd, PosixFdFlags);
    type IntoIter = std::slice::Iter<'g, (RawFd, PosixFdFlags)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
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
    /// one of [`Plugin::fds`](crate::Plugin::fds); a plugin with no `on_fd` is not called.
    ///
    /// [`Plugin::fd_ready`](crate::Plugin::fd_ready) calls it only for a descriptor that is registered.
    pub fn on_fd(&mut self, fd: RawFd, flags: PosixFdFlags) {
        if let Some(call) = self.view.ext().on_fd {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), fd, flags.bits()) };
        }
    }
}

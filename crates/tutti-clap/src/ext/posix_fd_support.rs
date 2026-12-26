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
    /// The callback is level-triggered: a writable descriptor keeps producing `on_fd` until the
    /// plugin modifies its registration to drop [`WRITE`](Self::WRITE).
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
/// [`Plugin::fds`](crate::Plugin::fds): a guard that reads them in registration order
/// ([`iter`](Fds::iter), [`as_slice`](Fds::as_slice)).
///
/// While the guard is alive the plugin's `register_fd`, `modify_fd` and `unregister_fd` are refused
/// (they answer false), and so is every other main-thread host call that needs the instance's
/// main-thread state (`track_info.get`, the mini-curve hints, the commands a plugin queues, the
/// timer registrations). Each is counted in [`Counts::busy_calls`](crate::Counts::busy_calls),
/// because a plugin may call them from its own event handling. Drop the guard before the app's
/// event loop runs, and read again after [`Changed::FDS`](crate::Changed::FDS).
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

/// Wakes a plugin when a file descriptor it waits on has data, so its window stays responsive.
///
/// A *file descriptor* is the number Unix gives an open file, socket or pipe. A plugin's window
/// toolkit registers one to hear from the window system. An app usually calls
/// [`Plugin::fd_ready`](crate::Plugin::fd_ready), and asks for this type with
/// [`Plugin::posix_fd_support`](crate::Plugin::posix_fd_support) only to skip that check. This is
/// `clap_plugin_posix_fd_support`, `[main-thread]`.
///
/// # Examples
///
/// What an app's event loop does with the plugin's descriptors:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::PosixFdFlags;
///
/// // Wait on these with the app's own poll call.
/// assert!(plugin.fds().is_empty(), "this plugin registered none");
///
/// // One that was not registered never reaches the plugin.
/// assert!(!plugin.fd_ready(0, PosixFdFlags::READ));
/// # Ok(())
/// # }
/// ```
///
/// Reporting every descriptor the plugin reads as readable:
///
/// ```no_run
/// use tutti_clap::PosixFdFlags;
/// use tutti_clap::{Inactive, Plugin};
///
/// fn ready(plugin: &mut Plugin<Inactive>) {
///     let waiting: Vec<_> = plugin
///         .fds()
///         .iter()
///         .filter(|(_, wanted)| wanted.contains(PosixFdFlags::READ))
///         .map(|&(fd, _)| fd)
///         .collect();
///     if let Some(mut support) = plugin.posix_fd_support() {
///         for fd in waiting {
///             support.on_fd(fd, PosixFdFlags::READ);
///         }
///     }
/// }
/// ```
///
/// # Platform-specific behavior
///
/// The type exists on Unix only.
///
/// # Using it
///
/// A plugin that waits on a socket or a pipe on the main thread asks the host to wait on the
/// descriptor in the host's own event loop instead of blocking. The binding keeps the registrations
/// ([`Plugin::fds`](crate::Plugin::fds)) and raises [`Changed::FDS`](crate::Changed::FDS) when they
/// change; it never polls.
///
/// 1. Offer [`HostExtensions::POSIX_FD_SUPPORT`](crate::HostExtensions::POSIX_FD_SUPPORT) with
///    [`Host::with_extensions`](crate::Host::with_extensions).
/// 2. After [`Changed::FDS`](crate::Changed::FDS) shows in
///    [`Notices::changed`](crate::Notices::changed), read [`Plugin::fds`](crate::Plugin::fds) and
///    set what the app waits on to match. Each entry is a descriptor and the [`PosixFdFlags`] the
///    plugin wants; a registration, a modification and an unregistration all raise the same flag.
/// 3. When a descriptor is ready, call [`Plugin::fd_ready`](crate::Plugin::fd_ready) or
///    [`on_fd`](Self::on_fd) with it and the flags that happened, on the main thread.
///
/// # What the host must do
///
/// The flag promises the plugin the app waits on its descriptors until it unregisters them. The
/// callback is level-triggered ([`PosixFdFlags`]). The binding never closes a descriptor: it
/// belongs to the plugin. Drop the [`Fds`] guard before calling into the plugin.
///
/// # Specification
///
/// `posix-fd-support.h`.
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

    /// Tells the plugin descriptor `fd` has the events `flags` (`on_fd`, `[main-thread]`). The
    /// descriptor is one of [`Plugin::fds`](crate::Plugin::fds); a plugin with no `on_fd` is not
    /// called.
    ///
    /// [`Plugin::fd_ready`](crate::Plugin::fd_ready) calls it only for a descriptor that is
    /// registered.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::PosixFdFlags;
    ///
    /// let registered: Vec<_> = plugin.fds().iter().map(|&(fd, _)| fd).collect();
    /// let mut support = plugin.posix_fd_support().ok_or("no descriptors")?;
    /// for fd in registered {
    ///     support.on_fd(fd, PosixFdFlags::READ);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn on_fd(&mut self, fd: RawFd, flags: PosixFdFlags) {
        if let Some(call) = self.view.ext().on_fd {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), fd, flags.bits()) };
        }
    }
}

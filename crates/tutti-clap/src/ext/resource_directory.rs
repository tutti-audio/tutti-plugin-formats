//! `resource-directory.h` (draft, `clap.resource-directory/1`): a directory the host gives a plugin for its
//! files.
//!
//! A plugin with files of its own (samples, wavetables, a user's presets) can keep them beside the project
//! instead of in a global folder, so a project moves with its resources. The plugin asks the host for a
//! directory; the host answers with a path it owns, and later asks the plugin to collect its files into it
//! or to list the ones it uses there. Two directories exist: a *shared* one, common to every instance of
//! the plugin (read-only content), and an *exclusive* one, the instance's own (read-write content, copied
//! with the instance). This is a draft: it may change in any CLAP release.
//!
//! # The host's duty
//!
//! 1. Offer the extension with
//!    [`Host::with_resource_directories`](crate::host::Host::with_resource_directories), naming the
//!    [`DirectoryAccesses`] the app serves. A plugin's request for an access the app never offered is
//!    answered false and is not queued.
//! 2. Read [`HostEvent::RequestDirectory`](crate::host::HostEvent::RequestDirectory) and
//!    [`HostEvent::ReleaseDirectory`](crate::host::HostEvent::ReleaseDirectory) from
//!    [`Plugin::host_events`](crate::plugin::Plugin::host_events), on the main thread.
//! 3. Answer a request with [`set_directory`](PluginResourceDirectory::set_directory): create the directory
//!    (the path must be absolute) and give it to the plugin. A release means the plugin is done with the
//!    directory, so the app may clean it up. The directory stays valid until the app sets another or the
//!    plugin is destroyed; `None` clears it.
//!
//! # Using the plugin side
//!
//! Take the view with [`Plugin::resource_directory`](crate::plugin::Plugin::resource_directory) on an
//! inactive or an active plugin (`[main-thread]`; `None` when the plugin has no such extension). Before the
//! project is saved or the instance is copied, call [`collect`](PluginResourceDirectory::collect) so the
//! plugin puts its resources into the directory; [`files`](PluginResourceDirectory::files) lists, relative
//! to the shared directory, the files the plugin uses there, which the app may delete when no plugin
//! needs them.
//!
//! The host-event queue is bounded
//! ([`Host::with_command_capacity`](crate::host::Host::with_command_capacity)); what it refuses is counted
//! in [`Counts::host_events_lost`](crate::plugin::Counts::host_events_lost).
//!
//! # Errors
//!
//! [`set_directory`](PluginResourceDirectory::set_directory) is [`ErrorKind::InvalidInput`] for a path that
//! is not absolute or holds a NUL and [`ErrorKind::Malformed`] for a plugin with no `set_directory`; an item
//! of [`files`](PluginResourceDirectory::files) is [`ErrorKind::Malformed`].
//!
//! # Examples
//!
//! ```no_run
//! use std::path::Path;
//!
//! use tutti_clap::ext::resource_directory::{Collect, DirectoryAccess};
//! use tutti_clap::host::HostEvent;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! // Serve each directory the plugin asks for under `root`, and list the shared files it uses.
//! fn serve(plugin: &mut Plugin<Inactive>, root: &Path) -> Result<(), tutti_clap::Error> {
//!     let events: Vec<_> = plugin.host_events().collect(); // the loop below calls the plugin again
//!     for event in events {
//!         if let HostEvent::RequestDirectory { access } = event {
//!             let dir = root.join(match access {
//!                 DirectoryAccess::Shared => "shared",
//!                 _ => "exclusive",
//!             });
//!             let _ = std::fs::create_dir_all(&dir);
//!             if let Some(mut resources) = plugin.resource_directory() {
//!                 resources.set_directory(Some(&dir), access)?;
//!                 resources.collect(Collect::UserContent);
//!             }
//!         }
//!     }
//!     if let Some(mut resources) = plugin.resource_directory() {
//!         for file in resources.files() {
//!             println!("uses {}", file?.display());
//!         }
//!     }
//!     Ok(())
//! }
//! # let _ = serve;
//! ```

use std::ffi::CString;
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::path::{Component, Path, PathBuf};

use clap_sys::ext::draft::resource_directory::{
    CLAP_EXT_RESOURCE_DIRECTORY, clap_plugin_resource_directory,
};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// How a resource directory is shared (`is_shared`).
///
/// A shared directory is common to every plugin instance (read-only content); an exclusive one is the
/// instance's (read-write content; it is duplicated with the instance).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DirectoryAccess {
    /// Shared among all plugin instances.
    Shared,
    /// Exclusive to one instance.
    Exclusive,
}

impl DirectoryAccess {
    /// CLAP's `is_shared`.
    #[must_use]
    pub fn is_shared(self) -> bool {
        self == Self::Shared
    }

    pub(crate) fn from_shared(is_shared: bool) -> Self {
        if is_shared {
            Self::Shared
        } else {
            Self::Exclusive
        }
    }
}

/// What [`PluginResourceDirectory::collect`] asks the plugin to put into the directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Collect {
    /// Every resource, the plugin's factory content included.
    All,
    /// The resources the user made or changed: collecting the plugin's factory content is not necessary
    /// (resource-directory.h).
    UserContent,
}

bitflags::bitflags! {
    /// A set of [`DirectoryAccess`]es: the ones the app serves ([`Host::with_resource_directories`]).
    ///
    /// [`Host::with_resource_directories`]: crate::host::Host::with_resource_directories
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct DirectoryAccesses: u8 {
        /// [`DirectoryAccess::Shared`].
        const SHARED = 1;
        /// [`DirectoryAccess::Exclusive`].
        const EXCLUSIVE = 2;
    }
}

impl DirectoryAccess {
    /// This access as a one-flag set.
    #[must_use]
    pub fn flag(self) -> DirectoryAccesses {
        match self {
            Self::Shared => DirectoryAccesses::SHARED,
            Self::Exclusive => DirectoryAccesses::EXCLUSIVE,
        }
    }
}

/// The plugin's resource directory (`clap_plugin_resource_directory`); the module page has the how-to.
/// Every call is `[main-thread]`, in an inactive or an active plugin.
///
/// What the plugin asks of the host arrives as
/// [`HostEvent::RequestDirectory`](crate::host::HostEvent::RequestDirectory) and
/// [`HostEvent::ReleaseDirectory`](crate::host::HostEvent::ReleaseDirectory); the app answers a request with
/// [`set_directory`](Self::set_directory).
#[derive(Debug)]
pub struct PluginResourceDirectory<'a, C> {
    view: View<'a, clap_plugin_resource_directory>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginResourceDirectory<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_RESOURCE_DIRECTORY])?,
            _context: PhantomData,
        })
    }

    /// Sets the directory the plugin saves its resources in, or clears it with `None`
    /// (`[main-thread]`). It stays valid until overridden or the plugin is destroyed. CLAP's call is `void`;
    /// the `Result` is the binding's own argument check.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when the path is not absolute ("path must be
    /// absolute", resource-directory.h) or holds a NUL; [`ErrorKind::Malformed`] when the plugin has no
    /// `set_directory`.
    pub fn set_directory(
        &mut self,
        path: Option<&Path>,
        access: DirectoryAccess,
    ) -> Result<(), Error> {
        const CALL: &str = "set the resource directory";
        let c_path = path
            .map(|p| {
                if !p.is_absolute() {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        CALL,
                        "the path must be absolute",
                    ));
                }
                CString::new(p.as_os_str().as_encoded_bytes()).map_err(|e| {
                    Error::with_source(ErrorKind::InvalidInput, CALL, "the path holds a NUL", e)
                })
            })
            .transpose()?;
        let set = self.view.ext().set_directory.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                CALL,
                "the plugin has no set_directory",
            )
        })?;
        // SAFETY: the plugin's own function; the path is null or NUL-terminated and lives until it returns.
        unsafe {
            set(
                self.view.plugin(),
                c_path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
                access.is_shared(),
            );
        }
        Ok(())
    }

    /// Asks the plugin to put its resources into the directory (`[main-thread]`); `what` says whether
    /// its factory content is included. Does nothing when the plugin has no `collect`; CLAP's call returns nothing, so there
    /// is no error to report.
    pub fn collect(&mut self, what: Collect) {
        if let Some(collect) = self.view.ext().collect {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { collect(self.view.plugin(), what == Collect::All) };
        }
    }

    /// The files the plugin uses in the shared directory, as paths relative to it (`[main-thread]`): the
    /// count is read now, and each item asks the plugin for one index, growing the binding's own buffer for
    /// a path longer than it (up to a bound of a mebibyte). A plugin with no `get_files_count` has none.
    ///
    /// An item is an [`ErrorKind::Malformed`] `Err` when the plugin has no `get_file_path`, answers -1 for
    /// an index below the count, answers a path that is not UTF-8, is longer than the bound or changes
    /// length between the two asks, or answers a path that is absolute, rooted or has a `..` component (the
    /// host may delete files by these paths, so a path leaving the directory is refused).
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants every
    /// readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the first with `?`.
    pub fn files(&mut self) -> Files<'_> {
        let end = self.view.ext().get_files_count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        });
        Files {
            plugin: self.view.plugin(),
            get: self.view.ext().get_file_path,
            buffer: vec![0; 256],
            next: 0,
            end,
            _borrow: PhantomData,
        }
    }
}

/// The longest path the binding reads: a plugin that asks for more is refused.
const MAX_PATH: usize = 1 << 20;

/// The shared files of a plugin: [`PluginResourceDirectory::files`].
pub struct Files<'a> {
    plugin: *const clap_sys::plugin::clap_plugin,
    get: GetFilePath,
    buffer: Vec<u8>,
    next: u32,
    end: u32,
    _borrow: PhantomData<&'a mut ()>,
}

type GetFilePath = Option<
    unsafe extern "C" fn(
        *const clap_sys::plugin::clap_plugin,
        u32,
        *mut std::ffi::c_char,
        u32,
    ) -> i32,
>;

impl fmt::Debug for Files<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Files")
            .field("remaining", &(self.end - self.next))
            .finish_non_exhaustive()
    }
}

impl Files<'_> {
    fn read(&mut self, index: u32) -> Result<PathBuf, Error> {
        const CALL: &str = "read a resource file path";
        let malformed = |what| Error::new(ErrorKind::Malformed, CALL, what);
        let get = self
            .get
            .ok_or_else(|| malformed("the plugin has no get_file_path"))?;
        for _ in 0..2 {
            let capacity = u32::try_from(self.buffer.len()).unwrap_or(u32::MAX);
            // SAFETY: the plugin's own function, on the main thread; the buffer is writable for `capacity`
            // bytes.
            let n = unsafe {
                get(
                    self.plugin,
                    index,
                    self.buffer.as_mut_ptr().cast(),
                    capacity,
                )
            };
            let Ok(n) = usize::try_from(n) else {
                return Err(malformed(
                    "the plugin has no path for an index below the count",
                ));
            };
            if n >= self.buffer.len() {
                // The path (and its NUL) does not fit: grow once, to what the plugin said it needs.
                if n >= MAX_PATH {
                    return Err(Error::new(
                        ErrorKind::Malformed,
                        CALL,
                        "the plugin's path is longer than the binding reads",
                    ));
                }
                self.buffer.resize(n + 1, 0);
                continue;
            }
            let bytes = &self.buffer[..n];
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(n);
            let text = std::str::from_utf8(&bytes[..end]).map_err(|e| {
                Error::with_source(
                    ErrorKind::Malformed,
                    CALL,
                    "a resource path is not UTF-8",
                    e,
                )
            })?;
            let path = Path::new(text);
            if path.is_absolute()
                || path.has_root()
                || path.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::Prefix(_) | Component::RootDir
                    )
                })
            {
                return Err(Error::new(
                    ErrorKind::Malformed,
                    CALL,
                    "a resource path must be relative and stay inside the directory",
                ));
            }
            return Ok(path.to_path_buf());
        }
        Err(malformed("the plugin's path grew while it was read"))
    }
}

impl Iterator for Files<'_> {
    type Item = Result<PathBuf, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        let index = self.next;
        self.next += 1;
        Some(self.read(index))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.end - self.next) as usize;
        (left, Some(left))
    }
}

impl ExactSizeIterator for Files<'_> {}

impl FusedIterator for Files<'_> {}

//! `resource-directory.h` (draft, `clap.resource-directory/1`): a directory the host gives a plugin for its
//! files.

use std::ffi::CString;
use std::marker::PhantomData;
use std::path::Path;

use clap_sys::ext::draft::resource_directory::{
    CLAP_EXT_RESOURCE_DIRECTORY, clap_plugin_resource_directory,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// How a resource directory is shared (`is_shared`).
///
/// A shared directory is common to every plugin instance (read-only content); an exclusive one is the
/// instance's (read-write content; it is duplicated with the instance).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

/// The plugin's resource directory (`clap_plugin_resource_directory`). Every call is `[main-thread]`.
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
    /// absolute", resource-directory.h) or holds a NUL; [`ErrorKind::Refused`] when the plugin has no
    /// `set_directory`.
    pub fn set_directory(
        &mut self,
        path: Option<&Path>,
        access: DirectoryAccess,
    ) -> Result<(), Error> {
        let operation = Operation::ResourceDirectorySet;
        let c_path = path
            .map(|p| {
                if !p.is_absolute() {
                    return Err(Error::new(
                        operation,
                        ErrorKind::InvalidInput,
                        "the path must be absolute",
                    ));
                }
                CString::new(p.as_os_str().as_encoded_bytes()).map_err(|e| {
                    Error::with_source(
                        operation,
                        ErrorKind::InvalidInput,
                        "the path holds a NUL",
                        e,
                    )
                })
            })
            .transpose()?;
        let set = self.view.ext().set_directory.ok_or_else(|| {
            Error::new(
                operation,
                ErrorKind::Refused,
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

    /// Asks the plugin to put its resources into the directory (`[main-thread]`); `all` includes its
    /// factory content.
    pub fn collect(&mut self, all: bool) {
        if let Some(collect) = self.view.ext().collect {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { collect(self.view.plugin(), all) };
        }
    }

    /// How many files the plugin uses in the shared directory (`[main-thread]`); 0 without `get_files_count`.
    #[must_use]
    pub fn files_count(&mut self) -> u32 {
        self.view.ext().get_files_count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        })
    }

    /// The path of shared file `index`, relative to the directory (`[main-thread]`), written into `out`.
    ///
    /// The path borrows `out`. `None` when the plugin answers -1, a length over `out`, or a path that is not
    /// UTF-8.
    #[must_use]
    pub fn file_path<'o>(&mut self, index: u32, out: &'o mut [u8]) -> Option<&'o Path> {
        let get = self.view.ext().get_file_path?;
        let capacity = u32::try_from(out.len()).unwrap_or(u32::MAX);
        // SAFETY: the plugin's own function; `out` is writable for `capacity` bytes.
        let n = unsafe { get(self.view.plugin(), index, out.as_mut_ptr().cast(), capacity) };
        let n = usize::try_from(n).ok().filter(|&n| n <= out.len())?;
        let written: &'o [u8] = out;
        let bytes = &written[..n];
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(n);
        std::str::from_utf8(&bytes[..end]).ok().map(Path::new)
    }
}

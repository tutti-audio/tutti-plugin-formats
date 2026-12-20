//! `clap_plugin_invalidation_factory` (factory/draft/plugin-invalidation.h): where a library's plugin files
//! live, so a host knows when to scan again.
//!
//! A host keeps a database of the plugins it found. When a library installs a new plugin, or the user adds a
//! preset pack, the database goes stale. The factory tells the host which directories and file names (a
//! glob each) hold what the library's plugins depend on, so the host can watch them and scan again when one
//! changes, instead of scanning everything on every start. This is a draft: it may change in any CLAP
//! release.
//!
//! # Using it
//!
//! 1. Open the library with [`Entry::open`](crate::entry::Entry::open) and take the factory with
//!    [`Entry::plugin_invalidation_factory`]: `None` when the library has none. The factory is
//!    `Send + Sync` (its methods are `[thread-safe]`), so a scanner thread may hold it.
//! 2. Walk the places with [`PluginInvalidationFactory::sources`]: each [`InvalidationSource`] is an
//!    absolute directory, a glob matched against file names there (no path) and whether subdirectories
//!    count.
//! 3. Watch them with the OS's file watcher (the binding has none). When a matching file changes, call
//!    [`PluginInvalidationFactory::refresh`]; if it answers `false`, the plugin needs to be reloaded, so
//!    close the plugins made from the library and open it again.
//!
//! The host has no flag or event for this extension: the factory is read, never called back.
//!
//! # Errors
//!
//! An item of [`sources`](PluginInvalidationFactory::sources) is [`ErrorKind::Malformed`] when the factory
//! refuses an index it counted, has no `get`, or answers a source with a null or non-UTF-8 directory or
//! glob, or a directory that is not absolute.
//!
//! # Examples
//!
//! ```no_run
//! use std::path::PathBuf;
//!
//! use tutti_clap::entry::Entry;
//!
//! // The directories to watch for a library, skipping a source the library got wrong.
//! fn watched(entry: &Entry) -> Vec<PathBuf> {
//!     let Some(factory) = entry.plugin_invalidation_factory() else { return Vec::new() };
//!     factory
//!         .sources()
//!         .filter_map(Result::ok)
//!         .map(|source| source.directory)
//!         .collect()
//! }
//! # let _ = watched;
//! ```

use std::ffi::{CStr, c_char};
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::ptr::NonNull;

use clap_sys::factory::draft::plugin_invalidation::{
    clap_plugin_invalidation_factory, clap_plugin_invalidation_source,
};

use crate::entry::Entry;
use crate::error::{Error, ErrorKind, Operation};

/// A place a library's plugin files are found (`clap_plugin_invalidation_source`): a change in a file there
/// means the library's plugins may have changed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InvalidationSource {
    /// The directory to watch, absolute.
    pub directory: PathBuf,
    /// The glob matched against file names (the `*`, `?` and `[...]` of a shell glob, without a path).
    pub filename_glob: String,
    /// Whether the subdirectories are scanned too.
    pub recursive_scan: bool,
}

/// A library's plugin invalidation factory, borrowed from its [`Entry`].
///
/// It is `Send + Sync`: plugin-invalidation.h makes its methods `[thread-safe]`. The [`Sources`] iterator it
/// hands out is `!Send`: one walk stays on one thread.
#[derive(Debug)]
pub struct PluginInvalidationFactory<'a> {
    raw: NonNull<clap_plugin_invalidation_factory>,
    _entry: PhantomData<&'a Entry>,
}

// SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded, and CLAP makes
// its methods `[thread-safe]`.
unsafe impl Send for PluginInvalidationFactory<'_> {}
// SAFETY: as above.
unsafe impl Sync for PluginInvalidationFactory<'_> {}

impl Entry {
    /// The library's plugin invalidation factory (`clap.plugin-invalidation-factory/1`), `None` when it has
    /// none. `get_factory` is `[thread-safe]`; the module page has the how-to.
    #[must_use]
    #[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
    pub fn plugin_invalidation_factory(&self) -> Option<PluginInvalidationFactory<'_>> {
        let raw = self.raw_factory(
            clap_sys::factory::draft::plugin_invalidation::CLAP_PLUGIN_INVALIDATION_FACTORY_ID,
        )?;
        Some(PluginInvalidationFactory {
            raw: raw.cast(),
            _entry: PhantomData,
        })
    }
}

impl<'a> PluginInvalidationFactory<'a> {
    fn vtable(&self) -> &'a clap_plugin_invalidation_factory {
        // SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded.
        unsafe { self.raw.as_ref() }
    }

    /// The sources, in index order (`[thread-safe]`): the count is read now, and each item asks the
    /// factory for one index. An index the factory counted and then refuses, or a source that breaks a rule
    /// (a text that is not UTF-8, a null directory or glob, a directory that is not absolute), is an
    /// [`ErrorKind::Malformed`] `Err`, as a refused entry of `fs::read_dir` is. A factory with no `count`
    /// has no sources.
    pub fn sources(&self) -> Sources<'_> {
        let end = self.vtable().count.map_or(0, |count| {
            // SAFETY: the factory's own function with its own pointer; CLAP makes it thread-safe.
            unsafe { count(self.raw.as_ptr()) }
        });
        Sources {
            raw: self.raw,
            get: self.vtable().get,
            next: 0,
            end,
            _borrow: PhantomData,
        }
    }

    /// Refreshes the plugin files (`refresh`, `[thread-safe]`), as the invalidation of a source asked: call
    /// it when a file a source describes changed.
    ///
    /// Returns `false` when the plugin needs to be reloaded (the header's own answer; also when the factory
    /// has no `refresh`), and `true` when the library took the change without a reload.
    pub fn refresh(&self) -> bool {
        self.vtable().refresh.is_some_and(|refresh| {
            // SAFETY: the factory's own function with its own pointer.
            unsafe { refresh(self.raw.as_ptr()) }
        })
    }
}

/// The sources of a factory: [`PluginInvalidationFactory::sources`].
pub struct Sources<'a> {
    raw: NonNull<clap_plugin_invalidation_factory>,
    get: Option<
        unsafe extern "C" fn(
            *const clap_plugin_invalidation_factory,
            u32,
        ) -> *const clap_plugin_invalidation_source,
    >,
    next: u32,
    end: u32,
    _borrow: PhantomData<&'a ()>,
}

impl fmt::Debug for Sources<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sources")
            .field("remaining", &(self.end - self.next))
            .finish_non_exhaustive()
    }
}

fn text(operation: Operation, s: *const c_char) -> Result<String, Error> {
    if s.is_null() {
        return Err(Error::new(
            operation,
            ErrorKind::Malformed,
            "a source has no directory or glob",
        ));
    }
    // SAFETY: the factory gives NUL-terminated strings that stay valid while the library is loaded.
    unsafe { CStr::from_ptr(s) }
        .to_str()
        .map(str::to_owned)
        .map_err(|e| {
            Error::with_source(
                operation,
                ErrorKind::Malformed,
                "a source's text is not UTF-8",
                e,
            )
        })
}

impl Iterator for Sources<'_> {
    type Item = Result<InvalidationSource, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let operation = Operation::PluginInvalidationSource;
        let malformed = |reason| Error::new(operation, ErrorKind::Malformed, reason);
        let Some(get) = self.get else {
            return Some(Err(malformed("the factory has no get")));
        };
        // SAFETY: the factory's own function; `get` is `[thread-safe]`.
        let source = unsafe { get(self.raw.as_ptr(), index) };
        // SAFETY: a non-null source is valid for the call and its strings while the library is loaded.
        let Some(source) = (unsafe { source.as_ref() }) else {
            return Some(Err(malformed("the factory refused a source it counted")));
        };
        Some((|| {
            let directory = PathBuf::from(text(operation, source.directory)?);
            if !directory.is_absolute() {
                // plugin-invalidation.h: "the directory must be absolute".
                return Err(Error::new(
                    operation,
                    ErrorKind::Malformed,
                    "a source's directory is not absolute",
                ));
            }
            Ok(InvalidationSource {
                directory,
                filename_glob: text(operation, source.filename_glob)?,
                recursive_scan: source.recursive_scan,
            })
        })())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.end - self.next) as usize;
        (left, Some(left))
    }
}

impl ExactSizeIterator for Sources<'_> {}
impl FusedIterator for Sources<'_> {}

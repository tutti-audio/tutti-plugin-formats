//! `clap_plugin_invalidation_factory` (factory/draft/plugin-invalidation.h): where a library's plugin files
//! live, so a host knows when to scan again.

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
///
/// # Examples
///
/// ```
/// use std::path::PathBuf;
/// use tutti_clap::factory::plugin_invalidation::InvalidationSource;
///
/// let source = InvalidationSource {
///     directory: PathBuf::from("/usr/lib/clap"),
///     filename_glob: "*.clap".into(),
///     recursive_scan: false,
/// };
/// assert!(!source.recursive_scan);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
    /// none. `get_factory` is `[thread-safe]`.
    #[must_use]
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
    /// (a text that is not UTF-8, a null directory or glob, a directory that is not absolute), is an `Err`, as a refused entry of
    /// `fs::read_dir` is.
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

    /// Refreshes the plugin files (`refresh`, `[thread-safe]`), as the invalidation of a source asked.
    ///
    /// Returns `false` when the plugin needs to be reloaded (the header's own answer; also when the factory
    /// has no `refresh`).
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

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
use crate::error::{Error, ErrorKind};
use crate::ext::Indices;

/// A place a library's plugin files are found (`clap_plugin_invalidation_source`): a change in a
/// file there means the library's plugins may have changed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InvalidationSource {
    /// The directory to look in for changes, absolute.
    pub directory: PathBuf,
    /// The glob matched against file names (the `*`, `?` and `[...]` of a shell glob, without a
    /// path).
    pub filename_glob: String,
    /// Whether the subdirectories are scanned too.
    pub recursive_scan: bool,
}

/// Tells the app which folders to check, so a newly installed plugin shows up without a restart.
///
/// A shell that loads other plugins names the places it finds them. Get the factory with
/// [`Entry::plugin_invalidation_factory`](crate::Entry::plugin_invalidation_factory). This is
/// `clap_plugin_invalidation_factory`, a draft.
///
/// # Examples
///
/// Reading the places, then saying that one changed:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// let factory = entry.plugin_invalidation_factory().ok_or("no sources")?;
/// let sources = factory.sources().collect::<Result<Vec<_>, _>>()?;
/// assert_eq!(sources.len(), 2);
/// assert_eq!(sources[0].filename_glob, "*.clap");
///
/// // A file there changed. `false` would mean: reload the library.
/// let _kept = factory.refresh();
/// # Ok(())
/// # }
/// ```
///
/// The directories to follow for a library:
///
/// ```no_run
/// use std::path::PathBuf;
///
/// use tutti_clap::Entry;
///
/// // The directories to follow for a library, skipping a source the library got wrong.
/// fn directories(entry: &Entry) -> Vec<PathBuf> {
///     let Some(factory) = entry.plugin_invalidation_factory() else { return Vec::new() };
///     factory
///         .sources()
///         .filter_map(Result::ok)
///         .map(|source| source.directory)
///         .collect()
/// }
/// # let _ = directories;
/// ```
///
/// # Using it
///
/// A host keeps a database of the plugins it found, which goes stale when a library installs a new
/// plugin or the user adds a preset pack.
///
/// 1. Open the library with [`Entry::open`](crate::Entry::open) and take the factory. It is
///    `Send + Sync`, so a scanner thread may hold it.
/// 2. Walk the places with [`sources`](Self::sources): each [`InvalidationSource`] is an absolute
///    directory, a glob matched against file names there and whether subdirectories count.
/// 3. Follow them with the OS's file notifications (the binding has none). When a matching file
///    changes, call [`refresh`](Self::refresh); if it answers `false`, the plugin needs to be
///    reloaded, so close the plugins made from the library and open it again.
///
/// The host has no flag or event for this factory: it is read, never called back.
///
/// # Threads
///
/// It is `Send + Sync`: plugin-invalidation.h makes its methods `[thread-safe]`. The [`Sources`]
/// iterator it hands out is `!Send`: one walk stays on one thread.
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
    /// The library's plugin invalidation factory (`clap.plugin-invalidation-factory/1`), `None`
    /// when it has none. `get_factory` is `[thread-safe]`; [`PluginInvalidationFactory`] shows its
    /// use.
    #[must_use]
    #[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
    pub fn plugin_invalidation_factory(&self) -> Option<PluginInvalidationFactory<'_>> {
        let raw = self.raw_factory(
            clap_sys::factory::draft::plugin_invalidation::CLAP_PLUGIN_INVALIDATION_FACTORY_ID,
        )?;
        Some(PluginInvalidationFactory {
            raw: raw.non_null().cast(),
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
    /// factory for one index. An index the factory counted and then refuses, or a source that
    /// breaks a rule (a text that is not UTF-8, a null directory or glob, a directory that is not
    /// absolute), is an [`ErrorKind::Malformed`] `Err`, as a refused entry of `fs::read_dir` is. A
    /// factory with no `count` has no sources.
    pub fn sources(&self) -> Sources<'_> {
        let end = self.vtable().count.map_or(0, |count| {
            // SAFETY: the factory's own function with its own pointer; CLAP makes it thread-safe.
            unsafe { count(self.raw.as_ptr()) }
        });
        Sources {
            raw: self.raw,
            get: self.vtable().get,
            indices: Indices::new(end, READ),
            _borrow: PhantomData,
        }
    }

    /// Refreshes the plugin files (`refresh`, `[thread-safe]`), as the invalidation of a source
    /// asked: call it when a file a source describes changed.
    ///
    /// Returns `false` when the plugin needs to be reloaded (the header's own answer; also when the
    /// factory has no `refresh`), and `true` when the library took the change without a reload.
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
    indices: Indices,
    _borrow: PhantomData<&'a ()>,
}

impl fmt::Debug for Sources<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sources")
            .field("remaining", &self.indices.len())
            .finish_non_exhaustive()
    }
}

const READ: &str = "read an invalidation source";

fn text(s: *const c_char) -> Result<String, Error> {
    if s.is_null() {
        return Err(Error::new(
            ErrorKind::Malformed,
            READ,
            "a source has no directory or glob",
        ));
    }
    // SAFETY: the factory gives NUL-terminated strings that stay valid while the library is loaded.
    unsafe { CStr::from_ptr(s) }
        .to_str()
        .map(str::to_owned)
        .map_err(|e| {
            Error::with_source(
                ErrorKind::Malformed,
                READ,
                "a source's text is not UTF-8",
                e,
            )
        })
}

impl Iterator for Sources<'_> {
    type Item = Result<InvalidationSource, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = match self.indices.next()? {
            Ok(index) => index,
            Err(error) => return Some(Err(error)),
        };
        let malformed = |what| Error::new(ErrorKind::Malformed, READ, what);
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
            let directory = PathBuf::from(text(source.directory)?);
            if !directory.is_absolute() {
                // plugin-invalidation.h: "the directory must be absolute".
                return Err(Error::new(
                    ErrorKind::Malformed,
                    READ,
                    "a source's directory is not absolute",
                ));
            }
            Ok(InvalidationSource {
                directory,
                filename_glob: text(source.filename_glob)?,
                recursive_scan: source.recursive_scan,
            })
        })())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

impl ExactSizeIterator for Sources<'_> {}
impl FusedIterator for Sources<'_> {}

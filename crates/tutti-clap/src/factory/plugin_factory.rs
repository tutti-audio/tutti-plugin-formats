//! `clap_plugin_factory` (factory/plugin-factory.h): the plugins a library offers.

use std::iter::FusedIterator;
use std::ptr::NonNull;

use clap_sys::factory::plugin_factory::clap_plugin_factory;

use crate::entry::Entry;
use crate::error::{Error, Operation};
use crate::ext::track_info::TrackInfo;
use crate::host::Host;
use crate::plugin::{Descriptor, Inactive, Plugin, read_descriptor};

/// The plugin descriptors of a [`PluginFactory`]: see [`PluginFactory::descriptors`].
#[derive(Debug, Clone)]
pub struct PluginDescriptors<'f, 'a> {
    factory: &'f PluginFactory<'a>,
    next: u32,
    len: u32,
}

impl Iterator for PluginDescriptors<'_, '_> {
    type Item = Result<Descriptor, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.len {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let missing = || {
            Error::malformed(
                Operation::Descriptor,
                "the factory has no descriptor for an index below its count",
            )
        };
        let Some(get) = self.factory.vtable().get_plugin_descriptor else {
            return Some(Err(missing()));
        };
        // SAFETY: the factory's own function; CLAP makes it thread-safe, and the descriptor and its strings
        // stay valid while the library is loaded.
        let read = unsafe { read_descriptor(get(self.factory.raw.as_ptr(), index)) };
        Some(read.and_then(|descriptor| descriptor.ok_or_else(missing)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.len - self.next) as usize;
        (left, Some(left))
    }
}

impl ExactSizeIterator for PluginDescriptors<'_, '_> {}

impl FusedIterator for PluginDescriptors<'_, '_> {}

/// A library's plugin factory, borrowed from its [`Entry`].
///
/// # Examples
///
/// ```no_run
/// use tutti_clap::entry::Entry;
///
/// let entry = Entry::open("/usr/lib/clap/example.clap")?;
/// let factory = entry.plugin_factory().expect("a plugin factory");
/// for descriptor in factory.descriptors() {
///     println!("{}", descriptor?.id);
/// }
/// # Ok::<(), tutti_clap::Error>(())
/// ```
///
/// It is `Send + Sync`: plugin-factory.h makes every method of the factory `[thread-safe]` (`create_plugin`
/// included; the plugin it makes stays on the thread of the [`Host`] it is made for), and the shared
/// borrow of the [`Entry`] is `Send + Sync`.
#[derive(Debug, Clone, Copy)]
pub struct PluginFactory<'a> {
    entry: &'a Entry,
    raw: NonNull<clap_plugin_factory>,
}

// SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded, and CLAP makes
// every method of it `[thread-safe]`; `Entry` is `Send + Sync`, so the shared borrow of it is too.
unsafe impl Send for PluginFactory<'_> {}
// SAFETY: as above.
unsafe impl Sync for PluginFactory<'_> {}

impl<'a> PluginFactory<'a> {
    pub(crate) fn new(entry: &'a Entry, raw: NonNull<clap_plugin_factory>) -> Self {
        Self { entry, raw }
    }

    fn vtable(&self) -> &clap_plugin_factory {
        // SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded.
        unsafe { self.raw.as_ref() }
    }

    /// The descriptors of the library's plugins, in index order, as owned copies (`[thread-safe]`).
    ///
    /// The iterator knows its length (CLAP's `get_plugin_count`, read once; 0 when the factory has none), is
    /// fused and clones. Every method of the factory is `[thread-safe]`, so it borrows the factory shared.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) error when the factory has no
    /// `get_plugin_descriptor` or returns null for an index below the count, a string of the descriptor is
    /// not UTF-8 (invalid text is never repaired), or the `id` or the `name`, which plugin.h makes
    /// mandatory, is null or blank; [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) when the
    /// descriptor's `clap_version` is not one a host may use
    /// ([`Error::plugin_version`](crate::Error::plugin_version) has it).
    #[must_use]
    pub fn descriptors(&self) -> PluginDescriptors<'_, 'a> {
        // SAFETY: the factory's own function with its own pointer; CLAP makes it thread-safe.
        let len = self
            .vtable()
            .get_plugin_count
            .map_or(0, |count| unsafe { count(self.raw.as_ptr()) });
        PluginDescriptors {
            factory: self,
            next: 0,
            len,
        }
    }

    /// Creates the plugin `plugin_id` and initializes it (`create_plugin` is `[thread-safe]`, `init` is
    /// `[main-thread]`: the binding calls both, on the thread of `host`).
    ///
    /// The plugin is made inactive and holds a clone of the [`Entry`], so the library stays loaded until
    /// the plugin is dropped.
    ///
    /// `track_info` is what `track_info.get` answers from `init` on (a plugin reads it "when the plugin is
    /// created"); `None` answers false. Later changes go through
    /// [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when `plugin_id` holds a NUL, the call
    /// is off the host's thread, or `track_info` cannot be given to a plugin (a NUL, a name of 256 bytes or
    /// more, a channel count above `i32::MAX`); [`ErrorKind::Refused`](crate::ErrorKind::Refused) when the
    /// factory or the plugin's `init` declines.
    pub fn create_plugin(
        &self,
        host: &Host,
        plugin_id: &str,
        track_info: Option<TrackInfo>,
    ) -> Result<Plugin<Inactive>, Error> {
        Plugin::create(self.entry, self.raw, host, plugin_id, track_info)
    }
}

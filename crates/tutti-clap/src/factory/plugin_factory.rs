use std::iter::FusedIterator;
use std::ptr::NonNull;

use clap_sys::factory::plugin_factory::clap_plugin_factory;

use crate::entry::Entry;
use crate::error::Error;
use crate::ext::Indices;
use crate::ext::track_info::TrackInfo;
use crate::host::Host;
use crate::plugin::descriptor::read_descriptor;
use crate::plugin::{Descriptor, Inactive, Plugin};

/// The plugin descriptors of a [`PluginFactory`], in index order: see [`PluginFactory::descriptors`].
#[derive(Debug, Clone)]
pub struct PluginDescriptors<'f, 'a> {
    factory: &'f PluginFactory<'a>,
    indices: Indices,
}

impl Iterator for PluginDescriptors<'_, '_> {
    type Item = Result<Descriptor, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = match self.indices.next()? {
            Ok(index) => index,
            Err(error) => return Some(Err(error)),
        };
        let missing = || {
            Error::malformed(
                "read a descriptor",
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
        self.indices.size_hint()
    }
}

impl ExactSizeIterator for PluginDescriptors<'_, '_> {}

impl FusedIterator for PluginDescriptors<'_, '_> {}

/// A library's plugin factory, borrowed from its [`Entry`]: it lists the library's plugins and creates them.
///
/// Get it with [`Entry::plugin_factory`]. It is `Copy`, and it borrows the [`Entry`] so the library stays
/// loaded while the factory is used.
///
/// # Examples
///
/// ```no_run
/// use tutti_clap::Entry;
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
    /// ([`Error::clap_version`](Error::clap_version) has it).
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants every
    /// readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the first with `?`.
    #[must_use]
    pub fn descriptors(&self) -> PluginDescriptors<'_, 'a> {
        // SAFETY: the factory's own function with its own pointer; CLAP makes it thread-safe.
        let len = self
            .vtable()
            .get_plugin_count
            .map_or(0, |count| unsafe { count(self.raw.as_ptr()) });
        PluginDescriptors {
            factory: self,
            indices: Indices::new(len, "read a descriptor"),
        }
    }

    /// Creates the plugin `plugin_id` and initializes it (`create_plugin` is `[thread-safe]`, `init` is
    /// `[main-thread]`: the binding calls both, on the thread of `host`).
    ///
    /// The plugin is made inactive and holds a clone of the [`Entry`], so the library stays loaded until
    /// the plugin is dropped.
    ///
    /// `track_info.get` answers false until [`Plugin::update_track_info`](Plugin::update_track_info);
    /// [`create_plugin_with_track_info`](Self::create_plugin_with_track_info) gives a track from `init` on.
    ///
    /// `plugin_id` is a [`Descriptor::id`] from [`descriptors`](Self::descriptors). The plugin keeps what it
    /// needs of `host`, which is not borrowed afterwards; see the module.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when `plugin_id` holds a NUL or the host's
    /// flush capacity needs more memory than there is;
    /// [`ErrorKind::WrongThread`](crate::ErrorKind::WrongThread) when the call is off the host's main thread;
    /// [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) when the factory returns no plugin and none of its
    /// descriptors has `plugin_id`; [`ErrorKind::Refused`](crate::ErrorKind::Refused) when it returns no plugin
    /// for an id it lists, or the plugin's `init` returns false; [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) when
    /// the factory has no `create_plugin`, the plugin has no `init` or no descriptor, or its descriptor is
    /// malformed as [`descriptors`](Self::descriptors) says;
    /// [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) when the plugin's descriptor has an
    /// unusable `clap_version`. A plugin that was made and then failed is destroyed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_clap::Entry;
    /// use tutti_clap::Host;
    /// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
    ///
    /// # fn demo() -> Result<(), Box<dyn std::error::Error>> {
    /// // The proof that this is the main thread: make it where the app's main-thread code starts.
    /// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// let entry = Entry::open("/usr/lib/clap/example.clap")?;
    /// let factory = entry.plugin_factory().expect("a plugin factory");
    /// let host = Host::new(main, "my-host", "0.1")?;
    /// let plugin = factory.create_plugin(&host, "com.example.synth")?;
    /// # let _ = plugin;
    /// # Ok(())
    /// # }
    /// ```
    pub fn create_plugin(&self, host: &Host, plugin_id: &str) -> Result<Plugin<Inactive>, Error> {
        Plugin::create(self.entry, self.raw, host, plugin_id, None)
    }

    /// As [`create_plugin`](Self::create_plugin), with the track the plugin is on: `track_info` is what
    /// `track_info.get` answers from `init` on (a plugin reads it "when the plugin is created"). Later changes go
    /// through [`Plugin::update_track_info`](Plugin::update_track_info).
    ///
    /// # Errors
    ///
    /// Those of [`create_plugin`](Self::create_plugin), and
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when `track_info` cannot be given to a plugin
    /// (a NUL, or a name of 256 bytes or more).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_clap::{Entry, Host, TrackInfo};
    /// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
    ///
    /// # fn demo() -> Result<(), Box<dyn std::error::Error>> {
    /// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// let entry = Entry::open("/usr/lib/clap/example.clap")?;
    /// let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// let host = Host::new(main, "my-host", "0.1")?;
    /// let track = TrackInfo::default().with_name("Drums");
    /// let plugin = factory.create_plugin_with_track_info(&host, "com.example.synth", track)?;
    /// # let _ = plugin;
    /// # Ok(())
    /// # }
    /// ```
    pub fn create_plugin_with_track_info(
        &self,
        host: &Host,
        plugin_id: &str,
        track_info: TrackInfo,
    ) -> Result<Plugin<Inactive>, Error> {
        Plugin::create(self.entry, self.raw, host, plugin_id, Some(track_info))
    }
}

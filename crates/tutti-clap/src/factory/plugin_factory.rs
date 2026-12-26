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

/// An iterator over the descriptors of a library's plugins.
///
/// This struct is created by [`PluginFactory::descriptors`].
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

/// Lists the plugins a file holds, for the app's plugin browser, and creates the one the user
/// picks.
///
/// A plugin file (a *library*) may hold several plugins. Its *factory* is what names and creates
/// them, and a *descriptor* is the name, vendor and id of one. Get the factory with
/// [`Entry::plugin_factory`]. This is `clap_plugin_factory`.
///
/// # Examples
///
/// Listing the plugins of a file:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// let factory = entry.plugin_factory().ok_or("this file holds no plugins")?;
/// let names = factory
///     .descriptors()
///     .map(|descriptor| descriptor.map(|d| d.name))
///     .collect::<Result<Vec<_>, _>>()?;
/// assert_eq!(names, ["Test Instrument", "Test Effect", "Test Third"]);
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// 1. [`Entry::open`](crate::Entry::open) the library and ask it for [`Entry::plugin_factory`],
///    which is `None` for a library that offers no plugins.
/// 2. [`descriptors`](Self::descriptors) walks the plugins in index order. A descriptor is an owned
///    copy that needs neither the factory nor the library afterwards, so a plugin scanner can list
///    a library, close it and show the result. Scanning loads the library but creates no plugin.
/// 3. [`create_plugin`](Self::create_plugin) makes the plugin whose
///    [`Descriptor::id`](crate::Descriptor::id) is given, for a [`Host`]. The result is a
///    [`Plugin<Inactive>`](Plugin): `init` has run and nothing else has.
///
/// # The factory and the host
///
/// The plugin keeps a pointer to the `clap_host` it was made with, so the binding builds one for
/// each plugin from the [`Host`] given to [`create_plugin`](Self::create_plugin): the host's name
/// and version, the extensions it [offers](Host::with_extensions), its capacities and its wake
/// ([`Host::with_notify`]). The plugin owns that state. The [`Host`] is only read during the call,
/// so one [`Host`] makes any number of plugins and may be dropped afterwards. The [`Host`] is
/// `!Send` and made from a [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker), and
/// `create_plugin` must be called on that thread because `init` is `[main-thread]`; the plugin then
/// lives on that thread.
///
/// Each plugin holds a clone of the [`Entry`], so the library stays loaded until the last plugin
/// made from it is dropped, even when the app drops its own [`Entry`] first.
///
/// # Threads
///
/// It is `Copy`, and it borrows the [`Entry`] so the library stays loaded while the factory is
/// used. It is `Send + Sync`: plugin-factory.h makes every method of the factory `[thread-safe]`
/// (`create_plugin` included), and the shared borrow of the [`Entry`] is `Send + Sync`. The plugin
/// it makes stays on the thread of the [`Host`] it is made for.
///
/// # Factories
///
/// A library opened as an [`Entry`] hands out factories: objects with a CLAP-defined
/// id that each answer one kind of question about it. This one lists and makes plugins, and
/// [`PresetDiscoveryFactory`](crate::PresetDiscoveryFactory) indexes presets. With
/// `unstable-drafts`, two more follow where plugins may be found and convert another plugin's
/// state. A factory this crate does not model is reached with
/// [`Entry::raw_factory`](crate::Entry::raw_factory), whose use is the caller's `unsafe`.
///
/// Every method of a factory is `[thread-safe]`, so the factory types are `Send + Sync`. Each
/// borrows the entry it came from, which keeps the library loaded.
///
/// Asking a file what it offers:
///
/// ```no_run
/// use tutti_clap::Entry;
///
/// let entry = Entry::open("/usr/lib/clap/example.clap")?;
/// println!("plugins: {}", entry.plugin_factory().map_or(0, |f| f.descriptors().len()));
/// println!("preset providers: {}", entry.preset_discovery_factory().is_some());
/// # Ok::<(), tutti_clap::Error>(())
/// ```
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
    /// The iterator knows its length (CLAP's `get_plugin_count`, read once; 0 when the factory has
    /// none), is fused and clones. Every method of the factory is `[thread-safe]`, so it borrows
    /// the factory shared.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) error when the factory
    /// has no `get_plugin_descriptor` or returns null for an index below the count, a string of the
    /// descriptor is not UTF-8 (invalid text is never repaired), or the `id` or the `name`, which
    /// plugin.h makes mandatory, is null or blank;
    /// [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) when the descriptor's
    /// `clap_version` is not one a host may use ([`Error::clap_version`](Error::clap_version) has
    /// it).
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants
    /// every readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the
    /// first with `?`.
    ///
    /// # Examples
    ///
    /// The features of a descriptor tell an instrument from an effect:
    ///
    /// ```no_run
    /// use tutti_clap::{Entry, plugin_feature};
    ///
    /// fn list(path: &str) -> Result<(), tutti_clap::Error> {
    ///     let entry = Entry::open(path)?;
    ///     let Some(factory) = entry.plugin_factory() else {
    ///         return Ok(());
    ///     };
    ///     for descriptor in factory.descriptors() {
    ///         let descriptor = descriptor?;
    ///         let kind = if descriptor.has_feature(plugin_feature::INSTRUMENT) {
    ///             "instrument"
    ///         } else {
    ///             "other"
    ///         };
    ///         println!(
    ///             "{} {:?} ({kind}) features: {}",
    ///             descriptor.id,
    ///             descriptor.name,
    ///             descriptor.features.join(", "),
    ///         );
    ///     }
    ///     Ok(())
    /// }
    /// # let _ = list;
    /// ```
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

    /// Creates the plugin `plugin_id` and initializes it, ready to be asked for its parameters or
    /// window.
    ///
    /// `plugin_id` is a [`Descriptor::id`] from [`descriptors`](Self::descriptors). The plugin is
    /// made inactive (not yet processing audio) and holds a clone of the [`Entry`], so the library
    /// stays loaded until the plugin is dropped. It keeps what it needs of `host`, which is not
    /// borrowed afterwards. `create_plugin` is `[thread-safe]` and `init` is `[main-thread]`: the
    /// binding calls both, on the thread of `host`.
    ///
    /// `track_info.get` answers false until
    /// [`Plugin::update_track_info`](Plugin::update_track_info);
    /// [`create_plugin_with_track_info`](Self::create_plugin_with_track_info) gives a track from
    /// `init` on.
    ///
    /// # Errors
    ///
    /// A plugin that was made and then failed is destroyed.
    ///
    /// - [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when `plugin_id` holds a NUL
    ///   or the host's flush capacity needs more memory than there is.
    /// - [`ErrorKind::WrongThread`](crate::ErrorKind::WrongThread) when the call is off the host's
    ///   main thread.
    /// - [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) when the factory returns no plugin and
    ///   none of its descriptors has `plugin_id`.
    /// - [`ErrorKind::Refused`](crate::ErrorKind::Refused) when it returns no plugin for an id it
    ///   lists, or the plugin's `init` returns false.
    /// - [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) when the factory has no
    ///   `create_plugin`, the plugin has no `init` or no descriptor, or its descriptor is malformed
    ///   as [`descriptors`](Self::descriptors) says.
    /// - [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) when the plugin's descriptor
    ///   has an unusable `clap_version`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// use tutti_clap::ErrorKind;
    ///
    /// // The proof that this is the main thread: make it where the app's main-thread code starts.
    /// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// let host = Host::new(main, "my-host", "0.1")?;
    /// let plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// assert_eq!(plugin.descriptor().name, "Test Effect");
    ///
    /// let unknown = factory.create_plugin(&host, "com.example.missing");
    /// assert_eq!(unknown.unwrap_err().kind(), ErrorKind::NotFound);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Creating the first plugin a file offers:
    ///
    /// ```no_run
    /// use tutti_clap::Entry;
    /// use tutti_clap::Host;
    /// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
    ///
    /// fn first(path: &str, main: MainThreadMarker) -> Result<(), tutti_clap::Error> {
    ///     let entry = Entry::open(path)?;
    ///     let factory = entry.plugin_factory().expect("a plugin factory");
    ///     let host = Host::new(main, "my-host", "0.1")?;
    ///     let descriptor = factory.descriptors().next().expect("a plugin")?;
    ///     let plugin = factory.create_plugin(&host, &descriptor.id)?;
    ///     println!("{}", plugin.descriptor());
    ///     Ok(())
    /// }
    /// # let _ = first;
    /// ```
    pub fn create_plugin(&self, host: &Host, plugin_id: &str) -> Result<Plugin<Inactive>, Error> {
        Plugin::create(self.entry, self.raw, host, plugin_id, None)
    }

    /// Creates a plugin that already knows the name and colour of the track it is on.
    ///
    /// This is [`create_plugin`](Self::create_plugin), where `track_info` is what `track_info.get`
    /// answers from `init` on (a plugin reads it "when the plugin is created"). Later changes go
    /// through [`Plugin::update_track_info`](Plugin::update_track_info).
    ///
    /// # Errors
    ///
    /// Those of [`create_plugin`](Self::create_plugin), and
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when `track_info` cannot be
    /// given to a plugin (a NUL, or a name of 256 bytes or more).
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// use tutti_clap::TrackInfo;
    ///
    /// let track = TrackInfo::default().with_name("Drums");
    /// let plugin = factory.create_plugin_with_track_info(&host, "tutti.test.effect", track)?;
    /// assert_eq!(plugin.descriptor().id, "tutti.test.effect");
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

//! `clap_plugin_factory` (factory/plugin-factory.h): the plugins a library offers.
//!
//! One `.clap` file may hold several plugins. The plugin factory counts them, describes each with a
//! [`Descriptor`] (id, name, vendor, features, ...), and creates one by id.
//!
//! # Using it
//!
//! 1. [`Entry::open`] the library and ask it for [`Entry::plugin_factory`], which is `None` for a library that
//!    offers no plugins.
//! 2. [`descriptors`](PluginFactory::descriptors) walks the plugins in index order. A descriptor is an owned
//!    copy: it needs neither the factory nor the library afterwards, so a plugin scanner can list a library,
//!    close it and show the result. Scanning loads the library but creates no plugin.
//! 3. [`create_plugin`](PluginFactory::create_plugin) makes the plugin whose [`Descriptor::id`] is given, for a
//!    [`Host`]. The result is a [`Plugin<Inactive>`](Plugin): `init` has run and nothing else has.
//!
//! # The factory and the host
//!
//! The plugin keeps a pointer to the `clap_host` it was made with, so the binding builds one for each plugin
//! from the [`Host`] given to [`create_plugin`](PluginFactory::create_plugin): the host's name and version, the
//! extensions it [offers](Host::offer), its capacities and its wake ([`Host::with_notify`]). The plugin owns
//! that state; the [`Host`] is only read during the call, so one [`Host`] makes any number of plugins and may be
//! dropped afterwards. The [`Host`] is `!Send` and made from a
//! [`MainThreadMarker`](crate::tutti_rt_main_thread::MainThreadMarker), and `create_plugin` must be called on
//! that thread because `init` is `[main-thread]`; the plugin then lives on that thread.
//!
//! Each plugin holds a clone of the [`Entry`], so the library stays loaded until the last plugin made from it
//! is dropped, even when the app drops its own [`Entry`] first.
//!
//! # Errors
//!
//! The plugin side that breaks the header is [`ErrorKind::Malformed`](crate::ErrorKind::Malformed): a
//! descriptor without an id or a name, a string that is not UTF-8, a factory with no `get_plugin_descriptor`.
//! A descriptor of an unusable `clap_version` is [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible).
//! A library that declines to make a plugin (an unknown id, say) is
//! [`ErrorKind::Refused`](crate::ErrorKind::Refused).
//!
//! # Examples
//!
//! List a library's plugins, with the features that tell an instrument from an effect:
//!
//! ```no_run
//! use tutti_clap::entry::Entry;
//! use tutti_clap::plugin_features;
//!
//! fn list(path: &str) -> Result<(), tutti_clap::Error> {
//!     let entry = Entry::open(path)?;
//!     let Some(factory) = entry.plugin_factory() else {
//!         return Ok(());
//!     };
//!     for descriptor in factory.descriptors() {
//!         let descriptor = descriptor?;
//!         let kind = if descriptor.features.iter().any(|f| f == plugin_features::INSTRUMENT) {
//!             "instrument"
//!         } else {
//!             "other"
//!         };
//!         println!(
//!             "{} {:?} ({kind}) features: {}",
//!             descriptor.id,
//!             descriptor.name,
//!             descriptor.features.join(", "),
//!         );
//!     }
//!     Ok(())
//! }
//! # let _ = list;
//! ```
//!
//! Create the first plugin for a host:
//!
//! ```no_run
//! use tutti_clap::entry::Entry;
//! use tutti_clap::host::{Host, HostInfo};
//! use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
//!
//! fn first(path: &str, main: MainThreadMarker) -> Result<(), tutti_clap::Error> {
//!     let entry = Entry::open(path)?;
//!     let factory = entry.plugin_factory().expect("a plugin factory");
//!     let host = Host::new(main, &HostInfo::new("my-host", "0.1"))?;
//!     let descriptor = factory.descriptors().next().expect("a plugin")?;
//!     let plugin = factory.create_plugin(&host, &descriptor.id, None)?;
//!     println!("{}", plugin.descriptor());
//!     Ok(())
//! }
//! # let _ = first;
//! ```

use std::iter::FusedIterator;
use std::ptr::NonNull;

use clap_sys::factory::plugin_factory::clap_plugin_factory;

use crate::entry::Entry;
use crate::error::{Error, Operation};
use crate::ext::track_info::TrackInfo;
use crate::host::Host;
use crate::plugin::{Descriptor, Inactive, Plugin, read_descriptor};

/// The plugin descriptors of a [`PluginFactory`], in index order: see [`PluginFactory::descriptors`].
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

/// A library's plugin factory, borrowed from its [`Entry`]: it lists the library's plugins and creates them.
///
/// Get it with [`Entry::plugin_factory`]. It is `Copy`, and it borrows the [`Entry`] so the library stays
/// loaded while the factory is used.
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
    /// `plugin_id` is a [`Descriptor::id`] from [`descriptors`](Self::descriptors). The plugin keeps what it
    /// needs of `host`, which is not borrowed afterwards; see the [module](self).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when `plugin_id` holds a NUL, the call
    /// is off the host's thread, `track_info` cannot be given to a plugin (a NUL, a name of 256 bytes or
    /// more, a channel count above `i32::MAX`), or the host's flush capacity needs more memory than there is;
    /// [`ErrorKind::Refused`](crate::ErrorKind::Refused) when the factory returns no plugin (an id it does not
    /// know) or the plugin's `init` returns false; [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) when
    /// the factory has no `create_plugin`, the plugin has no `init` or no descriptor, or its descriptor is
    /// malformed as [`descriptors`](Self::descriptors) says;
    /// [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) when the plugin's descriptor has an
    /// unusable `clap_version`. A plugin that was made and then failed is destroyed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_clap::entry::Entry;
    /// use tutti_clap::host::{Host, HostInfo};
    /// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
    ///
    /// # fn demo() -> Result<(), Box<dyn std::error::Error>> {
    /// // The proof that this is the main thread: make it where the app's main-thread code starts.
    /// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// let entry = Entry::open("/usr/lib/clap/example.clap")?;
    /// let factory = entry.plugin_factory().expect("a plugin factory");
    /// let host = Host::new(main, &HostInfo::new("my-host", "0.1"))?;
    /// let plugin = factory.create_plugin(&host, "com.example.synth", None)?;
    /// # let _ = plugin;
    /// # Ok(())
    /// # }
    /// ```
    pub fn create_plugin(
        &self,
        host: &Host,
        plugin_id: &str,
        track_info: Option<TrackInfo>,
    ) -> Result<Plugin<Inactive>, Error> {
        Plugin::create(self.entry, self.raw, host, plugin_id, track_info)
    }
}

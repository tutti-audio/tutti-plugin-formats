//! `clap_plugin_factory` (factory/plugin-factory.h): the plugins a library offers.

use std::ptr::NonNull;

use clap_sys::factory::plugin_factory::clap_plugin_factory;

use crate::entry::Entry;
use crate::error::Error;
use crate::ext::track_info::TrackInfo;
use crate::host::Host;
use crate::plugin::{Descriptor, Inactive, Plugin, read_descriptor};

/// A library's plugin factory, borrowed from its [`Entry`].
///
/// # Examples
///
/// ```no_run
/// use tutti_clap::entry::Entry;
///
/// let entry = Entry::open("/usr/lib/clap/example.clap")?;
/// let factory = entry.plugin_factory().expect("a plugin factory");
/// for index in 0..factory.plugin_count() {
///     if let Some(descriptor) = factory.plugin_descriptor(index)? {
///         println!("{}", descriptor.id);
///     }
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

    /// How many plugins the library offers (`[thread-safe]`).
    #[must_use]
    pub fn plugin_count(&self) -> u32 {
        // SAFETY: the factory's own function with its own pointer; CLAP makes it thread-safe.
        self.vtable()
            .get_plugin_count
            .map_or(0, |count| unsafe { count(self.raw.as_ptr()) })
    }

    /// The descriptor of plugin `index`, an owned copy (`[thread-safe]`); `None` when there is no such index.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) when a string of the descriptor is not UTF-8
    /// (invalid text is never repaired) or the `id` or the `name`, which plugin.h makes mandatory, is null
    /// or blank; [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) when the descriptor's
    /// `clap_version` is not one a host may use ([`Error::plugin_version`](crate::Error::plugin_version) has it).
    pub fn plugin_descriptor(&self, index: u32) -> Result<Option<Descriptor>, Error> {
        let Some(get) = self.vtable().get_plugin_descriptor else {
            return Ok(None);
        };
        // SAFETY: the factory's own function; CLAP makes it thread-safe, and the descriptor and its strings
        // stay valid while the library is loaded.
        unsafe { read_descriptor(get(self.raw.as_ptr(), index)) }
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

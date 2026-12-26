mod indexer;
mod metadata;

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char};
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::str::Utf8Error;

use clap_sys::factory::preset_discovery::{
    CLAP_PRESET_DISCOVERY_LOCATION_FILE, CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
    clap_preset_discovery_factory, clap_preset_discovery_provider,
    clap_preset_discovery_provider_descriptor,
};

use crate::entry::Entry;
use crate::error::{Error, ErrorKind};
use crate::ext::Indices;
use crate::ext::preset_load::{PresetLocation, path_to_c};
use crate::plugin::RawInterface;
use crate::version::Version;

pub use indexer::{Declarations, Filetype, IndexerInfo, Location, PresetFlags, Soundpack};
pub use metadata::MetadataReceiver;

use indexer::CoreBox;
use metadata::Call;

/// The text of a C string: `None` for null, `Err` when it is not UTF-8 (never repaired).
///
/// # Safety
///
/// `p` is null or a NUL-terminated string valid for `'a`.
unsafe fn text<'a>(p: *const c_char) -> Result<Option<&'a str>, Utf8Error> {
    if p.is_null() {
        return Ok(None);
    }
    // SAFETY: by the caller's contract.
    unsafe { CStr::from_ptr(p) }.to_str().map(Some)
}

/// The name, vendor and id of one source of presets (`clap_preset_discovery_provider_descriptor`).
///
/// # Examples
///
/// Naming the first source a plugin file offers:
///
/// ```
/// # use tutti_clap::Entry;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.preset_discovery_factory().ok_or("no presets")?;
/// let descriptor = factory.descriptors().next().ok_or("none listed")??;
/// assert_eq!(descriptor.name, "Test presets");
/// assert_eq!(descriptor.vendor.as_deref(), Some("tutti"));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProviderDescriptor {
    /// The CLAP version the provider was written for.
    pub clap_version: Version,
    /// The provider's identifier.
    pub id: String,
    /// The provider's name, e.g. "Diva's preset provider".
    pub name: String,
    /// The provider's vendor.
    pub vendor: Option<String>,
}

/// An iterator over the provider descriptors of a library.
///
/// This struct is created by [`PresetDiscoveryFactory::descriptors`].
#[derive(Debug, Clone)]
pub struct ProviderDescriptors<'f, 'a> {
    factory: &'f PresetDiscoveryFactory<'a>,
    indices: Indices,
}

impl Iterator for ProviderDescriptors<'_, '_> {
    type Item = Result<ProviderDescriptor, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = match self.indices.next()? {
            Ok(index) => index,
            Err(error) => return Some(Err(error)),
        };
        let refused = || {
            Error::new(
                ErrorKind::Malformed,
                "read a descriptor",
                "the factory has no descriptor for an index below its count",
            )
        };
        let Some(get) = self.factory.vtable().get_descriptor else {
            return Some(Err(refused()));
        };
        // SAFETY: the factory's own function; the descriptor and its strings stay valid while the library is
        // loaded.
        let raw = unsafe { get(self.factory.raw.as_ptr(), index) };
        // SAFETY: as above.
        Some(unsafe { read_descriptor(raw) }.and_then(|d| d.ok_or_else(refused)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

impl ExactSizeIterator for ProviderDescriptors<'_, '_> {}

impl FusedIterator for ProviderDescriptors<'_, '_> {}

/// Finds a plugin's presets without loading the plugin, to fill a preset browser.
///
/// A *preset* is a saved sound the user picks by name. A plugin file may hold *providers* that say
/// where their presets are and describe each one. Get the factory with
/// [`Entry::preset_discovery_factory`](crate::Entry::preset_discovery_factory), which answers
/// `None` when the file has none. This is `clap_preset_discovery_factory`.
///
/// # Examples
///
/// Asking a provider where to look:
///
/// ```
/// # use tutti_clap::Entry;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.preset_discovery_factory().ok_or("no presets")?;
/// use tutti_clap::IndexerInfo;
///
/// let provider = factory.create(&IndexerInfo::new("my-host"), "tutti.test.presets")?;
/// let (_provider, declared) = provider.init()?;
/// let places: Vec<&str> = declared.locations.iter().map(|l| l.name.as_str()).collect();
/// assert_eq!(places, ["Factory", "User", "Built in"]);
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// 1. [`create`](Self::create) makes a [`Provider`].
/// 2. [`init`](Provider::init) answers what it declared: filetypes, locations, sound packs.
/// 3. [`metadata`](Provider::metadata) asks it for the presets of each file.
///
/// The indexer and the metadata receiver are callbacks the host gives the provider. The binding
/// builds them, collects what the provider declares, and passes the metadata on to a
/// [`MetadataReceiver`].
///
/// # Threads
///
/// It borrows the [`Entry`]. Every method is `[thread-safe]`, so it is `Send + Sync`.
///
/// Counting the locations each provider declares:
///
/// ```no_run
/// use tutti_clap::Entry;
/// use tutti_clap::IndexerInfo;
///
/// let entry = Entry::open("/usr/lib/clap/example.clap")?;
/// let factory = entry.preset_discovery_factory().expect("a preset discovery factory");
/// let indexer = IndexerInfo::new("my host");
/// for descriptor in factory.descriptors() {
///     let descriptor = descriptor?;
///     let (_provider, declarations) = factory.create(&indexer, &descriptor.id)?.init()?;
///     println!("{}: {} locations", descriptor.name, declarations.locations.len());
/// }
/// # Ok::<(), tutti_clap::Error>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct PresetDiscoveryFactory<'a> {
    entry: &'a Entry,
    raw: NonNull<clap_preset_discovery_factory>,
}

// SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded, and CLAP makes every
// method of it `[thread-safe]`; `Entry` is `Send + Sync`, so the shared borrow of it is too.
unsafe impl Send for PresetDiscoveryFactory<'_> {}
// SAFETY: as above.
unsafe impl Sync for PresetDiscoveryFactory<'_> {}

impl<'a> PresetDiscoveryFactory<'a> {
    pub(crate) fn new(entry: &'a Entry, raw: NonNull<clap_preset_discovery_factory>) -> Self {
        Self { entry, raw }
    }

    fn vtable(&self) -> &clap_preset_discovery_factory {
        // SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded.
        unsafe { self.raw.as_ref() }
    }

    /// The descriptors of the library's providers, in index order, as owned copies.
    ///
    /// The iterator knows its length (CLAP's `count`, read once) and is fused. Every method of the
    /// factory is `[thread-safe]`, so it borrows the factory shared.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error when `get_descriptor` returns null for an index
    /// below the count, a string of the descriptor is not UTF-8, or it has no id or name; invalid
    /// text is never repaired.
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants
    /// every readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the
    /// first with `?`.
    ///
    /// # Examples
    ///
    /// See [`ProviderDescriptor`] for an example.
    #[must_use]
    pub fn descriptors(&self) -> ProviderDescriptors<'_, 'a> {
        // SAFETY: the factory's own function with its own pointer; CLAP makes it thread-safe.
        let len = self
            .vtable()
            .count
            .map_or(0, |count| unsafe { count(self.raw.as_ptr()) });
        ProviderDescriptors {
            factory: self,
            indices: Indices::new(len, "read a descriptor"),
        }
    }

    /// Creates the provider `provider_id` for `indexer`, a [`Created`] provider that has not run
    /// `init`.
    ///
    /// The provider owns what it needs (the indexer the plugin keeps, a clone of the [`Entry`]): it
    /// borrows nothing, so it can be sent to another thread, and it keeps the library loaded until
    /// it is dropped.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `provider_id` or a string of `indexer` holds a NUL;
    /// [`ErrorKind::Refused`] when the factory returns null, [`ErrorKind::Malformed`] when it has
    /// no `create` or the provider lacks `init`, `destroy` or `get_metadata`. Such a provider is
    /// destroyed at once when it has a `destroy`; when it has none the binding cannot free it, so
    /// it (and the indexer it holds) is leaked.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::Entry;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.preset_discovery_factory().ok_or("no presets")?;
    /// use tutti_clap::{ErrorKind, IndexerInfo};
    ///
    /// let indexer = IndexerInfo::new("my-host");
    /// assert!(factory.create(&indexer, "tutti.test.presets").is_ok());
    /// let unknown = factory.create(&indexer, "com.example.missing");
    /// assert_eq!(unknown.unwrap_err().kind(), ErrorKind::Refused);
    /// # Ok(())
    /// # }
    /// ```
    pub fn create(
        &self,
        indexer: &IndexerInfo,
        provider_id: &str,
    ) -> Result<Provider<Created>, Error> {
        let error = |kind, what| Error::new(kind, "create a preset provider", what);
        let id = CString::new(provider_id).map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "create a preset provider",
                "the provider id holds a NUL",
                e,
            )
        })?;
        let core = CoreBox::new(indexer)?;
        let create = self
            .vtable()
            .create
            .ok_or_else(|| error(ErrorKind::Malformed, "the factory has no create"))?;
        // SAFETY: the factory's own function with its pointer, the C indexer (alive until `core` drops, which
        // is after the provider is destroyed) and a NUL-terminated id.
        let raw = unsafe { create(self.raw.as_ptr(), core.indexer(), id.as_ptr()) };
        let raw = NonNull::new(raw.cast_mut())
            .ok_or_else(|| error(ErrorKind::Refused, "the factory returned no provider"))?;
        // SAFETY: the provider the factory just made is live until it is destroyed.
        let vtable = unsafe { raw.as_ref() };
        if vtable.init.is_none() || vtable.get_metadata.is_none() || vtable.destroy.is_none() {
            if let Some(destroy) = vtable.destroy {
                // SAFETY: the provider's own function, called once, while the indexer it holds is alive.
                unsafe { destroy(raw.as_ptr()) };
            } else {
                // Nothing can free the provider, and it keeps the address of the indexer: both stay.
                std::mem::forget(core);
            }
            return Err(error(
                ErrorKind::Malformed,
                "the provider lacks init, destroy or get_metadata",
            ));
        }
        let inner = Inner {
            raw,
            core,
            _entry: self.entry.clone(),
        };
        Ok(Provider {
            inner,
            _state: PhantomData,
            _not_sync: PhantomData,
        })
    }
}

/// # Safety
///
/// `d` is null or a descriptor whose strings are valid for the call.
unsafe fn read_descriptor(
    d: *const clap_preset_discovery_provider_descriptor,
) -> Result<Option<ProviderDescriptor>, Error> {
    // SAFETY: the caller's contract.
    let Some(d) = (unsafe { d.as_ref() }) else {
        return Ok(None);
    };
    let utf8 = |source| {
        Error::with_source(
            ErrorKind::Malformed,
            "read a descriptor",
            "a provider descriptor string is not UTF-8",
            source,
        )
    };
    let missing = || {
        Error::new(
            ErrorKind::Malformed,
            "read a descriptor",
            "a provider descriptor has no id or name",
        )
    };
    // SAFETY: the caller's contract covers every string of the descriptor.
    let (id, name, vendor) = unsafe { (text(d.id), text(d.name), text(d.vendor)) };
    Ok(Some(ProviderDescriptor {
        clap_version: Version::from_raw(d.clap_version),
        id: id.map_err(utf8)?.ok_or_else(missing)?.to_owned(),
        name: name.map_err(utf8)?.ok_or_else(missing)?.to_owned(),
        vendor: vendor.map_err(utf8)?.map(str::to_owned),
    }))
}

/// A provider that has been created and has not run `init`: [`Provider::init`] is all it can do.
#[derive(Debug)]
pub struct Created {
    _private: (),
}

/// A provider that ran `init`: it can read metadata and answer extension lookups.
#[derive(Debug)]
pub struct Ready {
    _private: (),
}

/// The provider's resources, in the order they are released: `destroy` first (in the drop), then
/// the indexer the plugin kept, then the library.
struct Inner {
    raw: NonNull<clap_preset_discovery_provider>,
    core: CoreBox,
    _entry: Entry,
}

impl Inner {
    fn vtable(&self) -> &clap_preset_discovery_provider {
        // SAFETY: the provider is live until `self` is dropped.
        unsafe { self.raw.as_ref() }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(destroy) = self.vtable().destroy {
            // SAFETY: the provider's own function, called once; the indexer and the library outlive it.
            unsafe { destroy(self.raw.as_ptr()) };
        }
    }
}

/// A preset provider (`clap_preset_discovery_provider`), in the state `S`: [`Created`] or
/// [`Ready`].
///
/// "This interface isn't thread-safe": a provider is [`Send`] and not `Sync`, and its methods take
/// `&mut self`. It owns a clone of its [`Entry`], so the library stays loaded until the provider is
/// dropped; dropping it calls `destroy`.
///
/// A provider's extension is reachable only after `init` (the header forbids the call before):
///
/// ```compile_fail,E0599
/// use tutti_clap::{Created, Provider};
///
/// fn before_init(provider: &mut Provider<Created>) {
///     provider.raw_extension(c"example.extension");
/// }
/// ```
///
/// and so is reading metadata:
///
/// ```compile_fail,E0599
/// use tutti_clap::{Created, MetadataReceiver, Provider};
/// use tutti_clap::PresetLocation;
///
/// fn before_init(provider: &mut Provider<Created>, receiver: &mut dyn MetadataReceiver) {
///     provider.metadata(PresetLocation::Plugin, receiver).ok();
/// }
/// ```
#[must_use = "a provider is destroyed when dropped"]
pub struct Provider<S = Created> {
    inner: Inner,
    _state: PhantomData<S>,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: the provider is one owner of its C object, which is not thread-safe but is not tied to a thread; the
// indexer it owns is `Send`, and the entry clone is `Send`.
unsafe impl<S> Send for Provider<S> {}

impl<S> fmt::Debug for Provider<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Provider").finish_non_exhaustive()
    }
}

impl Provider<Created> {
    /// Initializes the provider and returns what it declared (`init` is the one call during which
    /// the provider declares its filetypes, locations and sound packs).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when `init` returns false; the provider is destroyed.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::Entry;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.preset_discovery_factory().ok_or("no presets")?;
    /// use tutti_clap::IndexerInfo;
    ///
    /// let indexer = IndexerInfo::new("my-host");
    /// let (_provider, declared) = factory.create(&indexer, "tutti.test.presets")?.init()?;
    /// assert_eq!(declared.filetypes[0].file_extension.as_deref(), Some("tpreset"));
    /// assert_eq!(declared.soundpacks[0].name, "Pack One");
    /// # Ok(())
    /// # }
    /// ```
    pub fn init(self) -> Result<(Provider<Ready>, Declarations), Error> {
        let init = self.inner.vtable().init.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "initialize a preset provider",
                "the provider has no init",
            )
        })?;
        self.inner.core.open();
        // SAFETY: the provider's own function with its pointer.
        let ok = unsafe { init(self.inner.raw.as_ptr()) };
        let declarations = self.inner.core.close();
        if !ok {
            return Err(Error::new(
                ErrorKind::Refused,
                "initialize a preset provider",
                "the provider's init returned false",
            ));
        }
        let ready = Provider {
            inner: self.inner,
            _state: PhantomData,
            _not_sync: PhantomData,
        };
        Ok((ready, declarations))
    }
}

impl Provider<Ready> {
    /// Reads the metadata of the presets at `location` and passes it to `receiver`, in the order
    /// the provider sends it (see [`MetadataReceiver`] for what the binding drops).
    ///
    /// The call is for indexing: the header asks the provider to be fast and never interactive. A
    /// `receiver` that answers `false` to `begin_preset` stops the provider, which is not an error.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when a file path holds a NUL (or, off unix, is not UTF-8),
    /// without calling the provider; [`ErrorKind::Panicked`] when the receiver panicked (it gets no
    /// more calls); [`ErrorKind::Malformed`] when the provider sent a string that is not UTF-8 or
    /// the provider has no `get_metadata`; [`ErrorKind::Refused`] when the provider returns false
    /// and the receiver did not stop it. What the receiver got before an error stays delivered.
    ///
    /// # Examples
    ///
    /// Listing the presets in one bank file:
    ///
    /// ```
    /// # use tutti_clap::Entry;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.preset_discovery_factory().ok_or("no presets")?;
    /// # let indexer = tutti_clap::IndexerInfo::new("my-host");
    /// # let (mut provider, _) = factory.create(&indexer, "tutti.test.presets")?.init()?;
    /// use std::path::Path;
    /// use tutti_clap::{MetadataReceiver, PresetLocation};
    ///
    /// #[derive(Default)]
    /// struct Names(Vec<String>);
    ///
    /// impl MetadataReceiver for Names {
    ///     fn on_error(&mut self, _os_error: i32, _message: &str) {}
    ///     fn begin_preset(&mut self, name: Option<&str>, _load_key: Option<&str>) -> bool {
    ///         self.0.extend(name.map(str::to_owned));
    ///         true
    ///     }
    /// }
    ///
    /// let mut names = Names::default();
    /// provider.metadata(PresetLocation::File(Path::new("/presets/user.tbank")), &mut names)?;
    /// assert_eq!(names.0, ["Bright Pad", "Dark Bass"]);
    /// # Ok(())
    /// # }
    /// ```
    pub fn metadata(
        &mut self,
        location: PresetLocation<'_>,
        receiver: &mut dyn MetadataReceiver,
    ) -> Result<(), Error> {
        let (kind, path) = match location {
            PresetLocation::File(path) => (
                CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                Some(path_to_c("read preset metadata", path)?),
            ),
            PresetLocation::Plugin => (CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN, None),
        };
        let Some(get_metadata) = self.inner.vtable().get_metadata else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "read preset metadata",
                "the provider has no get_metadata",
            ));
        };
        let call = Call::new(receiver);
        let c_receiver = call.c_receiver();
        // SAFETY: the provider's own function with its pointer, a kind with its matching location (null for
        // the plugin), and a C receiver that lives, with `call`, until the call returns.
        let ok = unsafe {
            get_metadata(
                self.inner.raw.as_ptr(),
                kind,
                path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
                &raw const c_receiver,
            )
        };
        let outcome = call.finish();
        let fail = |kind, what| Error::new(kind, "read preset metadata", what);
        if let Some(message) = outcome.panic {
            return Err(Error::with_source(
                ErrorKind::Panicked,
                "read preset metadata",
                "the metadata receiver panicked",
                message,
            ));
        }
        if let Some(source) = outcome.bad_text {
            return Err(Error::with_source(
                ErrorKind::Malformed,
                "read preset metadata",
                "the provider sent a string that is not UTF-8",
                source,
            ));
        }
        if ok || outcome.stopped {
            Ok(())
        } else {
            Err(fail(
                ErrorKind::Refused,
                "the provider could not read the metadata",
            ))
        }
    }

    /// What the provider's `get_extension` gives for `id`, for an extension this crate does not
    /// know. Using the pointer is the caller's `unsafe`; it is owned by the provider and valid
    /// until the provider is dropped.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::Entry;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.preset_discovery_factory().ok_or("no presets")?;
    /// # let indexer = tutti_clap::IndexerInfo::new("my-host");
    /// # let (mut provider, _) = factory.create(&indexer, "tutti.test.presets")?.init()?;
    /// assert!(provider.raw_extension(c"com.example.extension").is_none());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn raw_extension(&mut self, id: &CStr) -> Option<RawInterface<'_>> {
        let get = self.inner.vtable().get_extension?;
        // SAFETY: the provider's own function with its pointer and a NUL-terminated id; `init` has run.
        NonNull::new(unsafe { get(self.inner.raw.as_ptr(), id.as_ptr()) }.cast_mut())
            .map(RawInterface::new)
    }
}

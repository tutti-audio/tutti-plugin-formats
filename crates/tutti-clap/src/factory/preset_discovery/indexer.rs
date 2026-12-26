//! The indexer the binding gives a provider: what the provider declares during `init`.

use std::ffi::{CString, c_char, c_void};
use std::path::PathBuf;
use std::ptr::{self, NonNull};

use bitflags::bitflags;
use clap_sys::factory::preset_discovery::{
    CLAP_PRESET_DISCOVERY_IS_DEMO_CONTENT, CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT,
    CLAP_PRESET_DISCOVERY_IS_FAVORITE, CLAP_PRESET_DISCOVERY_IS_USER_CONTENT,
    clap_preset_discovery_filetype, clap_preset_discovery_indexer, clap_preset_discovery_location,
    clap_preset_discovery_soundpack,
};
use clap_sys::version::CLAP_VERSION;
use tutti_rt_lock::Mutex;
use tutti_rt_panic::{Fuse, Fused};

use super::text;
use crate::error::{Error, ErrorKind};
use crate::ext::preset_load::{PresetLocationOwned, path_from_bytes};
use crate::timestamp::Timestamp;

bitflags! {
    /// What a preset, a location or a sound pack is (`clap_preset_discovery_flags`).
    ///
    /// A bit CLAP does not define is kept as the plugin wrote it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct PresetFlags: u32 {
        /// Factory or sound-pack presets.
        const IS_FACTORY_CONTENT = CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT;
        /// User presets.
        const IS_USER_CONTENT = CLAP_PRESET_DISCOVERY_IS_USER_CONTENT;
        /// Demo presets: they may need features or content the user has not bought.
        const IS_DEMO_CONTENT = CLAP_PRESET_DISCOVERY_IS_DEMO_CONTENT;
        /// A user's favorite.
        const IS_FAVORITE = CLAP_PRESET_DISCOVERY_IS_FAVORITE;
    }
}

/// A preset file type a provider declared (`clap_preset_discovery_filetype`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Filetype {
    /// The type's name.
    pub name: String,
    /// A description, when the provider gave one.
    pub description: Option<String>,
    /// The file extension without its `.`. `None` (null) or empty matches every file.
    pub file_extension: Option<String>,
}

/// A place a provider declared to search for presets (`clap_preset_discovery_location`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Location {
    /// What the presets of the location are.
    pub flags: PresetFlags,
    /// The location's name.
    pub name: String,
    /// Where it is: a file or directory, or the plugin itself.
    pub location: PresetLocationOwned,
}

/// An installed sound pack a provider declared (`clap_preset_discovery_soundpack`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Soundpack {
    /// What the pack's presets are.
    pub flags: PresetFlags,
    /// The pack's identifier, which a preset's `set_soundpack_id` names.
    pub id: String,
    /// The pack's name.
    pub name: String,
    /// A short description.
    pub description: Option<String>,
    /// The pack's homepage.
    pub homepage_url: Option<String>,
    /// The pack's vendor.
    pub vendor: Option<String>,
    /// An image on disk.
    pub image_path: Option<PathBuf>,
    /// The release date, [`Timestamp::UNKNOWN`] when unavailable.
    pub release_timestamp: Timestamp,
}

/// What a provider declared during [`init`](crate::Provider::init), in the order it declared it.
///
/// The binding collects what it can represent. `declare_filetype`, `declare_location` and
/// `declare_soundpack` answer false, and collect nothing, for a string that is not UTF-8 (a path
/// off unix), a mandatory string that is null (a filetype's, location's or soundpack's name, a
/// soundpack's id), a location of a kind CLAP does not define, a `FILE` location with no path, and
/// a `PLUGIN` location with a path (preset-discovery.h: "For PLUGIN kind, the location must be
/// null"). A declaration made outside `init` answers false too.
///
/// # Examples
///
/// ```
/// use tutti_clap::Declarations;
///
/// assert!(Declarations::default().filetypes.is_empty());
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Declarations {
    /// The preset file types.
    pub filetypes: Vec<Filetype>,
    /// The locations to search.
    pub locations: Vec<Location>,
    /// The sound packs.
    pub soundpacks: Vec<Soundpack>,
}

/// The app's name and version, which a preset provider is told (`clap_preset_discovery_indexer`).
///
/// The *indexer* is whatever reads the presets, usually the host.
///
/// # Examples
///
/// ```
/// use tutti_clap::IndexerInfo;
///
/// let info = IndexerInfo::new("my-host")
///     .with_vendor("Example")
///     .with_url("https://example.com")
///     .with_version("1.0");
/// assert_eq!(info.name, "my-host");
/// assert_eq!(info.version.as_deref(), Some("1.0"));
/// ```
///
/// The C struct the binding builds carries `clap_version = Version::CURRENT`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IndexerInfo {
    /// The indexer's name, e.g. "Bitwig Studio".
    pub name: String,
    /// Its vendor.
    pub vendor: Option<String>,
    /// Its url.
    pub url: Option<String>,
    /// Its version.
    pub version: Option<String>,
}

impl IndexerInfo {
    /// An indexer called `name`, with no vendor, url or version.
    ///
    /// # Examples
    ///
    /// See [`IndexerInfo`] for an example.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            vendor: None,
            url: None,
            version: None,
        }
    }

    /// The info with the indexer's `vendor`.
    ///
    /// # Examples
    ///
    /// See [`IndexerInfo`] for an example.
    #[must_use]
    pub fn with_vendor(mut self, vendor: impl Into<String>) -> Self {
        self.vendor = Some(vendor.into());
        self
    }

    /// The info with the indexer's `url`.
    ///
    /// # Examples
    ///
    /// See [`IndexerInfo`] for an example.
    #[must_use]
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    /// The info with the indexer's `version`.
    ///
    /// # Examples
    ///
    /// See [`IndexerInfo`] for an example.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }
}

/// The C indexer a provider keeps and what it declares into. Heap-allocated and never moved: the
/// provider holds the address of `indexer`, and `indexer_data` is the address of the whole.
pub(crate) struct Core {
    indexer: clap_preset_discovery_indexer,
    // Where `indexer`'s string pointers point; the heap buffers do not move with the `CString`s.
    _name: CString,
    _vendor: Option<CString>,
    _url: Option<CString>,
    _version: Option<CString>,
    fuse: Fuse,
    /// `Some` from `open` to `close`: the only time a declaration is taken.
    declared: Mutex<Option<Declarations>>,
}

/// The owner of a [`Core`]: frees it on drop.
pub(crate) struct CoreBox(NonNull<Core>);

// SAFETY: a `Core` holds only plain data, a lock and an atomic, and C pointers into itself.
unsafe impl Send for CoreBox {}

impl std::fmt::Debug for CoreBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Indexer").finish_non_exhaustive()
    }
}

fn c_string(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(|e| {
        Error::with_source(
            ErrorKind::InvalidInput,
            "create a preset provider",
            "an indexer string holds a NUL",
            e,
        )
    })
}

fn optional_c(text: Option<&str>) -> Result<Option<CString>, Error> {
    text.map(c_string).transpose()
}

fn ptr_of(text: &Option<CString>) -> *const c_char {
    text.as_ref().map_or(ptr::null(), |t| t.as_ptr())
}

impl CoreBox {
    pub(crate) fn new(info: &IndexerInfo) -> Result<CoreBox, Error> {
        let name = c_string(&info.name)?;
        let vendor = optional_c(info.vendor.as_deref())?;
        let url = optional_c(info.url.as_deref())?;
        let version = optional_c(info.version.as_deref())?;
        let core = Box::new(Core {
            indexer: clap_preset_discovery_indexer {
                clap_version: CLAP_VERSION,
                name: name.as_ptr(),
                vendor: ptr_of(&vendor),
                url: ptr_of(&url),
                version: ptr_of(&version),
                indexer_data: ptr::null_mut(),
                declare_filetype: Some(declare_filetype),
                declare_location: Some(declare_location),
                declare_soundpack: Some(declare_soundpack),
                get_extension: Some(get_extension),
            },
            _name: name,
            _vendor: vendor,
            _url: url,
            _version: version,
            fuse: Fuse::new(),
            declared: Mutex::new(None),
        });
        let core = NonNull::from(Box::leak(core));
        // SAFETY: `core` is the only pointer to the freshly leaked box, which stays put until `Drop`.
        unsafe { (*core.as_ptr()).indexer.indexer_data = core.as_ptr().cast::<c_void>() };
        Ok(CoreBox(core))
    }

    fn core(&self) -> &Core {
        // SAFETY: the box is live until `self` drops, and only shared references are made to it.
        unsafe { self.0.as_ref() }
    }

    /// The C indexer to give the plugin.
    pub(crate) fn indexer(&self) -> *const clap_preset_discovery_indexer {
        &raw const self.core().indexer
    }

    /// Starts collecting declarations: the provider's `init` is about to run.
    pub(crate) fn open(&self) {
        *self.core().declared.lock() = Some(Declarations::default());
    }

    /// Stops collecting, and hands over what was declared.
    pub(crate) fn close(&self) -> Declarations {
        self.core().declared.lock().take().unwrap_or_default()
    }
}

impl Drop for CoreBox {
    fn drop(&mut self) {
        // SAFETY: made by `Box::leak` in `new` and freed only here; the provider that held the C indexer is
        // destroyed before (`Provider`'s drop order).
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

impl Core {
    /// Runs a callback body under the panic guard: a panic answers false, and so does every call
    /// after it.
    fn guarded<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        match self.fuse.run(body) {
            Fused::Ran(r) => r,
            Fused::Panicked(_) | Fused::AlsoPanicked(_) | Fused::Skipped => refusal,
        }
    }

    fn declare(&self, add: impl FnOnce(&mut Declarations) -> bool) -> bool {
        self.guarded(false, || self.declared.lock().as_mut().is_some_and(add))
    }
}

/// # Safety
///
/// `indexer` is null or the C indexer of a live [`Core`].
unsafe fn core<'a>(indexer: *const clap_preset_discovery_indexer) -> Option<&'a Core> {
    // SAFETY: by the contract; `indexer_data` is the address of the `Core` holding it.
    let data = unsafe { indexer.as_ref() }?.indexer_data;
    // SAFETY: as above.
    unsafe { data.cast::<Core>().cast_const().as_ref() }
}

/// A mandatory string: `None` when it is null or not UTF-8.
///
/// # Safety
///
/// `p` is null or NUL-terminated.
unsafe fn required(p: *const c_char) -> Option<String> {
    // SAFETY: the caller's contract.
    unsafe { text(p) }.ok().flatten().map(str::to_owned)
}

/// An optional string: `None` when it is null, `Err` when it is not UTF-8.
///
/// # Safety
///
/// `p` is null or NUL-terminated.
unsafe fn optional(p: *const c_char) -> Option<Option<String>> {
    // SAFETY: the caller's contract.
    unsafe { text(p) }.ok().map(|t| t.map(str::to_owned))
}

unsafe extern "C" fn declare_filetype(
    indexer: *const clap_preset_discovery_indexer,
    filetype: *const clap_preset_discovery_filetype,
) -> bool {
    // SAFETY: the plugin calls its indexer with the pointer it was given and a filetype valid for the call.
    let Some(core) = (unsafe { core(indexer) }) else {
        return false;
    };
    core.declare(|declared| {
        // SAFETY: as above; the strings of the filetype are NUL-terminated or null.
        let Some(raw) = (unsafe { filetype.as_ref() }) else {
            return false;
        };
        // SAFETY: as above.
        let (Some(name), Some(description), Some(file_extension)) = (unsafe {
            (
                required(raw.name),
                optional(raw.description),
                optional(raw.file_extension),
            )
        }) else {
            return false;
        };
        declared.filetypes.push(Filetype {
            name,
            description,
            file_extension,
        });
        true
    })
}

unsafe extern "C" fn declare_location(
    indexer: *const clap_preset_discovery_indexer,
    location: *const clap_preset_discovery_location,
) -> bool {
    // SAFETY: as in `declare_filetype`.
    let Some(core) = (unsafe { core(indexer) }) else {
        return false;
    };
    core.declare(|declared| {
        // SAFETY: as in `declare_filetype`.
        let Some(raw) = (unsafe { location.as_ref() }) else {
            return false;
        };
        // SAFETY: as in `declare_filetype`.
        let (Some(name), Some(place)) = (unsafe {
            (
                required(raw.name),
                PresetLocationOwned::from_c(raw.kind, raw.location),
            )
        }) else {
            return false;
        };
        declared.locations.push(Location {
            flags: PresetFlags::from_bits_retain(raw.flags),
            name,
            location: place,
        });
        true
    })
}

unsafe extern "C" fn declare_soundpack(
    indexer: *const clap_preset_discovery_indexer,
    soundpack: *const clap_preset_discovery_soundpack,
) -> bool {
    // SAFETY: as in `declare_filetype`.
    let Some(core) = (unsafe { core(indexer) }) else {
        return false;
    };
    core.declare(|declared| {
        // SAFETY: as in `declare_filetype`.
        let Some(raw) = (unsafe { soundpack.as_ref() }) else {
            return false;
        };
        // SAFETY: as in `declare_filetype`.
        let strings = unsafe {
            (
                required(raw.id),
                required(raw.name),
                optional(raw.description),
                optional(raw.homepage_url),
                optional(raw.vendor),
            )
        };
        let (Some(id), Some(name), Some(description), Some(homepage_url), Some(vendor)) = strings
        else {
            return false;
        };
        let image_path = if raw.image_path.is_null() {
            None
        } else {
            // SAFETY: as in `declare_filetype`.
            let bytes = unsafe { std::ffi::CStr::from_ptr(raw.image_path) }.to_bytes();
            let Some(path) = path_from_bytes(bytes) else {
                return false;
            };
            Some(path)
        };
        declared.soundpacks.push(Soundpack {
            flags: PresetFlags::from_bits_retain(raw.flags),
            id,
            name,
            description,
            homepage_url,
            vendor,
            image_path,
            release_timestamp: Timestamp::new(raw.release_timestamp),
        });
        true
    })
}

/// The indexer has no extensions (CLAP 1.2.10 defines none): every id answers null.
unsafe extern "C" fn get_extension(
    indexer: *const clap_preset_discovery_indexer,
    _extension_id: *const c_char,
) -> *const c_void {
    // SAFETY: as in `declare_filetype`.
    let Some(core) = (unsafe { core(indexer) }) else {
        return ptr::null();
    };
    core.guarded(ptr::null(), ptr::null)
}

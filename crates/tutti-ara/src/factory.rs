use std::any::Any;
use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::mem::ManuallyDrop;
use std::sync::{Arc, LazyLock, Weak};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::PanicCounter;

use crate::assertion::{self, AssertCounts, AssertMode, Assertion};
use crate::controller_state::read_versioned;
use crate::error::{CloseError, Error, ErrorKind};
use crate::value::{ContentTypeId, Generation, TransformationFlags};

/// The plug-in format a factory is used with (ARA calls it the companion API).
///
/// It decides which kind of [`ChannelArrangement`](crate::ChannelArrangement) an audio source may
/// have.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::Companion;
///
/// assert_eq!(factory().info().companion(), Companion::Vst3);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Companion {
    /// CLAP.
    Clap,
    /// VST 3.
    Vst3,
    /// Audio Unit.
    Au,
}

/// Whatever owns a factory's memory, such as the loaded library.
///
/// It is dropped only after everything that reads the factory.
pub type KeepAlive = Box<dyn Any + Send + Sync>;

struct FactoryInner {
    raw: *const sys::ARAFactory,
    /// The header fields as read once, at `from_raw`.
    table: sys::ARAFactory,
    info: FactoryInfo,
    _keep: KeepAlive,
}

/// What a plug-in says about itself: its names, its ids and what it can do.
///
/// It is a plain value, copied out of the plug-in once. Keep it to list plug-ins that are not
/// loaded.
///
/// With the `serde` feature, reading one back refuses an empty range of versions and content-based
/// fades for one border only, as [`Factory::from_raw`] does.
///
/// # Examples
///
/// Choosing whether a plug-in suits a job:
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::{ContentTypeId, Generation, TransformationFlags};
///
/// # let factory = factory(); // from a loaded plug-in
/// let info = factory.info();
/// assert_eq!(info.plug_in_name(), "Test Plug-In");
/// assert!(info.generations().contains(&Generation::LATEST));
/// // It can find notes and tempo in a recording, and can time-stretch.
/// assert!(info.analyzeable_content_types().contains(&ContentTypeId::Notes));
/// assert!(info.supported_transformations().contains(TransformationFlags::TIMESTRETCH));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct FactoryInfo {
    companion: Companion,
    lowest: i32,
    highest: i32,
    factory_id: String,
    plug_in_name: String,
    manufacturer_name: String,
    information_url: String,
    version: String,
    document_archive_id: String,
    compatible_document_archive_ids: Vec<String>,
    analyzeable_content_types: Vec<ContentTypeId>,
    supported_transformations: TransformationFlags,
    supports_storing_audio_file_chunks: bool,
}

fn check_generations(lowest: i32, highest: i32) -> Result<(), String> {
    if lowest > highest {
        return Err(format!(
            "the lowest generation {lowest} is above the highest {highest}"
        ));
    }
    Ok(())
}

fn check_fades(supported: TransformationFlags) -> Result<(), &'static str> {
    let tail = supported.contains(TransformationFlags::CONTENT_BASED_FADE_AT_TAIL);
    let head = supported.contains(TransformationFlags::CONTENT_BASED_FADE_AT_HEAD);
    if tail != head {
        return Err(
            "content-based fades are supported for one border only: they are both or neither",
        );
    }
    Ok(())
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for FactoryInfo {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "FactoryInfo")]
        struct Wire {
            companion: Companion,
            lowest: i32,
            highest: i32,
            factory_id: String,
            plug_in_name: String,
            manufacturer_name: String,
            information_url: String,
            version: String,
            document_archive_id: String,
            compatible_document_archive_ids: Vec<String>,
            analyzeable_content_types: Vec<ContentTypeId>,
            supported_transformations: TransformationFlags,
            supports_storing_audio_file_chunks: bool,
        }

        let wire = Wire::deserialize(deserializer)?;
        check_generations(wire.lowest, wire.highest).map_err(serde::de::Error::custom)?;
        check_fades(wire.supported_transformations).map_err(serde::de::Error::custom)?;
        Ok(Self {
            companion: wire.companion,
            lowest: wire.lowest,
            highest: wire.highest,
            factory_id: wire.factory_id,
            plug_in_name: wire.plug_in_name,
            manufacturer_name: wire.manufacturer_name,
            information_url: wire.information_url,
            version: wire.version,
            document_archive_id: wire.document_archive_id,
            compatible_document_archive_ids: wire.compatible_document_archive_ids,
            analyzeable_content_types: wire.analyzeable_content_types,
            supported_transformations: wire.supported_transformations,
            supports_storing_audio_file_chunks: wire.supports_storing_audio_file_chunks,
        })
    }
}

// SAFETY: `raw` points to the plug-in's `ARAFactory`, read-only data valid while `_keep` lives; the pointer
// is only compared, and `table` is a private copy. `Factory::from_raw`'s contract says the factory may be
// read from any thread and that `keep` is `Send + Sync`.
unsafe impl Send for FactoryInner {}
// SAFETY: as for `Send`: no field is mutated after construction.
unsafe impl Sync for FactoryInner {}

/// A plug-in's ARA entry point: it describes the plug-in and starts ARA in it.
///
/// You usually get one from the module of the plug-in's format (`clap::factory`, `vst3::factory`,
/// `au::factory`). [`initialize`](Self::initialize) comes next. Cloning is cheap, and clones share
/// the factory.
///
/// It wraps the plug-in's `ARAFactory`, which is read-only data.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::{AssertMode, Generation};
///
/// # let main = main_thread();
/// # let factory = factory(); // from a loaded plug-in
/// println!("{} {}", factory.info().plug_in_name(), factory.info().version());
///
/// let initialized = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
/// assert_eq!(initialized.generation(), Generation::V2_3Final);
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[derive(Clone)]
pub struct Factory {
    inner: Arc<FactoryInner>,
}

impl std::fmt::Debug for Factory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Factory")
            .field("factory_id", &self.inner.info.factory_id)
            .field("plug_in_name", &self.inner.info.plug_in_name)
            .field("companion", &self.inner.info.companion)
            .finish_non_exhaustive()
    }
}

/// A display string the header does not require ("user-presentable meta information"): NULL reads
/// as empty.
fn read_display_text(ptr: *const c_char, call: &'static str, what: &str) -> Result<String, Error> {
    if ptr.is_null() {
        Ok(String::new())
    } else {
        read_text(ptr, call, what)
    }
}

pub(crate) fn read_text(
    ptr: *const c_char,
    call: &'static str,
    what: &str,
) -> Result<String, Error> {
    if ptr.is_null() {
        return Err(Error::malformed(call, format_args!("{what} is null")));
    }
    // SAFETY: `from_raw`'s contract: the factory's strings are NUL-terminated and valid while it is.
    let text = unsafe { CStr::from_ptr(ptr) };
    text.to_str().map(str::to_owned).map_err(|source| {
        Error::with_source(
            ErrorKind::Malformed,
            call,
            format_args!("{what} is not UTF-8"),
            source,
        )
    })
}

/// A count and a pointer the plug-in gave, as a slice, after the multiplication, the null check and
/// the alignment have been checked.
fn read_array<'a, T: Copy>(ptr: *const T, count: usize, what: &str) -> Result<&'a [T], Error> {
    const CALL: &str = "read the factory";
    if count == 0 {
        return Ok(&[]);
    }
    if count
        .checked_mul(size_of::<T>())
        .is_none_or(|bytes| bytes > isize::MAX as usize)
    {
        return Err(Error::malformed(
            CALL,
            format_args!("{what} has {count} entries: more than memory holds"),
        ));
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(Error::malformed(
            CALL,
            format_args!("{what} has {count} entries and a null or misaligned pointer"),
        ));
    }
    // SAFETY: non-null, aligned and the byte length checked against `isize::MAX`; `from_raw`'s contract says
    // the array is valid for the factory's life.
    Ok(unsafe { std::slice::from_raw_parts(ptr, count) })
}

fn read_info(
    table: &sys::ARAFactory,
    struct_size: usize,
    companion: Companion,
) -> Result<FactoryInfo, Error> {
    const CALL: &str = "read the factory";
    let lowest = { table.lowestSupportedApiGeneration };
    let highest = { table.highestSupportedApiGeneration };
    check_generations(lowest, highest).map_err(|what| Error::malformed(CALL, what))?;
    if { table.uninitializeARA }.is_none() || { table.initializeARAWithConfiguration }.is_none() {
        return Err(Error::malformed(
            CALL,
            "the factory lacks initializeARAWithConfiguration or uninitializeARA",
        ));
    }
    if { table.createDocumentControllerWithDocument }.is_none() {
        return Err(Error::malformed(
            CALL,
            "the factory has no createDocumentControllerWithDocument",
        ));
    }
    let compatible = read_array(
        { table.compatibleDocumentArchiveIDs },
        { table.compatibleDocumentArchiveIDsCount },
        "compatibleDocumentArchiveIDs",
    )?
    .iter()
    .map(|&id| read_text(id, CALL, "a compatible document archive id"))
    .collect::<Result<Vec<_>, _>>()?;
    let analyzeable = read_array(
        { table.analyzeableContentTypes },
        { table.analyzeableContentTypesCount },
        "analyzeableContentTypes",
    )?
    .iter()
    .map(|&raw| {
        ContentTypeId::try_from(raw).map_err(|_| {
            Error::malformed(
                CALL,
                format_args!("the content type {raw} is not one the header lists"),
            )
        })
    })
    .collect::<Result<Vec<_>, _>>()?;
    let supported =
        TransformationFlags::from_bits_truncate({ table.supportedPlaybackTransformationFlags });
    check_fades(supported).map_err(|what| Error::malformed(CALL, what))?;
    Ok(FactoryInfo {
        companion,
        lowest,
        highest,
        factory_id: read_text({ table.factoryID }, CALL, "the factoryID")?,
        plug_in_name: read_text({ table.plugInName }, CALL, "plugInName")?,
        manufacturer_name: read_display_text({ table.manufacturerName }, CALL, "manufacturerName")?,
        information_url: read_display_text({ table.informationURL }, CALL, "informationURL")?,
        version: read_display_text({ table.version }, CALL, "version")?,
        document_archive_id: read_text({ table.documentArchiveID }, CALL, "documentArchiveID")?,
        compatible_document_archive_ids: compatible,
        analyzeable_content_types: analyzeable,
        supported_transformations: supported,
        supports_storing_audio_file_chunks: sys::implements::<sys::ARAFactory>(
            struct_size,
            "supportsStoringAudioFileChunks",
        ) && { table.supportsStoringAudioFileChunks } != 0,
    })
}

impl FactoryInfo {
    /// Returns the versions of ARA that both the plug-in and this crate speak, oldest first.
    ///
    /// See [`FactoryInfo`] for an example.
    #[must_use]
    pub fn generations(&self) -> Vec<Generation> {
        Generation::ALL
            .into_iter()
            .filter(|g| (self.lowest..=self.highest).contains(&g.to_raw()))
            .collect()
    }

    /// Returns the plug-in's `factoryID`.
    ///
    /// It identifies one version of one plug-in, and changes when the plug-in's archive ids or
    /// capabilities do. Use it as a cache key, not as the plug-in's identity across versions.
    /// Compare it by value.
    #[must_use]
    pub fn factory_id(&self) -> &str {
        &self.factory_id
    }

    /// Returns the plug-in's name, as the plug-in wrote it.
    #[must_use]
    pub fn plug_in_name(&self) -> &str {
        &self.plug_in_name
    }

    /// Returns the maker's name, or an empty string if the plug-in gave none.
    #[must_use]
    pub fn manufacturer_name(&self) -> &str {
        &self.manufacturer_name
    }

    /// Returns the plug-in's web address, or an empty string if it gave none.
    #[must_use]
    pub fn information_url(&self) -> &str {
        &self.information_url
    }

    /// Returns the plug-in's version text, or an empty string if it gave none.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Returns the id of the archive format the plug-in writes now (`documentArchiveID`).
    ///
    /// Store it beside each archive; [`Edit::restore`](crate::Edit::restore) takes it back.
    #[must_use]
    pub fn document_archive_id(&self) -> &str {
        &self.document_archive_id
    }

    /// Returns the older archive ids the plug-in can still read, in the order it prefers them.
    ///
    /// See [`reads_archive`](Self::reads_archive) for an example.
    pub fn compatible_document_archive_ids(&self) -> impl ExactSizeIterator<Item = &str> + '_ {
        self.compatible_document_archive_ids
            .iter()
            .map(String::as_str)
    }

    /// Returns whether the plug-in can read an archive saved under `id`.
    ///
    /// That is, whether `id` is [`document_archive_id`](Self::document_archive_id) or one of
    /// [`compatible_document_archive_ids`](Self::compatible_document_archive_ids). Ask before
    /// [`Edit::restore`](crate::Edit::restore).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let factory = factory();
    /// let info = factory.info();
    /// // The current format, and an older one.
    /// assert!(info.reads_archive(info.document_archive_id()));
    /// let older = info.compatible_document_archive_ids().next().unwrap();
    /// assert!(info.reads_archive(older));
    /// assert!(!info.reads_archive("some.other.plug-in"));
    /// ```
    #[must_use]
    pub fn reads_archive(&self, id: &str) -> bool {
        id == self.document_archive_id()
            || self
                .compatible_document_archive_ids()
                .any(|compatible| compatible == id)
    }

    /// Returns the kinds of information the plug-in can find in a recording.
    #[must_use]
    pub fn analyzeable_content_types(&self) -> &[ContentTypeId] {
        &self.analyzeable_content_types
    }

    /// Returns the ways a playback region may change the sound.
    #[must_use]
    pub fn supported_transformations(&self) -> TransformationFlags {
        self.supported_transformations
    }

    /// Returns whether the plug-in can save one recording's edits into the audio file itself.
    ///
    /// See
    /// [`DocumentController::store_audio_file_chunk`](crate::DocumentController::store_audio_file_chunk).
    #[must_use]
    pub fn supports_storing_audio_file_chunks(&self) -> bool {
        self.supports_storing_audio_file_chunks
    }

    /// Returns the plug-in format the factory is used with.
    #[must_use]
    pub fn companion(&self) -> Companion {
        self.companion
    }
}

impl Factory {
    /// Wraps a plug-in's `ARAFactory` pointer, to be used with the format `companion`.
    ///
    /// The `clap`, `vst3` and `au` modules call this for you. Use it only with a loader of your
    /// own.
    ///
    /// The header's fields are copied here, so a later change by the plug-in is not seen. Fields
    /// past the plug-in's `structSize` count as absent
    /// ([`supports_storing_audio_file_chunks`](FactoryInfo::supports_storing_audio_file_chunks) is
    /// `false`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) for a null pointer, and
    /// [`Malformed`](ErrorKind::Malformed) for a factory that breaks one of these rules:
    ///
    /// - its `structSize` is at least that of the first revision;
    /// - a required string is not null, and every string is UTF-8;
    /// - the required callbacks are present;
    /// - the range of versions is not empty;
    /// - every content type is one the header lists;
    /// - content-based fades "must be enabled for either both or neither border".
    ///
    /// # Safety
    ///
    /// - `raw` points to an `ARAFactory` of the plug-in whose first `structSize` bytes are
    ///   readable, and whose strings and arrays are valid, for as long as `keep` is alive. They are
    ///   read-only and may be read from any thread.
    /// - `keep` owns whatever provides `raw` (the library, the factory object): it is released only
    ///   after the last [`Initialized`] of this factory is gone. It is `Send + Sync`, so a provider
    ///   that is not (a COM object) is kept in a main-thread cell by the caller.
    /// - The plug-in's callbacks (the factory's function pointers and those of every controller
    ///   made from it) stay callable while `keep` lives: the library is not unloaded under them.
    /// - `raw`'s address identifies the factory: two calls with the same address are one factory,
    ///   and [`initialize`](Factory::initialize) shares one initialization between them. Two
    ///   different plug-ins never give the same address while either is alive.
    /// - `companion` is the format the plug-in will be bound with.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::{Companion, Factory};
    ///
    /// // SAFETY: the test plug-in's factory is a static of a C library linked into this program, so it
    /// // stays valid and callable for the whole process and there is nothing to keep alive.
    /// let factory = unsafe {
    ///     Factory::from_raw(tutti_ara_test_plugin::ara_test_factory(), Box::new(()), Companion::Clap)
    /// }?;
    /// assert_eq!(factory.info().companion(), Companion::Clap);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub unsafe fn from_raw(
        raw: *const sys::ARAFactory,
        keep: KeepAlive,
        companion: Companion,
    ) -> Result<Self, Error> {
        const CALL: &str = "read the factory";
        if raw.is_null() {
            return Err(Error::invalid(CALL, "the factory pointer is null"));
        }
        // SAFETY: `structSize` is the first field and the caller guarantees the first `structSize` bytes are
        // readable, which includes it.
        let struct_size = unsafe { raw.cast::<usize>().read_unaligned() };
        if struct_size < sys::kARAFactoryMinSize {
            return Err(Error::malformed(
                CALL,
                format_args!(
                    "structSize {struct_size} is below the first revision's {}",
                    sys::kARAFactoryMinSize
                ),
            ));
        }
        // SAFETY: the caller guarantees `struct_size` readable bytes at `raw`.
        let table = unsafe { read_versioned(raw, struct_size) };
        let info = read_info(&table, struct_size, companion)?;
        Ok(Self {
            inner: Arc::new(FactoryInner {
                raw,
                table,
                info,
                _keep: keep,
            }),
        })
    }

    /// Returns what the plug-in says about itself.
    #[must_use]
    pub fn info(&self) -> &FactoryInfo {
        &self.inner.info
    }

    /// The plug-in's own factory pointer, which its controllers' `getFactory` answers.
    pub(crate) fn raw(&self) -> *const sys::ARAFactory {
        self.inner.raw
    }

    pub(crate) fn table(&self) -> &sys::ARAFactory {
        &self.inner.table
    }

    /// Starts ARA in the plug-in, at the newest version both sides speak that is at most `max`.
    ///
    /// ARA requires every other use of a plug-in to lie between this call and its end: "all calls
    /// on a factory may only be made between a single call to initializeARAWithConfiguration() and
    /// another single call to uninitializeARA()". The end comes when the last [`Initialized`] and
    /// controller are gone.
    ///
    /// Calling it again while an [`Initialized`] lives shares that one, if the same version would
    /// be picked. The `assert` mode applies when the first initialization of a version is made,
    /// because plug-ins share one assert hook for each version.
    ///
    /// # Errors
    ///
    /// Returns
    ///
    /// - [`Incompatible`](ErrorKind::Incompatible) if no version up to `max` is common to both;
    /// - [`InvalidInput`](ErrorKind::InvalidInput) if a live initialization of this factory has
    ///   another version;
    /// - [`Busy`](ErrorKind::Busy) if its last initialization was dropped off the thread that made
    ///   it (it leaked, so the plug-in is still initialized);
    /// - [`Panicked`](ErrorKind::Panicked) if the plug-in's call panicked.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::{AssertMode, ErrorKind, Generation};
    ///
    /// # let main = main_thread();
    /// # let factory = factory();
    /// let first = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
    /// // The same version is shared; another one is refused while the first lives.
    /// let second = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
    /// assert_eq!(first.generation(), second.generation());
    /// let older = factory.initialize(main, Generation::V2_0Final, AssertMode::Count);
    /// assert_eq!(older.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn initialize(
        &self,
        main: MainThreadMarker,
        max: Generation,
        assert: AssertMode,
    ) -> Result<Initialized, Error> {
        const CALL: &str = "initialize ARA";
        let info = &self.inner.info;
        let picked = Generation::ALL
            .into_iter()
            .rev()
            .find(|g| *g <= max && (info.lowest..=info.highest).contains(&g.to_raw()))
            .ok_or_else(|| {
                Error::in_call(
                    ErrorKind::Incompatible,
                    CALL,
                    format_args!(
                        "the plug-in speaks generations {}..={} and none up to {max} is spoken here",
                        info.lowest, info.highest
                    ),
                )
            })?;
        let key = self.inner.raw as usize;
        let mut slots = SLOTS.lock();
        if matches!(slots.get(&key), Some(Slot::Leaked)) {
            return Err(Error::in_call(
                ErrorKind::Busy,
                CALL,
                "the factory's last initialization was dropped off the thread that made it and leaked: the plug-in is still initialized and is never uninitialized, so it cannot be initialized again",
            ));
        }
        if let Some(existing) = slots.get(&key).and_then(|slot| match slot {
            Slot::Live(weak) => weak.upgrade(),
            Slot::Leaked => None,
        }) {
            return if existing.generation == picked {
                Ok(Initialized { inner: existing })
            } else {
                Err(Error::invalid(
                    CALL,
                    format_args!(
                        "the factory is initialized at generation {} and this call picks {picked}",
                        existing.generation
                    ),
                ))
            };
        }
        // `read_info` checked that the callback exists.
        let initialize = { self.inner.table.initializeARAWithConfiguration }.ok_or_else(|| {
            Error::malformed(CALL, "the factory has no initializeARAWithConfiguration")
        })?;
        let cell = assertion::acquire(picked, assert);
        let configuration = sys::ARAInterfaceConfiguration {
            structSize: sys::implemented_size::<sys::ARAInterfaceConfiguration>(
                "assertFunctionAddress",
            ),
            desiredApiGeneration: picked.to_raw(),
            assertFunctionAddress: cell.pointer(),
        };
        let called = FACTORY_GUARD.run(|| {
            // SAFETY: the plug-in's function, valid while the factory is (`from_raw`'s contract); the
            // configuration outlives the call and the cell it points to is a `static`, valid until
            // `uninitializeARA` as the header requires.
            unsafe { initialize(&raw const configuration) }
        });
        if let Err(payload) = called {
            assertion::release(picked);
            return Err(Error::in_call(ErrorKind::Panicked, CALL, payload.message()));
        }
        let inner = Arc::new(InitInner {
            factory: ManuallyDrop::new(self.clone()),
            ended: false,
            generation: picked,
            thread: main.thread(),
            key,
        });
        slots.insert(key, Slot::Live(Arc::downgrade(&inner)));
        Ok(Initialized { inner })
    }
}

/// What the process knows of a factory's initialization.
enum Slot {
    /// Initialized; the weak reference is dead once the last [`Initialized`] and controller are
    /// gone.
    Live(Weak<InitInner>),
    /// The last hold was dropped off the initializing thread: the plug-in stays initialized for
    /// good.
    Leaked,
}

static SLOTS: LazyLock<Mutex<HashMap<usize, Slot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

static FACTORY_GUARD: LazyLock<PanicCounter<u64>> =
    LazyLock::new(|| PanicCounter::new(SharedCounter::new()));

pub(crate) struct InitInner {
    /// Dropped after `uninitializeARA`, or never when the last clone goes off the thread.
    factory: ManuallyDrop<Factory>,
    generation: Generation,
    /// The thread that initialized.
    thread: MainThreadId,
    key: usize,
    /// Whether [`end`](Self::end) has run.
    ended: bool,
}

impl InitInner {
    /// Ends the initialization; the value is a panic in the plug-in's `uninitializeARA`.
    fn end(&mut self) -> Option<Error> {
        self.ended = true;
        if !self.thread.is_current() {
            // The initialization and the library are leaked: a deinitialization is a main-thread act and
            // the plug-in's memory stays valid. The slot says so, so that another `initialize` of the factory
            // is refused and never calls `initializeARAWithConfiguration` a second time with no
            // `uninitializeARA` between.
            SLOTS.lock().insert(self.key, Slot::Leaked);
            return None;
        }
        let mut slots = SLOTS.lock();
        if matches!(slots.get(&self.key), Some(Slot::Live(weak)) if weak.strong_count() == 0) {
            slots.remove(&self.key);
        }
        let panicked = { self.factory.inner.table.uninitializeARA }.and_then(|uninitialize| {
            guard_uninitialize(|| {
                // SAFETY: the plug-in's function, valid while the factory is; it is called once, after the
                // last controller has been destroyed (each holds a clone of this initialization).
                unsafe { uninitialize() }
            })
        });
        assertion::release(self.generation);
        // SAFETY: dropped once, here (`ended` is set); nothing reads the factory afterwards.
        unsafe { ManuallyDrop::drop(&mut self.factory) };
        panicked
    }
}

/// Runs the plug-in's deinitialization under the panic guard.
fn guard_uninitialize(call: impl FnOnce()) -> Option<Error> {
    let payload = FACTORY_GUARD.run(call).err()?;
    Some(Error::in_call(
        ErrorKind::Panicked,
        "uninitialize ARA",
        payload.message(),
    ))
}

impl Drop for InitInner {
    fn drop(&mut self) {
        if !self.ended {
            // A drop says nothing: `Initialized::close` is the call that reports.
            let _ = self.end();
        }
    }
}

/// A plug-in in which ARA has been started, ready to make document controllers.
///
/// [`Factory::initialize`] makes it. Cloning shares it.
///
/// # Release order
///
/// Each controller holds an `Initialized`. So ARA ends (`uninitializeARA`) only when the last clone
/// and the last controller are gone, and the factory's library is released after that.
///
/// Ending happens on the thread that started it. If the last clone is dropped on another thread,
/// the initialization and the library are **leaked**, so that the plug-in's memory stays valid.
/// [`close`](Self::close) is the drop that answers.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// # let main = main_thread();
/// let initialized = initialized(main); // factory.initialize(..)
/// assert_eq!(initialized.factory().info().plug_in_name(), "Test Plug-In");
/// // The plug-in has raised no assert.
/// assert!(!initialized.failed_assertion());
/// assert!(initialized.first_assertion().is_none());
///
/// assert!(initialized.close(main)?.is_none());
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[derive(Clone)]
pub struct Initialized {
    pub(crate) inner: Arc<InitInner>,
}

impl std::fmt::Debug for Initialized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Initialized")
            .field("factory", &*self.inner.factory)
            .field("generation", &self.inner.generation)
            .finish()
    }
}

impl Initialized {
    /// Returns the version of ARA in use.
    #[must_use]
    pub fn generation(&self) -> Generation {
        self.inner.generation
    }

    /// Returns the factory.
    #[must_use]
    pub fn factory(&self) -> &Factory {
        &self.inner.factory
    }

    /// Returns how many asserts the plug-ins of this ARA version have raised, by category.
    ///
    /// See [`failed_assertion`](Self::failed_assertion) for what an assert means.
    #[must_use]
    pub fn assertions(&self) -> AssertCounts {
        assertion::counts(self.inner.generation)
    }

    /// Returns whether a plug-in of this ARA version has raised an assert.
    ///
    /// An assert is the plug-in saying that the host broke a rule, after which what follows is
    /// undefined. It is a debugging aid that release plug-ins do not use, so `false` does not show
    /// that every call was right.
    ///
    /// See [`Initialized`] for an example.
    #[must_use]
    pub fn failed_assertion(&self) -> bool {
        assertion::failed(self.inner.generation)
    }

    /// Returns the first assert raised, with the call the thread was in.
    #[must_use]
    pub fn first_assertion(&self) -> Option<Assertion> {
        assertion::first(self.inner.generation)
    }

    /// Drops this clone and, if it was the last, ends ARA in the plug-in now.
    ///
    /// `main` shows that the call is on the main thread; it is not stored.
    ///
    /// The value is a panic in the plug-in's `uninitializeARA` ([`ErrorKind::Panicked`]); ARA has
    /// ended all the same. When a drop, or a controller's end, is what ends ARA, such a panic is
    /// caught and not reported.
    ///
    /// # Errors
    ///
    /// Returns the initialization back, with [`Busy`](ErrorKind::Busy), while another clone or a
    /// controller holds it, as [`Arc::try_unwrap`](std::sync::Arc::try_unwrap) does.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::ErrorKind;
    ///
    /// # let main = main_thread();
    /// let initialized = initialized(main);
    /// let clone = initialized.clone();
    /// let failed = initialized.close(main).unwrap_err();
    /// assert_eq!(failed.error().kind(), ErrorKind::Busy);
    ///
    /// drop(clone);
    /// failed.into_inner().close(main)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn close(self, main: MainThreadMarker) -> Result<Option<Error>, CloseError<Self>> {
        let _ = main;
        match Arc::try_unwrap(self.inner) {
            Ok(mut inner) => Ok(inner.end()),
            Err(inner) => Err(CloseError {
                inner: Self { inner },
                error: Error::in_call(
                    ErrorKind::Busy,
                    "close the initialization",
                    "a clone or a controller still holds the initialization",
                ),
            }),
        }
    }
}

#[cfg(test)]
mod uninitialize_tests {
    use super::*;

    #[test]
    fn a_panic_in_the_deinitialization_is_the_error_and_a_return_is_none() {
        let error = guard_uninitialize(|| panic!("the plug-in blew up")).expect("the panic");
        assert_eq!(error.kind(), ErrorKind::Panicked);
        assert!(error.to_string().contains("the plug-in blew up"), "{error}");
        assert!(guard_uninitialize(|| {}).is_none());
    }
}

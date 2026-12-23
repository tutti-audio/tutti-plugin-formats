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
use crate::error::{Error, ErrorKind};
use crate::record::read_versioned;
use crate::value::{ContentTypeId, Generation, TransformationFlags};

/// The companion API a controller is bound with, which decides the legal channel-arrangement type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Companion {
    /// CLAP.
    Clap,
    /// VST 3.
    Vst3,
}

/// What keeps a factory's memory valid: the library or the factory object that gave it. Dropped after
/// everything that reads the factory.
pub type KeepAlive = Box<dyn Any + Send + Sync>;

struct FactoryInner {
    raw: *const sys::ARAFactory,
    /// The header fields as read once, at `from_raw`.
    table: sys::ARAFactory,
    info: FactoryInfo,
    _keep: KeepAlive,
}

/// A factory's facts: its names, ids and capabilities, as read once from the plug-in. A value of its own, for
/// an app that shows them where the plug-in is not loaded ([`Factory::info`]).
///
/// With the `serde` feature, reading one back refuses what [`Factory::from_raw`] refuses: an empty
/// generation range and content-based fades for one border only.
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

/// A plug-in's `ARAFactory`: its names, ids and capabilities, and the way to [initialize](Self::initialize)
/// it. Cloning is cheap; a clone shares the factory.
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

/// A display string the header does not require ("user-presentable meta information"): NULL reads as empty.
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

/// A count and a pointer the plug-in gave, as a slice, after the multiplication, the null check and the
/// alignment have been checked.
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
        ContentTypeId::try_from(raw).map_err(|raw| {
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
    /// The generations both the plug-in and this binding speak, oldest first.
    #[must_use]
    pub fn generations(&self) -> Vec<Generation> {
        Generation::ALL
            .into_iter()
            .filter(|g| (self.lowest..=self.highest).contains(&g.to_raw()))
            .collect()
    }

    /// The plug-in's `factoryID`: it identifies one version of one plug-in, and changes when the plug-in's
    /// archive ids or capabilities do (a cache key, not an identity across versions). Compare by value.
    #[must_use]
    pub fn factory_id(&self) -> &str {
        &self.factory_id
    }

    /// The plug-in's name (`plugInName`). Text the plug-in gave, unnormalized.
    #[must_use]
    pub fn plug_in_name(&self) -> &str {
        &self.plug_in_name
    }

    /// The manufacturer's name; empty when the plug-in gave none.
    #[must_use]
    pub fn manufacturer_name(&self) -> &str {
        &self.manufacturer_name
    }

    /// The plug-in's information URL; empty when the plug-in gave none.
    #[must_use]
    pub fn information_url(&self) -> &str {
        &self.information_url
    }

    /// The plug-in's version text; empty when the plug-in gave none.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The archive id the plug-in writes now (`documentArchiveID`): the host stores it beside the archive.
    #[must_use]
    pub fn document_archive_id(&self) -> &str {
        &self.document_archive_id
    }

    /// The archive ids the plug-in can still read, in the order of its preference.
    pub fn compatible_document_archive_ids(&self) -> impl ExactSizeIterator<Item = &str> + '_ {
        self.compatible_document_archive_ids
            .iter()
            .map(String::as_str)
    }

    /// The content types the plug-in can analyze.
    #[must_use]
    pub fn analyzeable_content_types(&self) -> &[ContentTypeId] {
        &self.analyzeable_content_types
    }

    /// The transformations a playback region may use.
    #[must_use]
    pub fn supported_transformations(&self) -> TransformationFlags {
        self.supported_transformations
    }

    /// Whether the plug-in can store an audio source into an audio file chunk.
    #[must_use]
    pub fn supports_storing_audio_file_chunks(&self) -> bool {
        self.supports_storing_audio_file_chunks
    }

    /// The companion API the factory is read as.
    #[must_use]
    pub fn companion(&self) -> Companion {
        self.companion
    }
}

impl Factory {
    /// Wraps the factory `raw` of a plug-in, read as `companion`'s.
    ///
    /// The header fields are copied here, so a plug-in that changes its factory later is not seen. A
    /// `structSize` below the first revision, a string that is null or not UTF-8, a missing mandatory
    /// callback, a generation range that is empty, a content type the header does not list and
    /// content-based fades enabled for one border only ("must be enabled for either both or neither
    /// border") are [`Malformed`](ErrorKind::Malformed). Fields past the plug-in's `structSize` are absent
    /// ([`supports_storing_audio_file_chunks`](Self::supports_storing_audio_file_chunks) is `false`).
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a null pointer, [`Malformed`](ErrorKind::Malformed)
    /// for a factory that breaks a rule above.
    ///
    /// # Safety
    ///
    /// * `raw` points to an `ARAFactory` of the plug-in whose first `structSize` bytes are readable, and
    ///   whose strings and arrays are valid, for as long as `keep` is alive; they are read-only and may be
    ///   read from any thread.
    /// * `keep` owns whatever provides `raw` (the library, the factory object): it is released only after
    ///   the last [`Initialized`] of this factory is gone. It is `Send + Sync`, so a provider that is not
    ///   (a COM object) is held in a main-thread cell by the glue.
    /// * The plug-in's callbacks (the factory's function pointers and the ones of every controller made from it)
    ///   stay callable while `keep` lives: the library is not unloaded under them.
    /// * `raw`'s address identifies the factory: two calls with the same address are one factory, and
    ///   [`initialize`](Self::initialize) shares one initialization between them. Two different plug-ins never
    ///   give the same address while either is alive.
    /// * `companion` is the API the plug-in will be bound with.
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

    /// The factory's facts, as a value of their own.
    #[must_use]
    pub fn info(&self) -> &FactoryInfo {
        &self.inner.info
    }

    /// [`FactoryInfo::generations`].
    #[must_use]
    pub fn generations(&self) -> Vec<Generation> {
        self.inner.info.generations()
    }

    /// [`FactoryInfo::factory_id`].
    #[must_use]
    pub fn factory_id(&self) -> &str {
        self.inner.info.factory_id()
    }

    /// [`FactoryInfo::plug_in_name`].
    #[must_use]
    pub fn plug_in_name(&self) -> &str {
        self.inner.info.plug_in_name()
    }

    /// [`FactoryInfo::manufacturer_name`].
    #[must_use]
    pub fn manufacturer_name(&self) -> &str {
        self.inner.info.manufacturer_name()
    }

    /// [`FactoryInfo::information_url`].
    #[must_use]
    pub fn information_url(&self) -> &str {
        self.inner.info.information_url()
    }

    /// [`FactoryInfo::version`].
    #[must_use]
    pub fn version(&self) -> &str {
        self.inner.info.version()
    }

    /// [`FactoryInfo::document_archive_id`].
    #[must_use]
    pub fn document_archive_id(&self) -> &str {
        self.inner.info.document_archive_id()
    }

    /// [`FactoryInfo::compatible_document_archive_ids`].
    pub fn compatible_document_archive_ids(&self) -> impl ExactSizeIterator<Item = &str> + '_ {
        self.inner.info.compatible_document_archive_ids()
    }

    /// [`FactoryInfo::analyzeable_content_types`].
    #[must_use]
    pub fn analyzeable_content_types(&self) -> &[ContentTypeId] {
        self.inner.info.analyzeable_content_types()
    }

    /// [`FactoryInfo::supported_transformations`].
    #[must_use]
    pub fn supported_transformations(&self) -> TransformationFlags {
        self.inner.info.supported_transformations()
    }

    /// [`FactoryInfo::supports_storing_audio_file_chunks`].
    #[must_use]
    pub fn supports_storing_audio_file_chunks(&self) -> bool {
        self.inner.info.supports_storing_audio_file_chunks()
    }

    /// [`FactoryInfo::companion`].
    #[must_use]
    pub fn companion(&self) -> Companion {
        self.inner.info.companion()
    }

    /// The plug-in's own factory pointer, which its controllers' `getFactory` answers.
    pub(crate) fn raw(&self) -> *const sys::ARAFactory {
        self.inner.raw
    }

    pub(crate) fn table(&self) -> &sys::ARAFactory {
        &self.inner.table
    }

    /// `initializeARAWithConfiguration`, at the newest generation both sides speak that is at most `max`.
    ///
    /// A second `initialize` of the same factory while an [`Initialized`] lives shares it when it would pick
    /// the same generation. The `assert` mode applies when the first initialization of a generation is
    /// made: the cell is one per generation, shared by every plug-in.
    ///
    /// # Errors
    ///
    /// [`Incompatible`](ErrorKind::Incompatible) when no generation up to `max` is common,
    /// [`InvalidInput`](ErrorKind::InvalidInput) when a live initialization of this factory picked
    /// another generation, [`Busy`](ErrorKind::Busy) when the factory's last initialization was dropped off the
    /// thread that made it (it leaked: the plug-in is still initialized and is never uninitialized) and
    /// [`Panicked`](ErrorKind::Panicked) for a panic in the plug-in's call.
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
    /// Initialized; the weak reference is dead once the last [`Initialized`] and controller are gone.
    Live(Weak<InitInner>),
    /// The last hold was dropped off the initializing thread: the plug-in stays initialized for good.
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

/// A factory that is initialized: the plug-in accepts controllers. Cloning shares the initialization;
/// `uninitializeARA` runs when the last clone and the last controller are gone.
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
    /// The generation `initialize` picked.
    #[must_use]
    pub fn generation(&self) -> Generation {
        self.inner.generation
    }

    /// The factory.
    #[must_use]
    pub fn factory(&self) -> &Factory {
        &self.inner.factory
    }

    /// How many asserts the plug-ins of this generation raised.
    #[must_use]
    pub fn assertions(&self) -> AssertCounts {
        assertion::counts(self.inner.generation)
    }

    /// Whether any plug-in of this generation raised an assert: after one the plug-in has said the host broke
    /// a rule, and what follows is undefined. The assert is a debug facility (a release plug-in does not
    /// call it), so `false` says nothing about whether a call went wrong.
    #[must_use]
    pub fn failed_assertion(&self) -> bool {
        assertion::failed(self.inner.generation)
    }

    /// The first assert raised, with the call the thread was in.
    #[must_use]
    pub fn first_assertion(&self) -> Option<Assertion> {
        assertion::first(self.inner.generation)
    }

    /// Ends this clone: when it is the last and no controller lives, `uninitializeARA` runs now, on the
    /// main thread (`main` is the proof, and is not stored). Gives the initialization back while it is still in
    /// use, as [`Arc::try_unwrap`] does.
    ///
    /// The value is a panic in the plug-in's `uninitializeARA` ([`ErrorKind::Panicked`]); the initialization
    /// is over all the same. When a controller's end, or a drop, is what runs `uninitializeARA`, a panic there
    /// is caught and says nothing.
    ///
    /// # Errors
    ///
    /// `Err(self)` while another clone or a controller holds the initialization.
    pub fn close(self, main: MainThreadMarker) -> Result<Option<Error>, Self> {
        let _ = main;
        match Arc::try_unwrap(self.inner) {
            Ok(mut inner) => Ok(inner.end()),
            Err(inner) => Err(Self { inner }),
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

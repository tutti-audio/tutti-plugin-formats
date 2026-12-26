//! ARA for CLAP plug-ins: finding a plug-in's factory and binding instances of it.
//!
//! * [`factory`] gives the [`Factory`] of a loaded plug-in, read from its own library.
//! * [`factories`] reads a library's `clap_ara_factory`
//!   ([`Entry::raw_factory`](tutti_clap::Entry::raw_factory)) and [`AraFactories::for_plugin`]
//!   gives the [`Factory`] of one plug-in id, matched by `get_plugin_id` and never by index.
//! * [`bind`] binds a not-yet-active plug-in to a [`DocumentController`] and gives its
//!   [`ExtensionInstance`]; the value the plug-in keeps (and that keeps the controller alive) is
//!   stored with `Plugin::keep_until_destroyed`, which also refuses a plug-in that has been used,
//!   **before** the plug-in's bind is called.
//! * [`playback_renderer`] makes the playback renderer view over the borrow of the not-active
//!   plug-in.
//!
//! # Examples
//!
//! From a freshly loaded plug-in to one that plays a region:
//!
//! ```no_run
//! use tutti_ara::clap;
//! use tutti_ara::tutti_clap::{Inactive, Plugin};
//! use tutti_ara::tutti_rt_main_thread::MainThreadMarker;
//! use tutti_ara::*;
//!
//! fn open(
//!     plugin: &mut Plugin<Inactive>,
//!     main: MainThreadMarker,
//!     audio: impl AudioAccess,
//!     region: PlaybackRegionId,
//! ) -> Result<(DocumentController, ExtensionInstance), Box<dyn std::error::Error>> {
//!     let factory = clap::factory(plugin)?.ok_or("this plug-in has no ARA")?;
//!     let init = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
//!     let services = HostServices::builder(audio).build();
//!     let controller = init.create_controller(main, services, &DocumentProperties::new())?;
//!
//!     // Bind before the plug-in is activated or given any state.
//!     let mut bound = clap::bind(plugin, &controller, Roles::all(), Roles::all())?;
//!
//!     // ... create the model, with `region` in it, in an edit cycle ...
//!
//!     clap::playback_renderer(&mut bound, plugin)?.add_region(region)?;
//!     Ok((controller, bound))
//! }
//! ```
//!
//! # Threads
//!
//! `tutti-clap` enters a [`RealtimeScope`](tutti_rt_scope::RealtimeScope) around every audio-thread
//! call it makes into a plug-in that does not render offline (`process`, `start_processing`,
//! `stop_processing`, `reset` and the audio-thread extension calls). So this crate's
//! [`HeadTailTimes`](crate::HeadTailTimes) and other render-thread calls know they are on a render
//! thread without your application doing anything.
//!
//! A `tutti_rt_lock` lock taken inside a scope and the drop of a `ControlDrop` panic in a debug
//! build. An allocation is not caught by the scope, only by a checking global allocator that asks
//! `RealtimeScope::is_inside` (see the crate docs).
//!
//! A thread your application runs a plug-in's processing on outside `tutti-clap`'s calls (a raw
//! extension pointer, say) must mark itself with a scope. The binding itself never takes a lock or
//! allocates on those calls.
//!
//! # Latency
//!
//! "The latency must be read after the bind": read a plug-in's `clap_plugin_latency` after [`bind`]
//! (and after the first region is added to a playback renderer) and not before.

use std::ffi::CStr;
use std::marker::PhantomData;

use tutti_ara_sys as sys;
use tutti_clap::{Entry, Inactive, Main, Plugin};

use crate::content::MAX_ITEMS;
use crate::controller::DocumentController;
use crate::error::{Error, ErrorKind};
use crate::factory::{Companion, Factory};
use crate::roles::{Bind, ExtensionInstance, PlaybackRenderer, Roles, check_factory};

/// The feature string of a plug-in that supports ARA (`"ara:supported"`), in its descriptor's
/// features.
pub const FEATURE_ARA_SUPPORTED: &str = feature(sys::CLAP_PLUGIN_FEATURE_ARA_SUPPORTED);

/// The feature string of a plug-in that needs ARA to work (`"ara:required"`).
pub const FEATURE_ARA_REQUIRED: &str = feature(sys::CLAP_PLUGIN_FEATURE_ARA_REQUIRED);

/// The header's feature string as text; the header's strings are ASCII.
const fn feature(string: &CStr) -> &str {
    match string.to_str() {
        Ok(text) => text,
        Err(_) => panic!("an ARA feature string is ASCII"),
    }
}

/// The ARA factories of a CLAP library: what `clap_entry.get_factory` gave for the ARA factory id,
/// matched to plug-ins by their ids.
///
/// It keeps the library loaded, and so does every [`Factory`] it gives.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::clap::AraFactories;
/// use tutti_ara::{Error, Factory};
///
/// fn first_factory(list: &AraFactories) -> Result<Option<Factory>, Error> {
///     if list.uses_draft_id() {
///         println!("this library still uses the draft id");
///     }
///     match list.plugin_ids()?.first() {
///         Some(id) => list.for_plugin(id).map(Some),
///         None => Ok(None),
///     }
/// }
/// ```
#[derive(Clone)]
pub struct AraFactories {
    entry: Entry,
    factory: *const sys::clap_ara_factory,
    draft_id: bool,
}

impl std::fmt::Debug for AraFactories {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AraFactories")
            .field("draft_id", &self.draft_id)
            .finish_non_exhaustive()
    }
}

/// The ARA factory list of `entry`'s library.
///
/// Asks for `CLAP_EXT_ARA_FACTORY`, then for its draft id `CLAP_EXT_ARA_FACTORY_COMPAT` (the header
/// marks it to be removed in 2026; it is read by exception to the crate's no-drafts rule, after the
/// final id, so a library that answers both is read through the final one: see
/// [`AraFactories::uses_draft_id`]).
///
/// # Errors
///
/// [`NotFound`](ErrorKind::NotFound) when the library has no ARA factory,
/// [`Malformed`](ErrorKind::Malformed) for a factory with no `get_factory_count`, `get_ara_factory`
/// or `get_plugin_id`.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::clap;
/// use tutti_ara::tutti_clap::Entry;
///
/// fn names(entry: &Entry) -> Result<(), tutti_ara::Error> {
///     let list = clap::factories(entry)?;
///     for id in list.plugin_ids()? {
///         println!("{id}: {}", list.for_plugin(&id)?.info().plug_in_name());
///     }
///     Ok(())
/// }
/// ```
pub fn factories(entry: &Entry) -> Result<AraFactories, Error> {
    find_factories(entry)?.ok_or_else(|| {
        Error::in_call(
            ErrorKind::NotFound,
            READ_LIST,
            "the library has no ARA factory",
        )
    })
}

const READ_LIST: &str = "read the CLAP library's ARA factory";

/// [`factories`], with `None` for a library that has no ARA factory.
fn find_factories(entry: &Entry) -> Result<Option<AraFactories>, Error> {
    let (raw, draft_id) = match entry.raw_factory(sys::CLAP_EXT_ARA_FACTORY) {
        Some(raw) => (raw, false),
        None => match entry.raw_factory(sys::CLAP_EXT_ARA_FACTORY_COMPAT) {
            Some(raw) => (raw, true),
            None => return Ok(None),
        },
    };
    let factory = raw.as_ptr().cast::<sys::clap_ara_factory>().cast_const();
    // SAFETY: the library's factory struct, valid while the entry is loaded (`raw` borrows it; the copy of the
    // pointer is kept next to a clone of the entry).
    let table = unsafe { *factory };
    if table.get_factory_count.is_none()
        || table.get_ara_factory.is_none()
        || table.get_plugin_id.is_none()
    {
        return Err(Error::malformed(
            READ_LIST,
            "the factory has no get_factory_count, get_ara_factory or get_plugin_id",
        ));
    }
    Ok(Some(AraFactories {
        entry: entry.clone(),
        factory,
        draft_id,
    }))
}

/// The ARA [`Factory`] of a loaded plug-in, read from its own library: the one the library's ARA
/// factory list names by the plug-in's descriptor id. `None` when the library has no ARA factory
/// list or the list has none for this plug-in.
///
/// The factory keeps the library loaded and may outlive the plug-in.
///
/// # Errors
///
/// [`Malformed`](ErrorKind::Malformed) for a factory list or a factory the header does not allow
/// (see [`factories`] and [`AraFactories::for_plugin`]).
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn factory<S: Main>(plugin: &Plugin<S>) -> Result<Option<Factory>, Error> {
    match find_factories(plugin.entry())? {
        Some(list) => list.find(&plugin.descriptor().id),
        None => Ok(None),
    }
}

impl AraFactories {
    fn table(&self) -> sys::clap_ara_factory {
        // SAFETY: the library's factory struct, read-only and valid while `self.entry` lives; the functions
        // were checked present in `factories`.
        unsafe { *self.factory }
    }

    /// Returns how many ARA factories the library lists: 0 for a list with no `get_factory_count`,
    /// and for one that counts above 1,048,576 (2^20).
    #[must_use]
    pub fn len(&self) -> usize {
        self.count().map_or(0, |count| count as usize)
    }

    /// The library's count of its factories, refused above the most a host lists.
    fn count(&self) -> Result<u32, Error> {
        let Some(count) = self.table().get_factory_count else {
            return Ok(0);
        };
        // SAFETY: the library's function with its own factory pointer; `get_factory_count` is
        // `[thread-safe]` by CLAP's convention for factories.
        let count = unsafe { count(self.factory) };
        if count as usize > MAX_ITEMS {
            return Err(Error::malformed(
                FIND_FACTORY,
                format_args!("the factory list counts {count} ARA factories"),
            ));
        }
        Ok(count)
    }

    /// The ids of the CLAP plug-ins the list has a factory for, in the list's order.
    ///
    /// ```no_run
    /// # fn each(list: &tutti_ara::clap::AraFactories) -> Result<(), tutti_ara::Error> {
    /// for id in list.plugin_ids()? {
    ///     let factory = list.for_plugin(&id)?;
    ///     println!("{id}: {}", factory.info().plug_in_name());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Malformed`](ErrorKind::Malformed) for a factory with no `get_plugin_id`, for an id that is
    /// null or not UTF-8, and for a count above 1,048,576 (2^20).
    pub fn plugin_ids(&self) -> Result<Vec<String>, Error> {
        let Some(get_id) = self.table().get_plugin_id else {
            return Err(Error::malformed(
                FIND_FACTORY,
                "the factory has no get_plugin_id",
            ));
        };
        (0..self.count()?)
            .map(|index| {
                // SAFETY: the library's function with its own factory pointer and an index below its count.
                let id = unsafe { get_id(self.factory, index) };
                let bad = || {
                    Error::malformed(
                        FIND_FACTORY,
                        format_args!("the ARA factory {index} has a null or non-UTF-8 plug-in id"),
                    )
                };
                if id.is_null() {
                    return Err(bad());
                }
                // SAFETY: a non-null id is a NUL-terminated string the library keeps while it is loaded.
                let id = unsafe { std::ffi::CStr::from_ptr(id) };
                id.to_str().map(str::to_owned).map_err(|_| bad())
            })
            .collect()
    }

    /// Returns whether the library lists none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns whether the list was found under the draft id (`CLAP_EXT_ARA_FACTORY_COMPAT`),
    /// because the final id answered nothing.
    #[must_use]
    pub fn uses_draft_id(&self) -> bool {
        self.draft_id
    }

    /// The ARA [`Factory`] of the plug-in `plugin_id` (the id of its CLAP descriptor).
    ///
    /// Matches by `get_plugin_id`, never by index: the header says nothing of the order or count
    /// relative to the plug-in factory's list.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) when no ARA factory is for that plug-in,
    /// [`Malformed`](ErrorKind::Malformed) for a null id or a factory the header does not allow
    /// (see [`Factory::from_raw`]).
    ///
    /// # Examples
    ///
    /// See [`factories`] for an example.
    pub fn for_plugin(&self, plugin_id: &str) -> Result<Factory, Error> {
        self.find(plugin_id)?.ok_or_else(|| {
            Error::in_call(
                ErrorKind::NotFound,
                FIND_FACTORY,
                format_args!("no ARA factory is for the plug-in {plugin_id:?}"),
            )
        })
    }

    /// [`for_plugin`](Self::for_plugin), with `None` for a plug-in the list has no factory for.
    fn find(&self, plugin_id: &str) -> Result<Option<Factory>, Error> {
        let table = self.table();
        let (Some(get_id), Some(get_factory)) = (table.get_plugin_id, table.get_ara_factory) else {
            return Err(Error::malformed(
                FIND_FACTORY,
                "the factory has no get_plugin_id",
            ));
        };
        for index in 0..self.count()? {
            // SAFETY: the library's function with its own factory pointer and an index below its count.
            let id = unsafe { get_id(self.factory, index) };
            if id.is_null() {
                return Err(Error::malformed(
                    FIND_FACTORY,
                    format_args!("the ARA factory {index} has a null plug-in id"),
                ));
            }
            // SAFETY: a non-null id is a NUL-terminated string valid at least until the next call.
            if unsafe { CStr::from_ptr(id) }.to_bytes() != plugin_id.as_bytes() {
                continue;
            }
            // SAFETY: as above.
            let raw = unsafe { get_factory(self.factory, index) };
            // SAFETY: the library's `ARAFactory` is valid while the library is loaded, which the kept entry
            // clone guarantees; it is read-only and readable from any thread.
            return unsafe {
                Factory::from_raw(raw, Box::new(self.entry.clone()), Companion::Clap)
            }
            .map(Some);
        }
        Ok(None)
    }
}

const FIND_FACTORY: &str = "find the ARA factory of a CLAP plug-in";

/// Binds `plugin` to `document` with the roles `assigned` among the `known` ones, and gives the
/// instance's [`ExtensionInstance`].
///
/// Call it on the main thread, on a plug-in that has not been activated and has loaded neither
/// state nor a preset, before anything else: the header allows the bind "only once during the
/// lifetime of the CLAP plug-in, before the first call to activate or load or other processing
/// related extensions or the creation of the GUI". The plug-in's own `Plugin::keep_until_destroyed`
/// refuses a plug-in that has been used, and nothing is then sent to the plug-in. The plug-in's own
/// `bind_to_document_controller` is the plug-in call: even when it answers null the plug-in has
/// been called and counts as used.
///
/// The plug-in counts as used for a bind as soon as the value is stored, which is before the
/// factory check and the plug-in's bind: a bind that fails after that (a factory that is not the
/// controller's, a null answer) leaves the plug-in holding an [`ExtensionInstance`] value that
/// never bound, and the plug-in cannot be bound again; drop it and load another.
///
/// The controller outlives the plug-in: the plug-in keeps a hold on it until it is destroyed, and
/// [`DocumentController::close`] answers `Busy` meanwhile. Read the plug-in's latency after this
/// call.
///
/// # Errors
///
/// [`InvalidInput`](ErrorKind::InvalidInput) when `assigned` is not inside `known`, when the
/// controller was made for VST 3 or when the plug-in has been used (before the plug-in is reached),
/// [`Unsupported`](ErrorKind::Unsupported) when the plug-in has no ARA extension,
/// [`Malformed`](ErrorKind::Malformed) when its extension, its factory or its answer breaks a rule
/// of the header ([`Roles`] says which), [`Refused`](ErrorKind::Refused) when it answers null.
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn bind(
    plugin: &mut Plugin<Inactive>,
    document: &DocumentController,
    known: Roles,
    assigned: Roles,
) -> Result<ExtensionInstance, Error> {
    const CALL: &str = "bind a CLAP plug-in to a document controller";
    let bind = Bind::new(
        document,
        Companion::Clap,
        plugin.id().get(),
        known,
        assigned,
    )?;
    let controller = bind.controller_ref()?;
    let mut extension = plugin
        .raw_extension(sys::CLAP_EXT_ARA_PLUGINEXTENSION)
        .map(|raw| raw.as_ptr());
    if extension.is_none() {
        extension = plugin
            .raw_extension(sys::CLAP_EXT_ARA_PLUGINEXTENSION_COMPAT)
            .map(|raw| raw.as_ptr());
    }
    let extension = extension.ok_or_else(|| {
        Error::in_call(
            ErrorKind::Unsupported,
            CALL,
            "the plug-in has no ARA plug-in extension",
        )
    })?;
    let table = extension
        .cast::<sys::clap_ara_plugin_extension>()
        .cast_const();
    // SAFETY: the plug-in's extension struct, valid while the plug-in lives; read once.
    let table = unsafe { *table };
    let (Some(get_factory), Some(bind_call)) =
        (table.get_factory, table.bind_to_document_controller)
    else {
        return Err(Error::malformed(
            CALL,
            "the extension has no get_factory or bind_to_document_controller",
        ));
    };
    // SAFETY: the pointer is used for the plug-in's own calls below, on the main thread, and not kept; it does not
    // count as a use (only the binding's own entry points do).
    let raw = unsafe { plugin.raw_plugin() }
        .as_ptr()
        .cast::<sys::clap_plugin_t>()
        .cast_const();
    // The value is stored first: the plug-in refuses it once used, and then nothing was sent to it. From
    // here on a failure gives the hold on the controller back at once.
    plugin
        .keep_until_destroyed(bind.value())
        .map_err(|source| {
            Error::with_source(
                ErrorKind::InvalidInput,
                CALL,
                "the plug-in cannot take a value to keep (it has already been used, or keeps one)",
                source,
            )
        })?;
    let answered = (|| {
        // SAFETY: the extension's function with the plug-in it came from.
        let factory = bind.call(|| unsafe { get_factory(raw) })?;
        // SAFETY: the plug-in's factory, valid for the call.
        unsafe { check_factory(document, factory, CALL) }?;
        bind.call(|| {
            // SAFETY: the extension's function with the plug-in, the plug-in's own controller ref and the
            // roles, once, on the main thread, before the plug-in's first activation.
            unsafe { bind_call(raw, controller, known.bits(), assigned.bits()) }
        })
    })();
    match answered {
        Ok(instance) => bind.finish(known, instance),
        Err(error) => {
            bind.abandon();
            Err(error)
        }
    }
}

/// The playback renderer view of `bound`, over the borrow of `plugin`, the plug-in `bound` was made
/// for.
///
/// The borrow of `plugin` lasts as long as the view, so the plug-in cannot be activated meanwhile:
/// the header allows the calls only "when the plug-in is not in render-state".
///
/// # Errors
///
/// [`InvalidInput`](ErrorKind::InvalidInput) when `plugin` is not the instance `bound` was made for
/// (a plug-in of the other companion API never is) or the role was not assigned,
/// [`Gone`](ErrorKind::Gone) when the instance was destroyed.
///
/// # Examples
///
/// See the [module documentation](self) for an example.
pub fn playback_renderer<'a>(
    bound: &'a mut ExtensionInstance,
    plugin: &'a mut Plugin<Inactive>,
) -> Result<PlaybackRenderer<'a>, Error> {
    PlaybackRenderer::new(bound, Companion::Clap, plugin.id().get(), PhantomData)
}

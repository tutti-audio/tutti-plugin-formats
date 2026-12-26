use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadMarker;

use crate::archive::RestoreCycle;
use crate::controller_state::{ControllerState, PluginInstance, from_raw, read_versioned, to_raw};
use crate::counts::{Counts, LEAKED_CONTROLLERS};
use crate::error::{CloseError, CreateError, Error, ErrorKind};
use crate::events::{Events, Notices};
use crate::factory::Initialized;
use crate::head_tail::{HeadTailShared, HeadTailTimes};
use crate::host::{self, HostServices};
use crate::properties::DocumentProperties;
use crate::registry;

/// Reads a mandatory callback of the plug-in's controller interface: its function and the
/// controller ref.
macro_rules! callback {
    ($state:expr, $call:expr, $field:ident) => {{
        $state
            .instance($call)
            .and_then(|instance| match { instance.interface.$field } {
                Some(function) => Ok::<_, $crate::error::Error>((instance.controller, function)),
                None => Err($crate::error::Error::malformed(
                    $call,
                    concat!("the plug-in has no ", stringify!($field)),
                )),
            })
    }};
}
pub(crate) use callback;

impl Initialized {
    /// Creates the plug-in's controller for a new, empty document.
    ///
    /// The [`HostServices`] are what the plug-in may call back. They move into the controller and
    /// stay until it is destroyed. This is `createDocumentControllerWithDocument`.
    ///
    /// # Errors
    ///
    /// Returns a [`CreateError`], which gives the services back:
    ///
    /// - [`Refused`](ErrorKind::Refused) if the plug-in returns null;
    /// - [`Malformed`](ErrorKind::Malformed) if what it returns is too short for the ARA version,
    ///   or has a null or `-1` controller ref;
    /// - [`InvalidInput`](ErrorKind::InvalidInput) for a name with a NUL.
    ///
    /// A plug-in that returns a malformed controller may still hold the host's side, so that is
    /// leaked and the controller is never destroyed. It does not keep ARA from ending.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::{DocumentProperties, HostServices};
    ///
    /// # let main = main_thread();
    /// # let initialized = initialized(main);
    /// let services = HostServices::builder(NoAudio).with_model_updates().build();
    /// let document = DocumentProperties::new().with_name("demo song");
    /// let controller = initialized.create_controller(main, services, &document)?;
    /// assert_eq!(controller.generation(), initialized.generation());
    /// controller.close(main)?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn create_controller(
        &self,
        main: MainThreadMarker,
        services: HostServices,
        properties: &DocumentProperties<'_>,
    ) -> Result<DocumentController, CreateError> {
        const CALL: &str = "create the document controller";
        let fail = |services: HostServices, error: Error| CreateError { services, error };
        let factory = self.factory();
        let Some(create) = ({ factory.table().createDocumentControllerWithDocument }) else {
            return Err(fail(
                services,
                Error::malformed(
                    CALL,
                    "the factory has no createDocumentControllerWithDocument",
                ),
            ));
        };
        let max_regions = services.max_regions;
        let key = registry::reserve();
        let host_instance = host::host_instance(key, &services, self.generation());
        let state = Arc::new(ControllerState::new(
            self.clone(),
            main.thread(),
            host_instance,
            services.clone(),
        ));
        let _ = state.key.set(key);
        registry::publish(key, Arc::clone(&state));
        let host_instance = &raw const *state.host_instance;
        let created = properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the factory's function, valid while the factory is; the host instance is boxed in
                // the state, which the registry keeps alive until the controller is destroyed, and the
                // properties are valid for the call.
                unsafe { create(host_instance, raw) }
            })
        });
        let instance = match created {
            Ok(Ok(instance)) => instance,
            Ok(Err(error)) | Err(error) => {
                registry::remove(key);
                return Err(fail(services, error));
            }
        };
        if instance.is_null() {
            registry::remove(key);
            return Err(fail(
                services,
                Error::in_call(
                    ErrorKind::Refused,
                    CALL,
                    "the plug-in returned no controller",
                ),
            ));
        }
        match read_instance(instance).and_then(|plugin| {
            check_factory(&state, factory, &plugin)?;
            Ok(plugin)
        }) {
            Ok(plugin) => {
                if let Some(call) = { plugin.interface.getPlaybackRegionHeadAndTailTime } {
                    let _ = state.head_tail.set(Arc::new(HeadTailShared::new(
                        call,
                        to_raw(plugin.controller),
                        max_regions,
                        state.counters.bad_head_tail_times.clone(),
                    )));
                }
                let _ = state.instance.set(plugin);
                Ok(DocumentController {
                    state,
                    main,
                    released: false,
                    _not_send: std::ptr::null(),
                })
            }
            Err(error) => {
                // The plug-in holds the host instance, so the state stays where it is (leaked, its registry
                // slot too: a late call still finds it). Its hold on the initialization is released: a
                // plug-in that answered nonsense does not pin `uninitializeARA` for good.
                drop(state.init.lock().take());
                std::mem::forget(state);
                Err(fail(services, error))
            }
        }
    }
}

/// `getFactory`: "the static ARA factory that was used to create this controller". A plug-in that
/// answers another one (or none) is not the plug-in the factory described. The plug-in may omit the
/// call.
fn check_factory(
    state: &ControllerState,
    factory: &crate::Factory,
    plugin: &PluginInstance,
) -> Result<(), Error> {
    const CALL: &str = "create the document controller";
    let Some(get_factory) = ({ plugin.interface.getFactory }) else {
        return Ok(());
    };
    // SAFETY: the plug-in's function with its own controller ref.
    let answered = state.call(CALL, || unsafe { get_factory(plugin.controller) })?;
    if answered == factory.raw() {
        Ok(())
    } else {
        Err(Error::malformed(
            CALL,
            "the controller's getFactory answers another factory than the one it was created with",
        ))
    }
}

fn read_instance(
    instance: *const sys::ARADocumentControllerInstance,
) -> Result<PluginInstance, Error> {
    const CALL: &str = "create the document controller";
    // SAFETY: the plug-in returned a non-null instance, whose `structSize` is its first field.
    let size = unsafe { instance.cast::<usize>().read_unaligned() };
    if size < sys::kARADocumentControllerInstanceMinSize {
        return Err(Error::malformed(
            CALL,
            format_args!("the instance's structSize {size} is below the first revision's"),
        ));
    }
    // SAFETY: `size` bytes are readable by the plug-in's `structSize`.
    let instance = unsafe { read_versioned(instance, size) };
    let controller = { instance.documentControllerRef };
    if controller.is_null() || controller.addr() == usize::MAX {
        return Err(Error::malformed(CALL, "the controller ref is null or -1"));
    }
    let interface = { instance.documentControllerInterface };
    if interface.is_null() {
        return Err(Error::malformed(CALL, "the controller interface is null"));
    }
    // SAFETY: the interface's `structSize` is its first field.
    let table_size = unsafe { interface.cast::<usize>().read_unaligned() };
    // The calls of 2.0 Final: the region sequences, the head and tail time and the archive calls.
    let required =
        sys::implemented_size::<sys::ARADocumentControllerInterface>("storeObjectsToArchive");
    if table_size < required {
        return Err(Error::malformed(
            CALL,
            format_args!(
                "the controller interface's structSize {table_size} does not cover the {required} bytes of the calls the generation requires"
            ),
        ));
    }
    // SAFETY: `table_size` bytes are readable by the plug-in's `structSize`.
    let interface = unsafe { read_versioned(interface, table_size) };
    Ok(PluginInstance {
        controller,
        interface,
    })
}

/// The `beginEditing` .. `endEditing` cycle of one controller.
pub(crate) struct EditCycle {
    /// A cycle is open (or was left open by a forgotten guard).
    open: AtomicBool,
    /// What the restores of the open cycle did.
    pub(crate) restored: Mutex<RestoreCycle>,
}

impl EditCycle {
    pub(crate) fn new() -> Self {
        Self {
            open: AtomicBool::new(false),
            restored: Mutex::new_initialized(RestoreCycle::default()),
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    /// Marks a cycle open; false when one already is.
    fn try_open(&self) -> bool {
        !self.open.swap(true, Ordering::AcqRel)
    }

    fn close(&self) {
        self.open.store(false, Ordering::Release);
    }
}

/// How long a controller lasts: who uses it, and whether its shutdown has begun.
pub(crate) struct Lifetime {
    /// The app's handle and every kept value.
    holders: AtomicU32,
    /// Shutdown has begun: no model call is made any more.
    closed: AtomicBool,
}

impl Lifetime {
    /// One holder: the app's handle.
    pub(crate) fn new() -> Self {
        Self {
            holders: AtomicU32::new(1),
            closed: AtomicBool::new(false),
        }
    }

    pub(crate) fn add_holder(&self) {
        self.holders.fetch_add(1, Ordering::AcqRel);
    }

    /// Takes one holder away; true when it was the last.
    fn remove_holder(&self) -> bool {
        self.holders.fetch_sub(1, Ordering::AcqRel) == 1
    }

    fn has_one_holder(&self) -> bool {
        self.holders.load(Ordering::Acquire) == 1
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}

/// The plug-in's side of one document: what you change the model and ask the plug-in through.
///
/// [`Initialized::create_controller`] makes it. It stays on the thread that made it (it is
/// `!Send`), which ARA calls the model thread.
///
/// The model changes only inside an edit cycle: [`edit`](Self::edit) gives an [`Edit`] guard that
/// holds the controller `&mut`. So a change outside a cycle, a second cycle, and saving during one
/// do not compile.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// # let main = main_thread();
/// let mut controller = empty(main);
///
/// let mut edit = controller.edit()?;
/// edit.create_musical_context(SONG, &MusicalContextProperties::new())?;
/// edit.finish();
///
/// // From time to time, let the plug-in report what it did.
/// controller.notify_model_updates()?;
/// for event in controller.events() {
///     println!("{event:?}");
/// }
///
/// controller.close(main)?;
/// # Ok::<(), tutti_ara::Error>(())
/// ```
///
/// # How long it lives
///
/// A plug-in instance bound to the controller keeps it alive too, because "rendering the plug-in,
/// accessing its state or showing its UI is only valid as long as the ARA document controller it
/// has been bound is still alive". [`close`](Self::close) refuses while one does. Dropping the
/// handle gives up its share, and the **last** share given up destroys the controller, on the
/// thread it was made on. Given up elsewhere, the controller leaks and is counted in
/// [`Counts::leaked_controllers`].
///
/// Objects still in the model then are destroyed first, those that depend on others before those
/// they depend on, inside one edit cycle: "The host must delete all objects associated with the
/// document graph before making this call" (`destroyDocumentController`).
pub struct DocumentController {
    pub(crate) state: Arc<ControllerState>,
    #[allow(
        dead_code,
        reason = "the proof that the thread is the model thread, and what makes the handle !Send"
    )]
    main: MainThreadMarker,
    released: bool,
    /// A raw pointer: what makes the handle `!Send`, kept as a field and not as `PhantomData` so
    /// that the compiler's error names this crate's type and not a std source file.
    _not_send: *const (),
}

impl std::fmt::Debug for DocumentController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentController")
            .field("factory", &self.state.factory)
            .field("generation", &self.state.generation)
            .finish_non_exhaustive()
    }
}

impl DocumentController {
    /// Returns the plug-in's factory.
    #[must_use]
    pub fn factory(&self) -> &crate::Factory {
        &self.state.factory
    }

    /// Returns the version of ARA the controller speaks.
    #[must_use]
    pub fn generation(&self) -> crate::Generation {
        self.state.generation
    }

    /// Opens an edit cycle, in which the model can be changed (`beginEditing`).
    ///
    /// Dropping the [`Edit`] guard ends the cycle, also while unwinding from a panic.
    /// [`Edit::finish`] ends it and collects the plug-in's notices at once. Ending a cycle may take
    /// long: the plug-in applies the changes then.
    ///
    /// # Errors
    ///
    /// Returns [`Busy`](ErrorKind::Busy) while a cycle or a content reader is still open (a guard
    /// was forgotten), and [`Gone`](ErrorKind::Gone) for a controller that is closing.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = empty(main);
    /// {
    ///     let mut edit = controller.edit()?;
    ///     edit.create_musical_context(SONG, &MusicalContextProperties::new())?;
    /// } // the cycle ends here
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn edit(&mut self) -> Result<Edit<'_>, Error> {
        const CALL: &str = "begin editing";
        let state = &self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let (controller, begin) = callback!(state, CALL, beginEditing)?;
        if !state.edit_cycle.try_open() {
            return Err(Error::in_call(
                ErrorKind::Busy,
                CALL,
                "an edit cycle is already open: a guard was forgotten",
            ));
        }
        let begun = state.call(CALL, || {
            // SAFETY: the plug-in's function with its own controller ref, called on the model thread.
            unsafe { begin(controller) }
        });
        if let Err(error) = begun {
            state.edit_cycle.close();
            return Err(error);
        }
        state.edit_cycle.restored.lock().reset();
        Ok(Edit {
            controller: self,
            ended: false,
        })
    }

    /// Returns the guard of a cycle that [`Edit::suspend`] left open.
    ///
    /// Returns `None` if no cycle is open, a [`ContentReader`](crate::ContentReader) was forgotten, or
    /// the controller is closing.
    ///
    /// See [`Edit::suspend`] for an example.
    #[must_use = "dropping the guard ends the cycle"]
    pub fn resume_edit(&mut self) -> Option<Edit<'_>> {
        const CALL: &str = "resume editing";
        let state = &*self.state;
        if !state.edit_cycle.is_open()
            || state.ensure_open(CALL).is_err()
            || state.ensure_no_readers(CALL).is_err()
        {
            return None;
        }
        Some(Edit {
            controller: self,
            ended: false,
        })
    }

    /// Lets the plug-in tell the host what it has changed (`notifyModelUpdates`).
    ///
    /// The plug-in reports only during this call. Read the reports with [`events`](Self::events)
    /// and [`take_notices`](Self::take_notices). Call it regularly, for instance on a timer: the
    /// header says it "must be called periodically by the host whenever not editing nor restoring
    /// the document".
    ///
    /// # Errors
    ///
    /// Returns [`Busy`](ErrorKind::Busy) while an edit cycle or a content reader is open.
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
    /// let mut controller = song(main)?;
    /// controller.notify_model_updates()?;
    /// assert_eq!(controller.events().next(), None); // this plug-in changed nothing
    ///
    /// controller.edit()?.suspend();
    /// assert_eq!(controller.notify_model_updates().unwrap_err().kind(), ErrorKind::Busy);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn notify_model_updates(&mut self) -> Result<(), Error> {
        const CALL: &str = "notify model updates";
        self.state.ensure_open(CALL)?;
        self.state.ensure_idle(CALL)?;
        self.state.notify()
    }

    /// Returns what has gone wrong so far, as counts. See [`Counts`].
    #[must_use]
    pub fn counts(&self) -> Counts {
        self.state.counters.snapshot()
    }

    /// Takes the progress and failures reported since the last call. See [`Notices`].
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// controller.notify_model_updates()?;
    /// assert!(controller.take_notices().is_empty());
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    #[must_use = "the notices are taken: dropping them loses the changes"]
    pub fn take_notices(&mut self) -> Notices {
        self.state.pending.lock().take_notices()
    }

    /// Returns the changes and requests the plug-in sent, oldest first, removing each as it is
    /// read.
    ///
    /// What is not read stays queued, as with
    /// [`Receiver::try_iter`](std::sync::mpsc::Receiver::try_iter).
    ///
    /// Several reports about one object become one event, with the union of their ranges and only
    /// the "unchanged" flags that all of them had. A change to a live object is never lost.
    /// Destroying an object removes its pending event, since you made that change yourself.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::Event;
    ///
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// controller.notify_model_updates()?;
    /// for event in controller.events() {
    ///     match event {
    ///         Event::DocumentDataChanged => println!("save the project again"),
    ///         other => println!("{other:?}"),
    ///     }
    /// }
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn events(&mut self) -> Events<'_> {
        Events { state: &self.state }
    }

    /// Returns a handle for an audio thread to ask how long the region `id` sounds before and after
    /// itself.
    ///
    /// See [`HeadTailTimes`], which has an example.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for a region the controller does not hold,
    /// [`Malformed`](ErrorKind::Malformed) if the plug-in has no
    /// `getPlaybackRegionHeadAndTailTime`, and [`Gone`](ErrorKind::Gone) for a controller that is
    /// closing.
    pub fn head_tail_times(
        &self,
        id: crate::value::PlaybackRegionId,
    ) -> Result<HeadTailTimes, Error> {
        const CALL: &str = "get a region's head and tail time";
        self.state.ensure_open(CALL)?;
        let shared = self.state.head_tail.get().ok_or_else(|| {
            Error::malformed(CALL, "the plug-in has no getPlaybackRegionHeadAndTailTime")
        })?;
        let tables = self.state.tables.lock();
        let (handle, _) = tables.regions.live(id).ok_or_else(|| {
            Error::in_call(
                ErrorKind::NotFound,
                CALL,
                format_args!("the controller holds no playback region {}", id.get()),
            )
        })?;
        Ok(HeadTailTimes::new(
            Arc::clone(shared),
            handle.slot,
            handle.generation,
        ))
    }

    /// Destroys the controller, and the model objects still in it, and returns its final
    /// [`Counts`].
    ///
    /// `main` shows that the call is on the main thread; it is not stored.
    ///
    /// Stop rendering every bound plug-in instance first: this crate cannot stop the format's
    /// processing. The call waits for [`HeadTailTimes`] calls already inside the plug-in, and no
    /// later one reaches it.
    ///
    /// # Errors
    ///
    /// Returns the controller back, with [`Busy`](ErrorKind::Busy), while a bound plug-in instance
    /// keeps it.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let controller = song(main)?;
    /// let counts = controller.close(main)?;
    /// assert_eq!(counts.panics, 0);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn close(mut self, main: MainThreadMarker) -> Result<Counts, CloseError> {
        let _ = main;
        if !self.state.lifetime.has_one_holder() {
            return Err(CloseError {
                inner: self,
                error: Error::in_call(
                    ErrorKind::Busy,
                    "close the document controller",
                    "a kept value still holds the controller",
                ),
            });
        }
        self.released = true;
        self.state.release();
        Ok(self.state.counters.snapshot())
    }
}

impl Drop for DocumentController {
    fn drop(&mut self) {
        if !self.released {
            self.state.release();
        }
    }
}

/// An open edit cycle: the model is changed through its methods.
///
/// [`DocumentController::edit`] makes it, and dropping it ends the cycle (`endEditing`). It holds
/// the controller `&mut`, so nothing else touches the controller meanwhile. It can be kept across
/// frames of your user interface.
///
/// `mem::forget` of it is safe Rust and leaks: the plug-in stays inside the cycle. Later calls to
/// [`edit`](DocumentController::edit) and
/// [`notify_model_updates`](DocumentController::notify_model_updates) then return
/// [`Busy`](ErrorKind::Busy), and closing or dropping the controller ends the cycle.
///
/// A create call that fails leaves nothing behind, so its ids can be used again.
///
/// The create, update and destroy methods are listed below; the crate page builds an
/// [arrangement](crate#examples) with them.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// # let main = main_thread();
/// let mut controller = empty(main);
/// let mut edit = controller.edit()?;
/// edit.create_musical_context(SONG, &MusicalContextProperties::new())?;
/// let vocals = RegionSequenceProperties::new(SONG).with_name("Vocals");
/// edit.create_region_sequence(VOCALS, &vocals)?;
/// // Dropping the guard ends the cycle.
/// drop(edit);
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[must_use = "dropping the cycle ends it"]
pub struct Edit<'c> {
    pub(crate) controller: &'c mut DocumentController,
    ended: bool,
}

impl std::fmt::Debug for Edit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edit").finish_non_exhaustive()
    }
}

impl Edit<'_> {
    /// Lets go of the guard and leaves the cycle open.
    ///
    /// For an application that receives the calls of one cycle one at a time, such as from another
    /// process, and so cannot keep the guard. [`DocumentController::resume_edit`] gives it back.
    /// Until then the controller is as during the cycle. Dropping or closing the controller ends
    /// it.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = empty(main);
    /// let mut edit = controller.edit()?;
    /// edit.create_musical_context(SONG, &MusicalContextProperties::new())?;
    /// edit.suspend();
    ///
    /// // Later, on the next message:
    /// let edit = controller.resume_edit().expect("the cycle is still open");
    /// edit.finish();
    /// assert!(controller.resume_edit().is_none());
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn suspend(mut self) {
        self.ended = true;
    }

    /// Ends the cycle and then collects the plug-in's notices
    /// ([`notify_model_updates`](DocumentController::notify_model_updates)).
    ///
    /// The header asks this of a host that reads content, "within the same undo frame". Dropping
    /// the guard only ends the cycle.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = empty(main);
    /// let mut edit = controller.edit()?;
    /// edit.create_musical_context(SONG, &MusicalContextProperties::new())?;
    /// edit.finish();
    /// // The plug-in's notices of this cycle are already collected.
    /// println!("{}", controller.events().count());
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn finish(mut self) {
        self.end();
        // The plug-in gives no refusal; a panic is counted in `counts().panics`.
        let _ = self.controller.state.notify();
    }

    fn end(&mut self) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        self.controller.state.end_cycle();
    }
}

impl Drop for Edit<'_> {
    fn drop(&mut self) {
        self.end();
    }
}

impl ControllerState {
    pub(crate) fn ensure_open(&self, call: &'static str) -> Result<(), Error> {
        if self.lifetime.is_closed() {
            Err(Error::in_call(
                ErrorKind::Gone,
                call,
                "the controller is closing",
            ))
        } else {
            Ok(())
        }
    }

    /// `endEditing`: infallible, the plug-in gives no answer.
    fn end_cycle(&self) {
        const CALL: &str = "end editing";
        if let Ok((controller, end)) = callback!(self, CALL, endEditing) {
            let _ = self.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref, called on the model thread.
                unsafe { end(controller) }
            });
        }
        self.edit_cycle.close();
    }

    /// `notifyModelUpdates`, with the window in which the plug-in may send its notifications open.
    fn notify(&self) -> Result<(), Error> {
        const CALL: &str = "notify model updates";
        let (controller, notify) = callback!(self, CALL, notifyModelUpdates)?;
        self.in_notify.store(true, Ordering::Release);
        let called = self.call(CALL, || {
            // SAFETY: the plug-in's function with its own controller ref, called on the model thread.
            unsafe { notify(controller) }
        });
        self.in_notify.store(false, Ordering::Release);
        called
    }

    /// Releases one hold; the last one destroys the controller on the model thread.
    pub(crate) fn release(self: &Arc<Self>) {
        if !self.lifetime.remove_holder() {
            return;
        }
        if self.is_model_thread() {
            self.shutdown();
        } else {
            LEAKED_CONTROLLERS.fetch_add(1, Ordering::Relaxed);
            std::mem::forget(Arc::clone(self));
        }
    }

    /// Ends a pending cycle, destroys the leftover objects leaf-first inside one cycle, destroys
    /// the controller and releases the initialization.
    fn shutdown(&self) {
        if self.instance.get().is_some() {
            // One the app forgot: the header allows no other call while it is open.
            self.destroy_open_reader();
            // The plug-in destroys its readers when access to a source is disabled, before the source goes:
            // each of its `destroyAudioReader` calls finds the reader still in the table.
            let enabled: Vec<_> = self
                .tables
                .lock()
                .sources
                .values()
                .filter(|entry| entry.meta.access != crate::controller_state::Access::Disabled)
                .map(|entry| entry.id)
                .collect();
            for id in enabled {
                let _ = crate::model::set_access(self, id, false);
            }
        }
        // No render thread is inside the plug-in's head and tail call from here on, and none calls it again.
        if let Some(shared) = self.head_tail.get() {
            shared.close();
        }
        self.lifetime.close();
        if self.instance.get().is_some() {
            if self.edit_cycle.is_open() {
                self.end_cycle();
            }
            self.destroy_leftovers();
            if let Ok((controller, destroy)) = callback!(
                self,
                "destroy the document controller",
                destroyDocumentController
            ) {
                let _ = self.call("destroy the document controller", || {
                    // SAFETY: the plug-in's function with its own controller ref, called once, after every
                    // object is destroyed and no kept value holds the controller.
                    unsafe { destroy(controller) }
                });
            }
        }
        if let Some(key) = self.key.get() {
            registry::remove(*key);
        }
        // The initialization is released last: `uninitializeARA` runs when this was its last user.
        let init = self.init.lock().take();
        drop(init);
    }

    fn destroy_leftovers(&self) {
        let (regions, modifications, sources, sequences, contexts) = {
            let mut tables = self.tables.lock();
            (
                tables.regions.take_all(),
                tables.modifications.take_all(),
                tables.sources.take_all(),
                tables.sequences.take_all(),
                tables.contexts.take_all(),
            )
        };
        if regions.len() + modifications.len() + sources.len() + sequences.len() + contexts.len()
            == 0
        {
            return;
        }
        const CALL: &str = "destroy leftover objects";
        let Ok((controller, begin)) = callback!(self, CALL, beginEditing) else {
            return;
        };
        let _ = self.call(CALL, || {
            // SAFETY: the plug-in's function with its own controller ref, called on the model thread.
            unsafe { begin(controller) }
        });
        if let Ok((_, destroy)) = callback!(self, CALL, destroyPlaybackRegion) {
            for r in regions {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still had, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyAudioModification) {
            for r in modifications {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still had, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyAudioSource) {
            for r in sources {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still had, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyRegionSequence) {
            for r in sequences {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still had, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyMusicalContext) {
            for r in contexts {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still had, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        self.end_cycle();
    }
}

#[cfg(test)]
#[allow(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "calls into the C test plug-in, one test per process"
)]
mod tests {
    use std::ffi::CStr;

    use tutti_ara_test_plugin::{
        ara_test_factory, ara_test_log_len, ara_test_log_line, ara_test_reset,
        ara_test_uninit_count,
    };

    use super::*;
    use crate::{AssertMode, Companion, Factory, Generation, Roles};

    struct Silent;

    impl crate::AudioAccess for Silent {
        fn open(
            &self,
            _: crate::AudioSourceId,
            _: crate::ReaderFormat,
        ) -> Result<Box<dyn crate::AudioReader>, crate::ReadError> {
            Err(crate::ReadError::new("no audio"))
        }
    }

    /// A controller over the C test plug-in. The plug-in's state is global: nextest runs one test
    /// per process.
    fn controller() -> (Initialized, DocumentController, MainThreadMarker) {
        // SAFETY: the test thread is the model thread of the controller it makes.
        let main = unsafe { MainThreadMarker::new_unchecked() };
        unsafe { ara_test_reset() };
        let factory =
            unsafe { Factory::from_raw(ara_test_factory(), Box::new(()), Companion::Vst3) }
                .unwrap();
        let init = factory
            .initialize(main, Generation::V2_3Final, AssertMode::Count)
            .unwrap();
        let controller = init
            .create_controller(
                main,
                HostServices::builder(Silent).build(),
                &DocumentProperties::new(),
            )
            .unwrap();
        (init, controller, main)
    }

    #[test]
    fn a_panic_in_a_plug_in_call_is_caught_counted_and_leaves_the_controller_usable() {
        let (_init, mut controller, _main) = controller();
        let error = controller
            .state
            .call("test call", || -> () { panic!("the plug-in blew up") })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Panicked);
        assert!(error.reason().contains("test call"), "{error}");
        assert!(error.reason().contains("the plug-in blew up"), "{error}");
        assert_eq!(controller.counts().panics, 1);
        // The binding's own state is intact: a cycle still runs.
        controller.edit().unwrap().finish();
    }

    #[test]
    fn a_panic_in_a_callback_answers_the_fallback_and_is_counted() {
        let (_init, controller, _main) = controller();
        let answer = controller
            .state
            .guarded(7, || -> i32 { panic!("the callback blew up") });
        assert_eq!(answer, 7);
        assert_eq!(controller.counts().panics, 1);
        assert_eq!(controller.state.guarded(7, || 9), 9);
    }

    #[test]
    fn a_panic_caught_inside_a_realtime_scope_does_not_free_its_payload_there() {
        let (_init, controller, _main) = controller();
        let scope = tutti_rt_scope::RealtimeScope::enter();
        let answer = controller
            .state
            .guarded(1, || -> i32 { panic!("on a render thread") });
        drop(scope);
        assert_eq!(answer, 1);
        assert_eq!(controller.counts().panics, 1);
    }

    /// How many times the plug-in logged `destroyDocumentController`.
    fn destroys() -> usize {
        // SAFETY: the log's lines are NUL-terminated and valid for the call.
        (0..unsafe { ara_test_log_len() })
            .filter(|&i| {
                unsafe { CStr::from_ptr(ara_test_log_line(i)) }
                    .to_bytes()
                    .starts_with(b"destroyDocumentController")
            })
            .count()
    }

    /// What the format glue stores in a plug-in it bound: a hold on the controller.
    fn hold(controller: &DocumentController) -> Box<dyn std::any::Any + Send> {
        crate::roles::Bind::new(controller, Companion::Vst3, 1, Roles::all(), Roles::empty())
            .unwrap()
            .value()
    }

    #[test]
    fn close_is_busy_while_a_bound_instance_lives_and_the_last_release_destroys() {
        let (_init, controller, main) = controller();
        let bound = hold(&controller);
        let failed = controller.close(main).unwrap_err();
        assert_eq!(failed.error().kind(), ErrorKind::Busy);
        assert_eq!(destroys(), 0);
        let controller = failed.into_inner();
        drop(controller);
        assert_eq!(destroys(), 0, "the bound instance still holds it");
        drop(bound);
        assert_eq!(destroys(), 1);
    }

    #[test]
    fn the_last_hold_dropped_off_the_model_thread_leaks_the_controller_and_counts_it() {
        let (init, controller, main) = controller();
        let bound = hold(&controller);
        drop(controller);
        assert_eq!(destroys(), 0);
        std::thread::spawn(move || drop(bound)).join().unwrap();
        assert_eq!(destroys(), 0, "never destroyed off the model thread");
        // The leaked controller still holds the initialization, so the plug-in is not uninitialized under it.
        drop(init);
        assert_eq!(unsafe { ara_test_uninit_count() }, 0);
        // A controller made later reads the process-wide count.
        let init = unsafe { Factory::from_raw(ara_test_factory(), Box::new(()), Companion::Vst3) }
            .unwrap()
            .initialize(main, Generation::V2_3Final, AssertMode::Count)
            .unwrap();
        let later = init
            .create_controller(
                main,
                HostServices::builder(Silent).build(),
                &DocumentProperties::new(),
            )
            .unwrap();
        assert_eq!(later.counts().leaked_controllers, 1);
    }
}

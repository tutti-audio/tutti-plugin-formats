//! The document controller: its life, the edit-cycle guard and the bound value.
//!
//! # Lifecycle
//!
//! [`Initialized::create_controller`] makes a [`DocumentController`] on the main thread. It is `!Send`. The
//! model is changed inside an edit cycle, [`DocumentController::edit`], whose guard [`Edit`] holds the
//! controller `&mut`: a model change outside a cycle, a second cycle and a `store` while one is open do not
//! compile.
//!
//! The controller's core is shared. The handle and every [`BoundValue`] (what a format glue stores in the
//! plug-in instance it bound) hold it, so "rendering the plug-in, accessing its state or showing its UI is only
//! valid as long as the ARA document controller it has been bound is still alive". [`close`](DocumentController::close)
//! destroys it when no bound value lives and gives the controller back (with [`ErrorKind::Busy`]) while one
//! does; a drop releases the handle's hold, and the **last** hold released destroys the controller, on the
//! thread it was made on (off it, the controller leaks and is counted).
//!
//! Objects still in the tables at that point are destroyed by the binding, **leaf-first** (regions,
//! modifications, sources, sequences, contexts) inside one edit cycle, before `destroyDocumentController`: the
//! header makes that the host's duty ("The host must delete all objects associated with the document graph
//! before making this call").
//!
//! # Forgotten guards
//!
//! `mem::forget` of an [`Edit`] is safe Rust and leaks: the plug-in stays inside `beginEditing`. The binding
//! records the open cycle, so [`edit`](DocumentController::edit) and
//! [`notify_model_updates`](DocumentController::notify_model_updates) answer [`ErrorKind::Busy`] and the plug-in
//! is never put into an illegal state; [`close`](DocumentController::close) and `Drop` end the pending cycle
//! before they destroy anything.

use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tutti_ara_sys as sys;
use tutti_rt_main_thread::MainThreadMarker;

use crate::counts::{Counts, LEAKED_CONTROLLERS};
use crate::error::{CloseError, CreateError, Error, ErrorKind};
use crate::events::{Events, Notices};
use crate::factory::Initialized;
use crate::host::{self, HostServices};
use crate::properties::DocumentProperties;
use crate::record::{PluginInstance, Record, from_raw, read_versioned};
use crate::registry;

/// Reads a mandatory callback of the plug-in's controller interface: its function and the controller ref.
macro_rules! callback {
    ($record:expr, $call:expr, $field:ident) => {{
        $record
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
    /// `createDocumentControllerWithDocument`: the plug-in's document controller for a new document.
    ///
    /// The [`HostServices`] move into the controller, which keeps them until it is destroyed.
    ///
    /// # Errors
    ///
    /// [`Refused`](ErrorKind::Refused) when the plug-in returns null (the services come back in the
    /// [`CreateError`]); [`Malformed`](ErrorKind::Malformed) for an instance whose `structSize` is below the
    /// first revision or does not cover the generation's calls, or whose controller ref is null or `-1`
    /// (such an instance is leaked: the plug-in may still hold the host instance).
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
        let key = registry::reserve();
        let host_instance = host::host_instance(key, &services, self.generation());
        let record = Arc::new(Record::new(
            self.clone(),
            factory.companion(),
            factory.supported_transformations(),
            main.thread(),
            host_instance,
        ));
        let _ = record.key.set(key);
        registry::publish(key, Arc::clone(&record));
        let host_instance = &raw const *record.host_instance;
        let created = properties.with_raw(CALL, |raw| {
            record.call(CALL, || {
                // SAFETY: the factory's function, valid while the factory is; the host instance is boxed in
                // the record, which the registry keeps alive until the controller is destroyed, and the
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
                Error::new(
                    ErrorKind::Refused,
                    CALL,
                    "the plug-in returned no controller",
                ),
            ));
        }
        match read_instance(instance, self.generation()) {
            Ok(plugin) => {
                let _ = record.instance.set(plugin);
                Ok(DocumentController {
                    record,
                    main,
                    released: false,
                    _not_send: PhantomData,
                })
            }
            Err(error) => {
                // The plug-in holds the host instance, so the record stays where it is.
                std::mem::forget(record);
                Err(fail(services, error))
            }
        }
    }
}

fn read_instance(
    instance: *const sys::ARADocumentControllerInstance,
    _generation: crate::value::Generation,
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

/// The host's side of the plug-in's document controller.
///
/// `!Send`: the controller and its edit cycles live on the thread that made it, ARA's model thread. See [`edit`](Self::edit), [`bound_value`](Self::bound_value) and
/// [`close`](Self::close) for its life.
pub struct DocumentController {
    pub(crate) record: Arc<Record>,
    #[allow(
        dead_code,
        reason = "the proof that the thread is the model thread, and what makes the handle !Send"
    )]
    main: MainThreadMarker,
    released: bool,
    _not_send: PhantomData<*const ()>,
}

impl std::fmt::Debug for DocumentController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentController")
            .field("factory", &self.record.factory)
            .field("generation", &self.record.generation)
            .finish_non_exhaustive()
    }
}

impl DocumentController {
    /// The plug-in's factory (`getFactory`).
    #[must_use]
    pub fn factory(&self) -> &crate::Factory {
        &self.record.factory
    }

    /// The generation the controller speaks.
    #[must_use]
    pub fn generation(&self) -> crate::Generation {
        self.record.generation
    }

    /// `beginEditing`: opens an edit cycle. Dropping the guard ends it (`endEditing`), also during an unwind;
    /// [`Edit::finish`] ends it and calls `notifyModelUpdates` right after. A long `endEditing` is not a hang:
    /// the plug-in applies the cycle's changes in it.
    ///
    /// # Errors
    ///
    /// [`Busy`](ErrorKind::Busy) while the record shows an open cycle (a guard was forgotten),
    /// [`Gone`](ErrorKind::Gone) for a controller that is closing.
    pub fn edit(&mut self) -> Result<Edit<'_>, Error> {
        const CALL: &str = "begin editing";
        let record = &self.record;
        record.ensure_open(CALL)?;
        let (controller, begin) = callback!(record, CALL, beginEditing)?;
        if record.editing.swap(true, Ordering::AcqRel) {
            return Err(Error::new(
                ErrorKind::Busy,
                CALL,
                "an edit cycle is already open: a guard was forgotten",
            ));
        }
        let begun = record.call(CALL, || {
            // SAFETY: the plug-in's function with its own controller ref, called on the model thread.
            unsafe { begin(controller) }
        });
        if let Err(error) = begun {
            record.editing.store(false, Ordering::Release);
            return Err(error);
        }
        Ok(Edit {
            controller: self,
            ended: false,
        })
    }

    /// `notifyModelUpdates`: lets the plug-in tell the host what changed (drained with
    /// [`events`](Self::events) and [`take_notices`](Self::take_notices)). It is the app's periodic duty:
    /// "must be called periodically by the host whenever not editing nor restoring the document".
    ///
    /// # Errors
    ///
    /// [`Busy`](ErrorKind::Busy) while an edit cycle is open.
    pub fn notify_model_updates(&mut self) -> Result<(), Error> {
        const CALL: &str = "notify model updates";
        self.record.ensure_open(CALL)?;
        if self.record.editing() {
            return Err(Error::new(ErrorKind::Busy, CALL, "an edit cycle is open"));
        }
        self.record.notify()
    }

    /// The counts of this controller.
    #[must_use]
    pub fn counts(&self) -> Counts {
        self.record.counters.snapshot()
    }

    /// The levels that changed since the last call.
    pub fn take_notices(&mut self) -> Notices {
        self.record.pending.lock().take_notices()
    }

    /// The events the plug-in sent, oldest first, taken as they are iterated (as
    /// [`Receiver::try_iter`](std::sync::mpsc::Receiver::try_iter) leaves the rest queued).
    pub fn events(&mut self) -> Events<'_> {
        Events {
            record: &self.record,
        }
    }

    /// A hold on the controller for a plug-in instance bound to it: what a format glue stores in the
    /// instance, so the controller outlives it. While one lives [`close`](Self::close) answers `Busy`.
    #[must_use]
    pub fn bound_value(&self) -> BoundValue {
        self.record.holders.fetch_add(1, Ordering::AcqRel);
        BoundValue {
            record: Arc::clone(&self.record),
        }
    }

    /// Destroys the controller (leftover objects first, leaf-first) and releases the initialization.
    ///
    /// The app must stop rendering a bound instance before it closes: the binding cannot gate the format's
    /// `process`.
    ///
    /// # Errors
    ///
    /// The controller back with [`Busy`](ErrorKind::Busy) while a [`BoundValue`] lives.
    pub fn close(mut self, main: MainThreadMarker) -> Result<(), CloseError> {
        let _ = main;
        if self.record.holders.load(Ordering::Acquire) != 1 {
            return Err(CloseError {
                controller: self,
                error: Error::new(
                    ErrorKind::Busy,
                    "close the document controller",
                    "a bound value still holds the controller",
                ),
            });
        }
        self.released = true;
        self.record.release();
        Ok(())
    }
}

impl Drop for DocumentController {
    fn drop(&mut self) {
        if !self.released {
            self.record.release();
        }
    }
}

/// A hold on a controller, for a plug-in instance bound to it. The glue crates store it in the instance
/// (the format crates keep it in a type-erased slot and drop it after the plug-in's own destroy).
///
/// It is `Send`: the format's instance may be dropped anywhere, but the controller is destroyed only on the
/// thread it was made on; a last hold dropped elsewhere leaks the controller and counts it
/// (`leaked_controllers`).
pub struct BoundValue {
    record: Arc<Record>,
}

impl std::fmt::Debug for BoundValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundValue").finish_non_exhaustive()
    }
}

impl Drop for BoundValue {
    fn drop(&mut self) {
        self.record.release();
    }
}

/// An open edit cycle (`beginEditing` .. `endEditing`). The model changes are its methods; see
/// [`DocumentController::edit`].
///
/// The guard holds the controller `&mut`, so nothing else touches it meanwhile; it can be held across
/// frames. `mem::forget` of it leaks (the plug-in stays inside `beginEditing`) and every later cycle answers
/// `Busy`.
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
    /// `endEditing`, then `notifyModelUpdates` right after, as the header asks of a host that reads content
    /// ("within the same undo frame"). Dropping the guard instead ends the cycle only.
    pub fn finish(mut self) {
        self.end();
        // The plug-in gives no refusal; a panic is counted in `counts().panicked`.
        let _ = self.controller.record.notify();
    }

    fn end(&mut self) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        self.controller.record.end_cycle();
    }
}

impl Drop for Edit<'_> {
    fn drop(&mut self) {
        self.end();
    }
}

impl Record {
    pub(crate) fn ensure_open(&self, call: &'static str) -> Result<(), Error> {
        if self.closed.load(Ordering::Acquire) {
            Err(Error::new(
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
        self.editing.store(false, Ordering::Release);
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
        if self.holders.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        if self.is_model_thread() {
            self.shutdown();
        } else {
            LEAKED_CONTROLLERS.fetch_add(1, Ordering::Relaxed);
            std::mem::forget(Arc::clone(self));
        }
    }

    /// Ends a pending cycle, destroys the leftover objects leaf-first inside one cycle, destroys the
    /// controller and releases the initialization.
    fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        if self.instance.get().is_some() {
            if self.editing.load(Ordering::Acquire) {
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
                    // object is destroyed and no bound value holds the controller.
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
            tables.readers = crate::table::Slab::new();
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
                    // SAFETY: the plug-in's function and a ref it gave and the tables still held, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyAudioModification) {
            for r in modifications {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still held, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyAudioSource) {
            for r in sources {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still held, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyRegionSequence) {
            for r in sequences {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still held, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        if let Ok((_, destroy)) = callback!(self, CALL, destroyMusicalContext) {
            for r in contexts {
                let _ = self.call(CALL, || {
                    // SAFETY: the plug-in's function and a ref it gave and the tables still held, destroyed
                    // once, in reverse dependency order, inside the cycle begun above.
                    unsafe { destroy(controller, from_raw(r)) }
                });
            }
        }
        self.end_cycle();
    }
}

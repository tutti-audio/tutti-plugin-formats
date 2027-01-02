//! What a unit tells its host: it is recorded on the thread it comes on, and read on the main
//! thread.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use bitflags::bitflags;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_audio_toolbox::{
    AUAudioUnit, AUParameterAutomationEvent, AUParameterAutomationEventType,
    AUParameterObserverToken, AUParameterTree, kAudioComponentInstanceInvalidationNotification,
};
use objc2_foundation::{
    NSDictionary, NSKeyValueObservingOptions, NSNotification, NSNotificationCenter, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSString,
};
use tutti_rt_lock::Mutex;

use crate::events::ParameterAddress;
use crate::host::Notify;

bitflags! {
    /// What changed in a plugin since the last
    /// [`Plugin::take_notices`](crate::Plugin::take_notices).
    ///
    /// Each flag says what to read again. What the host changed itself may be among them.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_au::Notices;
    ///
    /// let notices = Notices::LATENCY | Notices::TAIL_TIME;
    /// assert!(notices.contains(Notices::LATENCY));
    /// assert!(!notices.contains(Notices::PARAMETERS));
    /// ```
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Notices: u32 {
        /// The parameters are others: list them [again](crate::Plugin::parameters).
        const PARAMETERS = 1 << 0;
        /// Any parameter may have another value: a version 3 unit, or a unit in another process,
        /// took a state or a preset.
        const PARAMETER_VALUES = 1 << 1;
        /// The [latency](crate::Plugin::latency).
        const LATENCY = 1 << 2;
        /// The [tail time](crate::Plugin::tail_time).
        const TAIL_TIME = 1 << 3;
        /// The number of input or output buses.
        const BUSES = 1 << 4;
        /// The [current preset](crate::Plugin::current_preset).
        const CURRENT_PRESET = 1 << 5;
        /// The unit's own process ended: drop the plugin, and instantiate it again.
        ///
        /// The system says it late, when the main thread next calls the unit, and may say it more
        /// than once. While the plugin renders, the processor's
        /// [`Invalidated`](crate::ErrorKind::Invalidated) is first.
        const INVALIDATED = 1 << 6;
        /// The [size of the view](crate::View::size), changed by the unit.
        const VIEW_SIZE = 1 << 7;
    }
}

/// The properties to observe, and what a change of each is.
const OBSERVED: [(&str, Notices); 7] = [
    ("parameterTree", Notices::PARAMETERS),
    ("allParameterValues", Notices::PARAMETER_VALUES),
    ("latency", Notices::LATENCY),
    ("tailTime", Notices::TAIL_TIME),
    ("inputBusses", Notices::BUSES),
    ("outputBusses", Notices::BUSES),
    ("currentPreset", Notices::CURRENT_PRESET),
];

/// The properties to observe on a unit.
///
/// The system never releases a version 2 unit in this process whose `allParameterValues` was
/// observed, also after the observer is removed. Such a unit does not announce the property anyway.
/// One in another process is released all the same. Both were seen on macOS 26, with AUDelay and
/// AUSampler.
fn observed(is_version_2_here: bool) -> impl Iterator<Item = (&'static str, Notices)> {
    OBSERVED
        .into_iter()
        .filter(move |&(_, notice)| !(is_version_2_here && notice == Notices::PARAMETER_VALUES))
}

/// What happened to a parameter in the unit or its window.
///
/// A *gesture* is one movement of a control, from the moment the user takes hold of it until they
/// let go. A host records automation between the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum ParameterEditKind {
    /// It has a new value.
    Value,
    /// The user took hold of its control: changes until the release are one gesture.
    Touch,
    /// The user let go of its control.
    Release,
}

/// A change of a parameter that the unit or its window made, for the host to show and record.
///
/// [`Plugin::take_edits`](crate::Plugin::take_edits) returns them.
///
/// # Examples
///
/// Recording what the user does with a knob:
///
/// ```no_run
/// use tutti_au::{ParameterEditKind, Plugin};
///
/// fn record(plugin: &Plugin<tutti_au::Active>) {
///     for edit in plugin.take_edits() {
///         match edit.kind {
///             ParameterEditKind::Touch => println!("{} grabbed", edit.address),
///             ParameterEditKind::Release => println!("{} let go", edit.address),
///             _ => println!("{} = {}", edit.address, edit.value),
///         }
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParameterEdit {
    /// The parameter.
    pub address: ParameterAddress,
    /// What happened.
    pub kind: ParameterEditKind,
    /// Its value then.
    pub value: f32,
    /// When it happened, in ticks of the system's clock (`mach_absolute_time`), or zero when the
    /// unit did not say.
    pub host_time: u64,
}

/// The record itself, which any thread may write.
pub(crate) struct Record {
    notices: AtomicU32,
    edits: Mutex<Vec<ParameterEdit>>,
    notify: Arc<Notify>,
}

impl Record {
    fn new(notify: Arc<Notify>) -> Self {
        Self {
            notices: AtomicU32::new(0),
            edits: Mutex::new_initialized(Vec::new()),
            notify,
        }
    }

    pub(crate) fn notice(&self, notice: Notices) {
        let before = self.notices.fetch_or(notice.bits(), Ordering::AcqRel);
        if !Notices::from_bits_retain(before).contains(notice) {
            self.wake();
        }
    }

    fn edit(&self, edit: ParameterEdit) {
        let mut edits = self.edits.lock();
        let is_first = edits.is_empty();
        // Of a parameter's values that follow each other only the last matters, so a host that never reads them
        // holds few.
        let last = edits
            .iter_mut()
            .rev()
            .find(|last| last.address == edit.address);
        match last {
            Some(last)
                if (last.kind, edit.kind)
                    == (ParameterEditKind::Value, ParameterEditKind::Value) =>
            {
                *last = edit;
            }
            _ => edits.push(edit),
        }
        drop(edits);
        if is_first {
            self.wake();
        }
    }

    fn take_edits(&self) -> Vec<ParameterEdit> {
        std::mem::take(&mut *self.edits.lock())
    }

    pub(crate) fn wake(&self) {
        self.notify.wake();
    }
}

struct Ivars {
    record: Arc<Record>,
    /// The unit, to tell its notifications from another's. It is only compared.
    unit: *const AUAudioUnit,
}

define_class!(
    // SAFETY: `NSObject` has no rules for subclasses, and `Observer` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "TuttiAuObserver"]
    #[ivars = Ivars]
    struct Observer;

    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(
            &self,
            _key: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary>,
            context: *mut c_void,
        ) {
            // The context is the notice itself, so that this does no more than a render thread may.
            let notice = Notices::from_bits_truncate(context.addr() as u32);
            self.ivars().record.notice(notice);
        }

        #[unsafe(method(invalidated:))]
        fn invalidated(&self, notification: &NSNotification) {
            let object = notification.object();
            if object.is_some_and(|object| ptr::addr_eq(&*object, self.ivars().unit)) {
                self.ivars().record.notice(Notices::INVALIDATED);
            }
        }
    }
);

/// A parameter tree with an observer on it.
struct ObservedTree {
    tree: Retained<AUParameterTree>,
    token: AUParameterObserverToken,
}

impl ObservedTree {
    fn new(tree: Retained<AUParameterTree>, record: &Arc<Record>) -> Self {
        let record = Arc::clone(record);
        let block = RcBlock::new(
            move |count: isize, events: NonNull<AUParameterAutomationEvent>| {
                let count = usize::try_from(count).unwrap_or(0);
                // SAFETY: the system passes `count` events, which live for the call.
                for event in unsafe { std::slice::from_raw_parts(events.as_ptr(), count) } {
                    let kind = match event.eventType {
                        AUParameterAutomationEventType::Touch => ParameterEditKind::Touch,
                        AUParameterAutomationEventType::Release => ParameterEditKind::Release,
                        _ => ParameterEditKind::Value,
                    };
                    record.edit(ParameterEdit {
                        address: ParameterAddress::new(event.address),
                        kind,
                        value: event.value,
                        host_time: event.hostTime,
                    });
                }
            },
        );
        // SAFETY: the block may be called on any thread, as what it holds is `Send` and `Sync`; the tree copies it.
        let token =
            unsafe { tree.tokenByAddingParameterAutomationObserver(RcBlock::as_ptr(&block)) };
        Self { tree, token }
    }
}

impl Drop for ObservedTree {
    fn drop(&mut self) {
        // SAFETY: the token is this tree's. The call waits for a block that runs, and no block waits for this thread.
        unsafe { self.tree.removeParameterObserver(self.token) };
    }
}

/// The observers on one unit, removed when this is dropped.
pub(crate) struct Observation {
    /// Says which properties are observed.
    is_version_2_here: bool,
    record: Arc<Record>,
    /// Before the unit, so that its observer is removed while the unit lives.
    tree: RefCell<Option<ObservedTree>>,
    /// The token of the observer on `tree`, null without one. The parameters set their values with
    /// it.
    token: Rc<Cell<AUParameterObserverToken>>,
    unit: Retained<AUAudioUnit>,
    observer: Retained<Observer>,
}

impl Observation {
    pub(crate) fn new(
        unit: &Retained<AUAudioUnit>,
        is_version_2_here: bool,
        notify: Arc<Notify>,
    ) -> Self {
        let record = Arc::new(Record::new(notify));
        let observer = Observer::alloc().set_ivars(Ivars {
            record: Arc::clone(&record),
            unit: Retained::as_ptr(unit),
        });
        // SAFETY: the superclass's initialiser.
        let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
        // SAFETY: `drop` removes the observer from the unit, and the center forgets it when it is freed; its methods may be called on
        // any thread, as all they use is the record. Every key is a property of the class.
        // The notification's name is a Core Foundation string, which is a Foundation string as it is.
        unsafe {
            let name =
                &*ptr::from_ref(kAudioComponentInstanceInvalidationNotification).cast::<NSString>();
            for (key, notice) in observed(is_version_2_here) {
                unit.addObserver_forKeyPath_options_context(
                    &observer,
                    &NSString::from_str(key),
                    NSKeyValueObservingOptions::empty(),
                    ptr::without_provenance_mut(notice.bits() as usize),
                );
            }
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(invalidated:),
                Some(name),
                None,
            );
        }
        let this = Self {
            is_version_2_here,
            record,
            unit: Retained::clone(unit),
            observer,
            tree: None.into(),
            token: Rc::new(Cell::new(ptr::null_mut())),
        };
        this.follow_tree();
        this
    }

    pub(crate) fn record(&self) -> &Arc<Record> {
        &self.record
    }

    /// The token of the observer on the tree, as it changes with the tree.
    pub(crate) fn token(&self) -> &Rc<Cell<AUParameterObserverToken>> {
        &self.token
    }

    /// Observes the tree the unit has now, when it is another one, and returns it.
    pub(crate) fn follow_tree(&self) -> Option<Retained<AUParameterTree>> {
        // SAFETY: a property read on the main thread.
        let now = unsafe { self.unit.parameterTree() };
        let mut observed = self.tree.borrow_mut();
        let is_same = match (&*observed, &now) {
            (Some(observed), Some(now)) => ptr::eq(&*observed.tree, &**now),
            (None, None) => true,
            _ => false,
        };
        if !is_same {
            *observed = None;
            *observed = now
                .clone()
                .map(|tree| ObservedTree::new(tree, &self.record));
        }
        let token = observed.as_ref().map_or(ptr::null_mut(), |tree| tree.token);
        self.token.set(token);
        now
    }

    pub(crate) fn take_notices(&self) -> Notices {
        self.record.notify.free_payloads();
        let notices = Notices::from_bits_retain(self.record.notices.swap(0, Ordering::AcqRel));
        if notices.contains(Notices::PARAMETERS) {
            self.follow_tree();
        }
        notices
    }

    pub(crate) fn notify_panics(&self) -> u64 {
        self.record.notify.panics()
    }

    pub(crate) fn take_edits(&self) -> Vec<ParameterEdit> {
        self.record.take_edits()
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        // A parameter that outlives this names no observer.
        self.token.set(ptr::null_mut());
        // The notification center lets go of an observer that is freed by itself.
        // SAFETY: each was added once, by `new`.
        unsafe {
            for (key, _) in observed(self.is_version_2_here) {
                self.unit
                    .removeObserver_forKeyPath(&self.observer, &NSString::from_str(key));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::host::InstanceId;

    fn edit(address: u64, kind: ParameterEditKind, value: f32) -> ParameterEdit {
        ParameterEdit {
            address: ParameterAddress::new(address),
            kind,
            value,
            host_time: 0,
        }
    }

    fn record(notify: impl Fn(InstanceId) + Send + Sync + 'static) -> Record {
        Record::new(Arc::new(Notify::new(
            Some(Arc::new(notify)),
            InstanceId::next(),
        )))
    }

    #[test]
    fn a_panic_of_the_apps_wake_ends_there_and_is_counted() {
        let record = record(|_| panic!("the app's wake"));
        record.notice(Notices::LATENCY);
        record.edit(edit(1, ParameterEditKind::Value, 0.1));
        assert_eq!(record.notify.panics(), 2);
        assert_eq!(record.take_edits().len(), 1);
    }

    #[test]
    fn a_parameters_values_in_a_row_are_one_edit_and_one_wake() {
        use ParameterEditKind::{Touch, Value};
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let record = record(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        for (address, kind, value) in [
            (1, Value, 0.1),
            (1, Value, 0.2),
            (2, Value, 0.3),
            (1, Value, 0.25),
            (1, Touch, 0.4),
            (1, Value, 0.5),
        ] {
            record.edit(edit(address, kind, value));
        }
        assert_eq!(
            record.take_edits(),
            [
                edit(1, Value, 0.25),
                edit(2, Value, 0.3),
                edit(1, Touch, 0.4),
                edit(1, Value, 0.5),
            ]
        );
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        record.edit(edit(1, Value, 0.6));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
    }
}

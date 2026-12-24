use std::any::Any;
use std::cell::OnceCell;
use std::ops::Deref;
use std::rc::Rc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2_audio_toolbox::AUAudioUnit;

use crate::main_object::release_after;
use crate::v2::V2;

/// How long a version 2 unit is kept after its last use.
///
/// The system passes the unit's parameter events to its bridge from a thread of its own, a few milliseconds after
/// they were sent, and crashes when the bridge is being freed then: at every second release or so when an event was
/// sent just before, and never in some 1700 when 10 ms or more had passed (macOS 26.6). A unit may send one at any
/// time, and nothing says when the last one has arrived. This leaves room for a busy machine.
const LAST_EVENTS: Duration = Duration::from_millis(250);

/// A unit, shared by the plugin and what may outlive it (a parameter, a view), with the app's value for
/// [`Plugin::keep_until_destroyed`](crate::Plugin::keep_until_destroyed).
///
/// A struct that has one declares it last: what else it has may use the unit too.
#[derive(Clone)]
pub(crate) struct SharedUnit(Rc<Shared>);

struct Shared {
    unit: Retained<AUAudioUnit>,
    kept: OnceCell<Box<dyn Any + Send>>,
}

impl SharedUnit {
    pub(crate) fn new(unit: Retained<AUAudioUnit>) -> Self {
        Self(Rc::new(Shared {
            unit,
            kept: OnceCell::new(),
        }))
    }

    /// Keeps `value` as long as anything uses the unit; gives it back when there is one already.
    pub(crate) fn keep(&self, value: Box<dyn Any + Send>) -> Result<(), Box<dyn Any + Send>> {
        self.0.kept.set(value)
    }
}

impl Deref for SharedUnit {
    type Target = Retained<AUAudioUnit>;

    fn deref(&self) -> &Self::Target {
        &self.0.unit
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if V2::new(&self.unit).is_some() {
            release_after(LAST_EVENTS, Retained::clone(&self.unit));
        }
    }
}

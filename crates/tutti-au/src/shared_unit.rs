use std::any::Any;
use std::cell::OnceCell;
use std::ops::Deref;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_audio_toolbox::AUAudioUnit;

/// A unit, shared by the plugin and what may outlive it (a parameter, a view), with the app's value for
/// [`Plugin::keep_until_destroyed`](crate::Plugin::keep_until_destroyed).
///
/// A struct that has one declares it last: what else it has may keep the unit alive too.
#[derive(Clone)]
pub(crate) struct SharedUnit(Rc<Shared>);

struct Shared {
    unit: Retained<AUAudioUnit>,
    /// After the unit: it is dropped once the unit is released.
    kept: OnceCell<Box<dyn Any + Send>>,
}

impl SharedUnit {
    pub(crate) fn new(unit: Retained<AUAudioUnit>) -> Self {
        Self(Rc::new(Shared {
            unit,
            kept: OnceCell::new(),
        }))
    }

    /// Keeps `value` until the unit is released; gives it back when there is one already.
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

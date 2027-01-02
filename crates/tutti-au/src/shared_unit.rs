use std::any::Any;
use std::cell::OnceCell;
use std::ops::Deref;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_audio_toolbox::AUAudioUnit;

use crate::main_object::release_later;

/// A unit, shared by the plugin and what may outlive it (a parameter, a view), with the app's value
/// for [`Plugin::keep_until_destroyed`](crate::Plugin::keep_until_destroyed).
///
/// A struct that has one declares it last: what else it has may use the unit too.
#[derive(Clone)]
pub(crate) struct SharedUnit(Rc<Shared>);

struct Shared {
    unit: Retained<AUAudioUnit>,
    is_version_2: bool,
    kept: OnceCell<Box<dyn Any + Send>>,
}

impl SharedUnit {
    pub(crate) fn new(unit: Retained<AUAudioUnit>, is_version_2: bool) -> Self {
        Self(Rc::new(Shared {
            unit,
            is_version_2,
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
        if self.is_version_2 {
            release_later(Retained::clone(&self.unit));
        }
    }
}

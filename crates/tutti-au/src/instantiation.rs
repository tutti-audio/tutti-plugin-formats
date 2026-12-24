use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_audio_toolbox::{AUAudioUnit, AudioComponentInstantiationOptions};
use objc2_foundation::NSError;
use tutti_rt_lock::Mutex;

use crate::component::Component;
use crate::error::{Error, ErrorKind};
use crate::host::{Host, InstanceId};
use crate::plugin::{Inactive, Plugin};

const INSTANTIATE: &str = "instantiate the unit";

/// A unit on its way from the thread the system made it on to the main thread.
struct Unit(Retained<AUAudioUnit>);

// SAFETY: the system hands a finished unit over on a thread of its own, for the host to use on its main thread.
// Only the reference moves here; the unit is first called by the `Plugin` on the main thread.
unsafe impl Send for Unit {}

type Slot = Mutex<Option<Result<Unit, Error>>>;

/// A plugin that is being made: the answer to [`Component::instantiate`].
///
/// The system makes a unit in its own time, and a version 3 unit needs the main thread's run loop to turn
/// meanwhile. So nothing here waits: ask [`try_take`](Self::try_take) again when the host's
/// [`with_notify`](Host::with_notify) call wakes the main thread. Dropping it gives the plugin up.
pub struct Instantiation {
    id: InstanceId,
    component: Component,
    slot: Arc<Slot>,
    /// It belongs to the main thread, as the plugin does.
    _main: PhantomData<*const ()>,
}

impl Component {
    /// Starts making a plugin of this unit, in the process the system chooses: a version 2 unit in this one, a
    /// version 3 unit in its extension's own.
    ///
    /// ```no_run
    /// use tutti_au::{Component, Host};
    /// # fn turn_the_run_loop() {}
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = tutti_au::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// let component = Component::all().next().ok_or("no units")?;
    /// let mut instantiation = component.instantiate(&Host::new(main));
    /// let plugin = loop {
    ///     match instantiation.try_take() {
    ///         Some(plugin) => break plugin?,
    ///         None => turn_the_run_loop(),
    ///     }
    /// };
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn instantiate(&self, host: &Host) -> Instantiation {
        let id = InstanceId::next();
        let slot: Arc<Slot> = Arc::new(Mutex::new_initialized(None));
        let completion = RcBlock::new({
            let slot = Arc::clone(&slot);
            let notify = host.notify.clone();
            move |unit: *mut AUAudioUnit, error: *mut NSError| {
                // SAFETY: the system passes a unit or null; it lives for the call and is retained here.
                let unit = unsafe { Retained::retain(unit) };
                // SAFETY: the system passes an error or null, which lives for the call.
                let error = unsafe { error.as_ref() };
                *slot.lock() = Some(match (unit, error) {
                    (Some(unit), _) => Ok(Unit(unit)),
                    (None, Some(error)) => Err(Error::from_ns_error(INSTANTIATE, error)),
                    (None, None) => Err(Error::new(
                        ErrorKind::Malformed,
                        "instantiate the unit: the system gave neither a unit nor an error",
                    )),
                });
                if let Some(notify) = &notify {
                    notify(id);
                }
            }
        });
        // SAFETY: a description from the registry; the block may be called on any thread, as what it holds is
        // `Send`, and the system copies it.
        unsafe {
            AUAudioUnit::instantiateWithComponentDescription_options_completionHandler(
                self.description(),
                AudioComponentInstantiationOptions(0),
                &completion,
            );
        }
        Instantiation {
            id,
            component: *self,
            slot,
            _main: PhantomData,
        }
    }
}

impl Instantiation {
    /// The number the plugin will have.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.id
    }

    /// The plugin, or why there is none; `None` while the system has not answered, and after the answer was
    /// taken.
    ///
    /// # Errors
    ///
    /// The inner error: [`ErrorKind::Refused`] with the system's status when the unit could not be made,
    /// [`ErrorKind::Malformed`] when the system gave no reason.
    pub fn try_take(&mut self) -> Option<Result<Plugin<Inactive>, Error>> {
        let answer = self.slot.lock().take()?;
        Some(answer.map(|unit| Plugin::new(unit.0, self.id, self.component)))
    }
}

impl fmt::Debug for Instantiation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Instantiation")
            .field("id", &self.id)
            .field("component", &self.component)
            .finish_non_exhaustive()
    }
}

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
use crate::host::{Host, InstanceId, Notify};
use crate::main_object::MainObject;
use crate::plugin::{Inactive, Plugin};

const INSTANTIATE: &str = "instantiate the unit";

/// Which process the system is asked to run a unit in, for [`Component::instantiate_in`].
///
/// It is a request, which the system may not follow. [`Plugin::is_loaded_in_process`] tells what it
/// did.
///
/// # Examples
///
/// The system's own choice is the default:
///
/// ```
/// use tutti_au::AudioUnitProcess;
///
/// assert_eq!(AudioUnitProcess::default(), AudioUnitProcess::SystemDefault);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum AudioUnitProcess {
    /// The system chooses: usually this process for a version 2 unit, and its extension's for a
    /// version 3 unit.
    #[default]
    SystemDefault,
    /// Asks for a process other than this one (`kAudioComponentInstantiation_LoadOutOfProcess`).
    Separate,
}

impl AudioUnitProcess {
    fn instantiation_options(self) -> AudioComponentInstantiationOptions {
        match self {
            Self::SystemDefault => AudioComponentInstantiationOptions(0),
            Self::Separate => AudioComponentInstantiationOptions::LoadOutOfProcess,
        }
    }
}

type Slot = Mutex<Option<Result<MainObject<AUAudioUnit>, Error>>>;

/// A plugin that is still being made, returned by [`Component::instantiate`].
///
/// The system makes a unit in its own time, and a version 3 unit needs the main thread's run loop
/// to turn meanwhile. So nothing here waits: ask [`try_take`](Self::try_take) again when the host's
/// [`with_notify`](Host::with_notify) call wakes the main thread. Dropping it gives the plugin up.
///
/// See [`Component::instantiate`] for an example.
pub struct Instantiation {
    id: InstanceId,
    component: Component,
    slot: Arc<Slot>,
    notify: Arc<Notify>,
    /// It belongs to the main thread, as the plugin does.
    _main: PhantomData<*const ()>,
}

impl Component {
    /// Starts making a plugin of this unit and returns at once.
    ///
    /// The system chooses the process. To ask for one, use
    /// [`instantiate_in`](Self::instantiate_in).
    ///
    /// # Examples
    ///
    /// `turn_the_run_loop` stands for your app's event loop:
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
        self.instantiate_in(host, AudioUnitProcess::SystemDefault)
    }

    /// Starts making a plugin of this unit in the process asked for, and returns at once.
    ///
    /// Ask for [`Separate`](AudioUnitProcess::Separate) to keep a unit's sound code out of your
    /// program. The system may not do as asked, so look at [`Plugin::is_loaded_in_process`] once
    /// the plugin is there, and drop it if that is not acceptable.
    ///
    /// A separate plugin is used as any other, with the differences noted on
    /// [`set_full_state_for_document`](Plugin::set_full_state_for_document),
    /// [`set_current_preset`](Plugin::set_current_preset), [`take_edits`](Plugin::take_edits) and
    /// [`v2_property`](Plugin::v2_property).
    ///
    /// # The largest block of a separate unit
    ///
    /// A unit in another process may refuse to [activate](Plugin::activate) with a short largest
    /// block. On macOS 26, Apple's delay refused 32 frames at 96 kHz. Apple's low-pass refused 16
    /// frames at 44.1 kHz, 16 and 32 at 96 kHz, and 64 at 192 kHz. Both took 32 at 44.1 kHz and 64
    /// at 96 kHz, and the low-pass took 128 at 192 kHz. Apple states no such limit, and where
    /// exactly it lies is not known.
    ///
    /// Activate with a larger largest block, such as 512 frames. The processor then renders shorter
    /// blocks too.
    ///
    /// # Platform-specific behavior
    ///
    /// This calls `AUAudioUnit`'s `instantiateWithComponentDescription:options:completionHandler:`.
    /// Apple calls the option a request, which may fail and fall back to the default.
    ///
    /// # Examples
    ///
    /// Refusing a unit that came into this process all the same. `turn_the_run_loop` stands for
    /// your app's event loop:
    ///
    /// ```no_run
    /// use tutti_au::{AudioUnitProcess, Component, Host};
    /// # fn turn_the_run_loop() {}
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = tutti_au::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// let component = Component::all().next().ok_or("no units")?;
    /// let host = Host::new(main);
    /// let mut instantiation = component.instantiate_in(&host, AudioUnitProcess::Separate);
    /// let plugin = loop {
    ///     match instantiation.try_take() {
    ///         Some(plugin) => break plugin?,
    ///         None => turn_the_run_loop(),
    ///     }
    /// };
    /// if plugin.is_loaded_in_process() {
    ///     return Err("the unit would run in this program".into());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn instantiate_in(&self, host: &Host, process: AudioUnitProcess) -> Instantiation {
        let id = InstanceId::next();
        let slot: Arc<Slot> = Arc::new(Mutex::new_initialized(None));
        let notify = Arc::new(Notify::new(host.notify.clone(), id));
        let completion = RcBlock::new({
            let slot = Arc::clone(&slot);
            let notify = Arc::clone(&notify);
            move |unit: *mut AUAudioUnit, error: *mut NSError| {
                // SAFETY: the system passes a unit or null; it lives for the call and is retained here.
                let unit = unsafe { Retained::retain(unit) };
                // SAFETY: the system passes an error or null, which lives for the call.
                let error = unsafe { error.as_ref() };
                *slot.lock() = Some(match (unit, error) {
                    (Some(unit), _) => Ok(MainObject::unit(unit)),
                    (None, Some(error)) => Err(Error::from_ns_error(INSTANTIATE, error)),
                    (None, None) => Err(Error::new(
                        ErrorKind::Malformed,
                        "instantiate the unit: the system gave neither a unit nor an error",
                    )),
                });
                notify.wake();
            }
        });
        // SAFETY: a description from the registry; the block may be called on any thread, as what it holds is
        // `Send`, and the system copies it.
        unsafe {
            AUAudioUnit::instantiateWithComponentDescription_options_completionHandler(
                self.description(),
                process.instantiation_options(),
                &completion,
            );
        }
        Instantiation {
            id,
            component: *self,
            slot,
            notify,
            _main: PhantomData,
        }
    }
}

impl Instantiation {
    /// Returns the number the plugin will have.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.id
    }

    /// Returns the plugin once the system has made it, or why there is none.
    ///
    /// Returns `None` while the system has not answered, and after the answer was taken.
    ///
    /// # Errors
    ///
    /// The inner `Result` is an error of kind:
    ///
    /// - [`ErrorKind::Refused`] with the system's status, when the unit could not be made.
    /// - [`ErrorKind::Malformed`], when the system gave no reason.
    ///
    /// See [`Component::instantiate`] for an example.
    pub fn try_take(&mut self) -> Option<Result<Plugin<Inactive>, Error>> {
        let answer = self.slot.lock().take()?;
        Some(answer.map(|unit| {
            Plugin::new(
                unit.into_inner(),
                self.id,
                self.component,
                Arc::clone(&self.notify),
            )
        }))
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

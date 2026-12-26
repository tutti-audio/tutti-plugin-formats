use std::fmt;
use std::marker::PhantomData;

use bitflags::bitflags;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{IAutomationState, IAutomationStateTrait};

use crate::error::{Call, Error};
use crate::plugin::{Main, Parts};
use crate::tresult::only_ok;

bitflags! {
    /// What the host is doing with automation: playing it back, recording it, both or neither
    /// (`IAutomationState::AutomationStates`).
    ///
    /// Empty is `kNoAutomation`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::AutomationState;
    ///
    /// // "Touch" or "latch" modes of a mixer: playing back and recording.
    /// let both = AutomationState::READ | AutomationState::WRITE;
    /// assert!(both.contains(AutomationState::READ));
    /// assert!(AutomationState::empty().is_empty());
    /// ```
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct AutomationState: u8 {
        /// The host plays automation back (`kReadState`).
        const READ = 1;
        /// The host records automation (`kWriteState`).
        const WRITE = 1 << 1;
    }
}

/// A way to tell the plugin that automation plays or records, so its window can show it.
///
/// Some plugins light up their knobs while automation is read or written. Ask with
/// [`Plugin::automation_state`](crate::Plugin::automation_state), which returns `None` for a plugin
/// that does not care.
///
/// # Examples
///
/// ```
/// use tutti_vst3::AutomationState;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::AUTOMATION_STATE);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let mut automation = plugin.automation_state().ok_or("not listening")?;
/// automation.set(AutomationState::READ)?;
/// # Ok(())
/// # }
/// ```
///
/// # Specification
///
/// `IAutomationState` (`ivstautomationstate.h`), `[UI-thread & Connected]`.
/// The view is `!Send`. Every state of the plugin offers it.
pub struct PluginAutomationState<'a, C> {
    controller: ComPtr<IAutomationState>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginAutomationState<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginAutomationState")
            .field("interface", &self.controller.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginAutomationState<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?.cast::<IAutomationState>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Tells the plugin the automation state (`setAutomationState`).
    ///
    /// # Errors
    ///
    /// "set the automation state": the kind the plugin's `tresult` names when it does not answer
    /// `kResultOk` ([`ErrorKind::Refused`](crate::ErrorKind::Refused) for `kResultFalse`).
    ///
    /// See [`PluginAutomationState`] for an example.
    pub fn set(&mut self, state: AutomationState) -> Result<(), Error> {
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { self.controller.setAutomationState(i32::from(state.bits())) };
        only_ok(
            Call::AutomationState,
            r,
            "the plugin refused the automation state",
        )
    }
}

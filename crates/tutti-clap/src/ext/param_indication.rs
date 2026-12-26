use std::ffi::CString;
use std::marker::PhantomData;
use std::ptr;

use clap_sys::ext::param_indication::{
    CLAP_EXT_PARAM_INDICATION, CLAP_EXT_PARAM_INDICATION_COMPAT,
    CLAP_PARAM_INDICATION_AUTOMATION_NONE, CLAP_PARAM_INDICATION_AUTOMATION_OVERRIDING,
    CLAP_PARAM_INDICATION_AUTOMATION_PLAYING, CLAP_PARAM_INDICATION_AUTOMATION_PRESENT,
    CLAP_PARAM_INDICATION_AUTOMATION_RECORDING, clap_plugin_param_indication,
};
use tutti_param::ParamId;

use rgb::RGBA8;

use crate::color;
use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// Whether the host is playing or recording automation of a parameter.
///
/// *Automation* is a parameter change the host recorded and plays back. These are CLAP's
/// `CLAP_PARAM_INDICATION_AUTOMATION_*`.
///
/// # Examples
///
/// ```
/// use tutti_clap::AutomationState;
///
/// assert_eq!(u32::from(AutomationState::Recording), 3);
/// assert_eq!(AutomationState::try_from(4), Ok(AutomationState::Overriding));
/// assert_eq!(AutomationState::try_from(5).map_err(|e| e.value()), Err(5));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AutomationState {
    /// The host has no automation for the parameter.
    None,
    /// The host has an automation for the parameter, but is not playing it.
    Present,
    /// The host is playing an automation for the parameter.
    Playing,
    /// The host is recording an automation on the parameter.
    Recording,
    /// The host should play an automation, but the user is adjusting the parameter and overrides
    /// it.
    Overriding,
}

impl From<AutomationState> for u32 {
    fn from(state: AutomationState) -> u32 {
        match state {
            AutomationState::None => CLAP_PARAM_INDICATION_AUTOMATION_NONE,
            AutomationState::Present => CLAP_PARAM_INDICATION_AUTOMATION_PRESENT,
            AutomationState::Playing => CLAP_PARAM_INDICATION_AUTOMATION_PLAYING,
            AutomationState::Recording => CLAP_PARAM_INDICATION_AUTOMATION_RECORDING,
            AutomationState::Overriding => CLAP_PARAM_INDICATION_AUTOMATION_OVERRIDING,
        }
    }
}

impl TryFrom<u32> for AutomationState {
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_PARAM_INDICATION_AUTOMATION_NONE => Ok(Self::None),
            CLAP_PARAM_INDICATION_AUTOMATION_PRESENT => Ok(Self::Present),
            CLAP_PARAM_INDICATION_AUTOMATION_PLAYING => Ok(Self::Playing),
            CLAP_PARAM_INDICATION_AUTOMATION_RECORDING => Ok(Self::Recording),
            CLAP_PARAM_INDICATION_AUTOMATION_OVERRIDING => Ok(Self::Overriding),
            other => Err(UnknownValue::new("automation state", other)),
        }
    }
}

/// The marks a plugin draws on a knob to show that a controller or automation drives it.
///
/// The user sees them in the plugin's window: a colour on the knob, the name of the hardware
/// control mapped to it, or a sign that automation is playing. Ask for this with
/// [`Plugin::param_indication`](crate::Plugin::param_indication), which answers `None` when the
/// plugin draws no marks. Both calls are `[main-thread]`.
///
/// The marks are not saved in the plugin's state and are off by default (param-indication.h).
///
/// # Examples
///
/// Showing that knob "M1" of a controller drives parameter 7, and that automation plays it:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::AutomationState;
/// use tutti_clap::tutti_param::ParamId;
///
/// let marks = plugin.param_indication().ok_or("no marks")?;
/// let gain = ParamId::new(7);
/// marks.set_mapping(gain, true, None, Some("M1"), Some("Macro knob 1"))?;
/// marks.set_automation(gain, AutomationState::Playing, None)?;
/// // A label is a C string, so it cannot hold a NUL.
/// assert!(marks.set_mapping(gain, true, None, Some("M\0"), None).is_err());
/// # Ok(())
/// # }
/// ```
///
/// The same ABI answers to the stable id and to its `_COMPAT` id.
///
/// Marking a parameter as mapped and recording:
///
/// ```no_run
/// use tutti_clap::AutomationState;
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::rgb::RGBA8;
/// use tutti_clap::tutti_param::ParamId;
///
/// fn indicate(plugin: &mut Plugin<Inactive>, id: ParamId) -> Result<(), tutti_clap::Error> {
///     let Some(indication) = plugin.param_indication() else { return Ok(()) };
///     let red = RGBA8 { r: 255, g: 0, b: 0, a: 255 };
///     indication.set_mapping(id, true, Some(red), Some("CC 7"), Some("Mapped to the volume knob"))?;
///     indication.set_automation(id, AutomationState::Recording, Some(red))
/// }
/// ```
///
/// # Using it
///
/// Call [`set_mapping`](Self::set_mapping) when the user maps or unmaps a controller to a
/// parameter, and [`set_automation`](Self::set_automation) when the automation state of a parameter
/// changes. The plugin does not answer either. The view exists on an [`Inactive`](crate::Inactive)
/// or an [`Active`](crate::Active) plugin. The extension flows from the host to the plugin, so it
/// has no [`HostExtensions`](crate::HostExtensions) flag and no notice to act on.
#[derive(Debug)]
pub struct PluginParamIndication<'a, C> {
    view: View<'a, clap_plugin_param_indication>,
    _context: PhantomData<C>,
}

fn optional_text(
    call: &'static str,
    text: Option<&str>,
    what: &'static str,
) -> Result<Option<CString>, Error> {
    text.map(|t| {
        CString::new(t).map_err(|e| Error::with_source(ErrorKind::InvalidInput, call, what, e))
    })
    .transpose()
}

impl<C: Main> PluginParamIndication<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[CLAP_EXT_PARAM_INDICATION, CLAP_EXT_PARAM_INDICATION_COMPAT],
            )?,
            _context: PhantomData,
        })
    }

    /// Sets or clears the mark for a parameter a hardware control is mapped to (`[main-thread]`).
    ///
    /// `has_mapping` says whether the parameter has a mapping. `color` highlights the control,
    /// `label` is a small text on the knob naming the hardware controller, and `description` is a
    /// tooltip that describes the mapping.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidInput`], without calling the plugin, if `label` or `description`
    /// holds a NUL, and [`ErrorKind::Malformed`] if the plugin has no `set_mapping`.
    ///
    /// # Examples
    ///
    /// See [`PluginParamIndication`] for an example.
    pub fn set_mapping(
        &self,
        id: ParamId,
        has_mapping: bool,
        color: Option<RGBA8>,
        label: Option<&str>,
        description: Option<&str>,
    ) -> Result<(), Error> {
        let label = optional_text("set a parameter mapping", label, "the label holds a NUL")?;
        let description = optional_text(
            "set a parameter mapping",
            description,
            "the description holds a NUL",
        )?;
        let Some(set) = self.view.ext().set_mapping else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "set a parameter mapping",
                "the plugin has no set_mapping",
            ));
        };
        let color = color.map(color::to_c);
        // SAFETY: the plugin's own function, on the main thread; the colour and the strings, when given,
        // outlive the call.
        unsafe {
            set(
                self.view.plugin(),
                id.get(),
                has_mapping,
                color.as_ref().map_or(ptr::null(), ptr::from_ref),
                label.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                description.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            );
        }
        Ok(())
    }

    /// Sets or clears the automation mark of a parameter, shown in `color` (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Malformed`] if the plugin has no `set_automation`.
    ///
    /// # Examples
    ///
    /// See [`PluginParamIndication`] for an example.
    pub fn set_automation(
        &self,
        id: ParamId,
        state: AutomationState,
        color: Option<RGBA8>,
    ) -> Result<(), Error> {
        let Some(set) = self.view.ext().set_automation else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "set a parameter automation",
                "the plugin has no set_automation",
            ));
        };
        let color = color.map(color::to_c);
        // SAFETY: the plugin's own function, on the main thread; the colour, when given, outlives the call.
        unsafe {
            set(
                self.view.plugin(),
                id.get(),
                state.into(),
                color.as_ref().map_or(ptr::null(), ptr::from_ref),
            );
        }
        Ok(())
    }
}

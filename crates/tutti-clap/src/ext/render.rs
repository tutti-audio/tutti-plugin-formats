use std::fmt;
use std::marker::PhantomData;

use clap_sys::ext::render::{
    CLAP_EXT_RENDER, CLAP_RENDER_OFFLINE, CLAP_RENDER_REALTIME, clap_plugin_render,
};

use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Main, PluginPtr};

/// How a plugin is rendered (`clap_plugin_render_mode`).
///
/// # Examples
///
/// ```
/// use tutti_clap::RenderMode;
///
/// assert_eq!(i32::from(RenderMode::Offline), 1);
/// assert_eq!(RenderMode::try_from(0), Ok(RenderMode::Realtime));
/// assert_eq!(RenderMode::try_from(2).map_err(|e| e.value()), Err(2));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RenderMode {
    /// The default: processing under realtime pressure.
    Realtime,
    /// Processing without realtime pressure: the plugin may use costlier algorithms.
    Offline,
}

impl fmt::Display for RenderMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Realtime => "realtime",
            Self::Offline => "offline",
        })
    }
}

impl From<RenderMode> for i32 {
    fn from(mode: RenderMode) -> i32 {
        match mode {
            RenderMode::Realtime => CLAP_RENDER_REALTIME,
            RenderMode::Offline => CLAP_RENDER_OFFLINE,
        }
    }
}

impl TryFrom<i32> for RenderMode {
    type Error = UnknownValue;

    fn try_from(raw: i32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_RENDER_REALTIME => Ok(Self::Realtime),
            CLAP_RENDER_OFFLINE => Ok(Self::Offline),
            other => Err(UnknownValue::new("render mode", other)),
        }
    }
}

/// The plugin's render hook (`clap_plugin_render`): [`has_hard_realtime_requirement`](Self::has_hard_realtime_requirement)
/// and [`set`](Self::set), both `[main-thread]`.
#[derive(Debug)]
pub struct PluginRender<'a, C> {
    view: View<'a, clap_plugin_render>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<'a, C: Main> PluginRender<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_RENDER])?,
            host_state,
            _context: PhantomData,
        })
    }

    /// Whether the plugin has a hard requirement to process in real time (`[main-thread]`), as a plugin that
    /// proxies a hardware device does; `false` when the plugin has no such function.
    #[must_use]
    pub fn has_hard_realtime_requirement(&self) -> bool {
        self.view
            .ext()
            .has_hard_realtime_requirement
            .is_some_and(|has| {
                // SAFETY: the plugin's own function, on the main thread.
                unsafe { has(self.view.plugin()) }
            })
    }

    /// Sets the render mode (`[main-thread]`); the plugin keeps it until the next call.
    ///
    /// While it renders offline, its audio-thread calls run in no [`RealtimeScope`](tutti_rt_scope::RealtimeScope): it may
    /// block there.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the mode could not be applied; [`ErrorKind::Malformed`] when the plugin has
    /// no `set`.
    pub fn set(&self, mode: RenderMode) -> Result<(), Error> {
        let set = self.view.ext().set.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "set the render mode",
                "the plugin has no set",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread.
        if unsafe { set(self.view.plugin(), mode.into()) } {
            self.host_state
                .threads
                .set_offline(mode == RenderMode::Offline);
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::Refused,
                "set the render mode",
                "the plugin could not apply the render mode",
            ))
        }
    }
}

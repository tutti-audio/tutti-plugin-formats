//! `render.h`: whether a plugin has realtime pressure.
//!
//! A plugin may use a costlier algorithm when it is not rendering in real time: a bounce to disk, say. The
//! host tells it which mode it is in with [`RenderMode`], and asks whether the plugin must run in real time
//! whatever the host does (a plugin that proxies a hardware device cannot be rendered faster than the device
//! runs). The extension is the host's to call; it has no [`HostExtensions`](crate::host::HostExtensions)
//! flag and raises no notice.
//!
//! # Using it
//!
//! 1. [`Plugin::render`](crate::plugin::Plugin::render) gives the view on an
//!    [`Inactive`](crate::plugin::Inactive) or an [`Active`](crate::plugin::Active) plugin
//!    (`[main-thread]`), `None` when the plugin has no render hook. The audio thread has no view.
//! 2. [`has_hard_realtime_requirement`](PluginRender::has_hard_realtime_requirement) says whether an offline
//!    render is allowed at all.
//! 3. [`set`](PluginRender::set) with [`RenderMode::Offline`] before an offline render and
//!    [`RenderMode::Realtime`] after it. The default is realtime.
//!
//! # Errors
//!
//! [`ErrorKind::Refused`] is the plugin declining the mode (a plugin with a hard realtime requirement
//! refuses [`RenderMode::Offline`]); [`ErrorKind::Malformed`] is a plugin with the extension and no `set`.
//!
//! # Examples
//!
//! Switch a plugin to offline rendering when it allows it:
//!
//! ```no_run
//! use tutti_clap::ext::render::RenderMode;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! fn go_offline(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_clap::Error> {
//!     let Some(render) = plugin.render() else { return Ok(true) };
//!     if render.has_hard_realtime_requirement() {
//!         return Ok(false);
//!     }
//!     render.set(RenderMode::Offline)?;
//!     Ok(true)
//! }
//! ```
//!
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed

use std::fmt;
use std::marker::PhantomData;

use clap_sys::ext::render::{
    CLAP_EXT_RENDER, CLAP_RENDER_OFFLINE, CLAP_RENDER_REALTIME, clap_plugin_render,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// How a plugin is rendered (`clap_plugin_render_mode`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::render::RenderMode;
///
/// assert_eq!(i32::from(RenderMode::Offline), 1);
/// assert_eq!(RenderMode::try_from(0), Ok(RenderMode::Realtime));
/// assert_eq!(RenderMode::try_from(2), Err(2));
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
    type Error = i32;

    fn try_from(raw: i32) -> Result<Self, i32> {
        match raw {
            CLAP_RENDER_REALTIME => Ok(Self::Realtime),
            CLAP_RENDER_OFFLINE => Ok(Self::Offline),
            other => Err(other),
        }
    }
}

/// The plugin's render hook (`clap_plugin_render`): [`has_hard_realtime_requirement`](Self::has_hard_realtime_requirement)
/// and [`set`](Self::set), both `[main-thread]`.
#[derive(Debug)]
pub struct PluginRender<'a, C> {
    view: View<'a, clap_plugin_render>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginRender<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_RENDER])?,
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
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the mode could not be applied; [`ErrorKind::Malformed`] when the plugin has
    /// no `set`.
    pub fn set(&self, mode: RenderMode) -> Result<(), Error> {
        let set = self.view.ext().set.ok_or_else(|| {
            Error::new(
                Operation::RenderSet,
                ErrorKind::Malformed,
                "the plugin has no set",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread.
        if unsafe { set(self.view.plugin(), mode.into()) } {
            Ok(())
        } else {
            Err(Error::new(
                Operation::RenderSet,
                ErrorKind::Refused,
                "the plugin could not apply the render mode",
            ))
        }
    }
}

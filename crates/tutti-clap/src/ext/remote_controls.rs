//! `remote-controls.h`: pages of eight parameters for a hardware controller.

use std::marker::PhantomData;

use clap_sys::ext::remote_controls::{
    CLAP_EXT_REMOTE_CONTROLS, CLAP_EXT_REMOTE_CONTROLS_COMPAT, CLAP_REMOTE_CONTROLS_COUNT,
    clap_plugin_remote_controls, clap_remote_controls_page,
};
use clap_sys::id::CLAP_INVALID_ID;
use tutti_units::ParamId;

use crate::ext::{View, field};
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};
use crate::string_sizes::NAME_SIZE;

/// How many controls a page has (`CLAP_REMOTE_CONTROLS_COUNT`).
pub const CONTROLS_PER_PAGE: usize = CLAP_REMOTE_CONTROLS_COUNT;

/// One page of remote controls (`clap_remote_controls_page`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::remote_controls::RemoteControlsPage;
/// use tutti_clap::id::Id;
/// use tutti_units::ParamId;
///
/// let mut param_ids = [None; 8];
/// param_ids[0] = Some(ParamId::new(7));
/// let page = RemoteControlsPage {
///     section_name: "Main".into(),
///     page_id: Id::new(1).unwrap(),
///     page_name: "Performance".into(),
///     param_ids,
///     is_for_preset: false,
/// };
/// assert_eq!(page.param_ids.iter().flatten().count(), 1);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemoteControlsPage {
    /// The section the page is in.
    pub section_name: String,
    /// The page's id.
    pub page_id: Id,
    /// The page's name.
    pub page_name: String,
    /// The parameter of each control; `None` where the control is unused (`CLAP_INVALID_ID`).
    pub param_ids: [Option<ParamId>; CONTROLS_PER_PAGE],
    /// Whether the page is specific to the loaded preset, not to the device.
    pub is_for_preset: bool,
}

/// The plugin's remote-controls hook (`clap_plugin_remote_controls`).
///
/// The same ABI answers to the stable id and to its `_COMPAT` id.
#[derive(Debug)]
pub struct PluginRemoteControls<'a, C> {
    view: View<'a, clap_plugin_remote_controls>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginRemoteControls<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[CLAP_EXT_REMOTE_CONTROLS, CLAP_EXT_REMOTE_CONTROLS_COMPAT],
            )?,
            _context: PhantomData,
        })
    }

    /// The number of pages (`[main-thread]`); 0 when the plugin has no `count`.
    #[must_use]
    pub fn count(&self) -> u32 {
        self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        })
    }

    /// The page at `page_index` (`[main-thread]`); `None` when there is none, or the answer breaks a rule: a
    /// `page_id` of `CLAP_INVALID_ID`, or a name that is not UTF-8.
    #[must_use]
    pub fn get(&self, page_index: u32) -> Option<RemoteControlsPage> {
        let get = self.view.ext().get?;
        let mut raw = clap_remote_controls_page {
            section_name: [0; NAME_SIZE],
            page_id: CLAP_INVALID_ID,
            page_name: [0; NAME_SIZE],
            param_ids: [CLAP_INVALID_ID; CONTROLS_PER_PAGE],
            is_for_preset: false,
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_remote_controls_page`.
        if !unsafe { get(self.view.plugin(), page_index, &raw mut raw) } {
            return None;
        }
        Some(RemoteControlsPage {
            section_name: field(&raw.section_name)?,
            page_id: Id::new(raw.page_id)?,
            page_name: field(&raw.page_name)?,
            param_ids: raw
                .param_ids
                .map(|id| (id != CLAP_INVALID_ID).then(|| ParamId::new(id))),
            is_for_preset: raw.is_for_preset,
        })
    }
}

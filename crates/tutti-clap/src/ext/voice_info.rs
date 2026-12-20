//! `voice-info.h`: how many voices a synthesizer has.
//!
//! A host that maps modulation to a polyphonic synthesizer needs to know how many voices there are and
//! whether notes may overlap on one key. The plugin reports a [`VoiceInfo`]: the voices the current patch can
//! use, the voices allocated, and the [`VoiceInfoFlags`].
//!
//! # Using it
//!
//! 1. [`Plugin::voice_info`](crate::plugin::Plugin::voice_info) exists on an [`Active`] plugin only
//!    (`[main-thread & active]`); an inactive plugin has no accessor, so the call does not compile. `None`
//!    is a plugin without the extension.
//! 2. [`PluginVoiceInfo::get`] reads the [`VoiceInfo`], `None` when the plugin has none to give or gives one
//!    that breaks `1 <= voice_count <= voice_capacity`.
//!
//! # What the host must do
//!
//! A host that offers [`HostExtensions::VOICE_INFO`](crate::host::HostExtensions::VOICE_INFO) with
//! [`Host::with_extensions`](crate::host::Host::with_extensions) promises to read the voice info again after
//! [`Changed::VOICE_INFO`](crate::host::Changed::VOICE_INFO) shows in
//! [`Notices::changed`](crate::host::Notices::changed), and to use it to send overlapping `NOTE_ON` events
//! only when [`SUPPORTS_OVERLAPPING_NOTES`](VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES) is set.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::ext::voice_info::VoiceInfoFlags;
//! use tutti_clap::plugin::{Active, Plugin};
//!
//! fn may_overlap(plugin: &mut Plugin<Active>) -> bool {
//!     plugin
//!         .voice_info()
//!         .and_then(|voices| voices.get())
//!         .is_some_and(|info| info.flags.contains(VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES))
//! }
//! ```
//!
//! [`Active`]: crate::plugin::Active

use std::marker::PhantomData;

use bitflags::bitflags;
use clap_sys::ext::voice_info::{
    CLAP_EXT_VOICE_INFO, CLAP_VOICE_INFO_SUPPORTS_OVERLAPPING_NOTES, clap_plugin_voice_info,
    clap_voice_info,
};

use crate::ext::View;
use crate::plugin::{Active, PluginPtr};

bitflags! {
    /// What a synthesizer's voices allow (`clap_voice_info_flags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct VoiceInfoFlags: u64 {
        /// The host may send overlapping `NOTE_ON` events: the plugin tells them apart by `note_id`.
        const SUPPORTS_OVERLAPPING_NOTES = CLAP_VOICE_INFO_SUPPORTS_OVERLAPPING_NOTES;
    }
}

/// The voices of a synthesizer (`clap_voice_info`), with `1 <= voice_count <= voice_capacity`.
///
/// A `voice_count` of 1 means the synthesizer is mono, and the host may use global modulation mapping only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VoiceInfo {
    /// The number of voices the patch can use now: not the number of active voices.
    pub voice_count: u32,
    /// The number of voices allocated.
    pub voice_capacity: u32,
    /// What the voices allow.
    pub flags: VoiceInfoFlags,
}

/// The plugin's voice-info hook (`clap_plugin_voice_info`).
///
/// `get` is `[main-thread & active]`: it exists on the view of an [`Active`] plugin; the view of any other
/// context has no method.
///
/// ```compile_fail,E0599
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// fn voices(plugin: &mut Plugin<Inactive>) {
///     let _ = plugin.voice_info();
/// }
/// ```
#[derive(Debug)]
pub struct PluginVoiceInfo<'a, C> {
    view: View<'a, clap_plugin_voice_info>,
    _context: PhantomData<C>,
}

impl<C> PluginVoiceInfo<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_VOICE_INFO])?,
            _context: PhantomData,
        })
    }
}

impl PluginVoiceInfo<'_, Active> {
    /// The voice info (`[main-thread & active]`); `None` when the plugin has none, or an answer that breaks
    /// `1 <= voice_count <= voice_capacity` (voice-info.h).
    #[must_use]
    pub fn get(&self) -> Option<VoiceInfo> {
        let get = self.view.ext().get?;
        let mut raw = clap_voice_info {
            voice_count: 0,
            voice_capacity: 0,
            flags: 0,
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_voice_info`.
        if !unsafe { get(self.view.plugin(), &raw mut raw) } {
            return None;
        }
        if raw.voice_count < 1 || raw.voice_count > raw.voice_capacity {
            return None;
        }
        Some(VoiceInfo {
            voice_count: raw.voice_count,
            voice_capacity: raw.voice_capacity,
            flags: VoiceInfoFlags::from_bits_retain(raw.flags),
        })
    }
}

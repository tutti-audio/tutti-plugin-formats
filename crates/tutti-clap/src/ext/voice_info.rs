//! `voice-info.h`: how many voices a synthesizer has.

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
    pub struct VoiceInfoFlags: u64 {
        /// The host may send overlapping `NOTE_ON` events: the plugin tells them apart by `note_id`.
        const SUPPORTS_OVERLAPPING_NOTES = CLAP_VOICE_INFO_SUPPORTS_OVERLAPPING_NOTES;
    }
}

/// The voices of a synthesizer (`clap_voice_info`), with `1 <= voice_count <= voice_capacity`.
///
/// A `voice_count` of 1 means the synthesizer is mono, and the host may use global modulation mapping only.
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::voice_info::{VoiceInfo, VoiceInfoFlags};
///
/// let info = VoiceInfo { voice_count: 4, voice_capacity: 8, flags: VoiceInfoFlags::empty() };
/// assert!(info.voice_count <= info.voice_capacity);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
/// `get` is `[main-thread & active]`: it exists on the view of an [`Active`] plugin.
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

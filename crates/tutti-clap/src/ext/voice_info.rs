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
        /// The host may send overlapping `NOTE_ON` events: the plugin tells them apart by
        /// `note_id`.
        const SUPPORTS_OVERLAPPING_NOTES = CLAP_VOICE_INFO_SUPPORTS_OVERLAPPING_NOTES;
    }
}

/// The voices of a synthesizer (`clap_voice_info`), with `1 <= voice_count <= voice_capacity`.
///
/// A `voice_count` of 1 means the synthesizer is mono, and the host may use global modulation
/// mapping only.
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

/// How many notes a synthesizer can sound at once, so an app can plan modulation for each note.
///
/// A *voice* is what sounds one note; a mono synthesizer has one. Ask for this with
/// [`Plugin::voice_info`](crate::Plugin::voice_info) on an [`Active`] plugin, which answers `None`
/// when the plugin reports no voices. This is `clap_plugin_voice_info`.
///
/// # Examples
///
/// Reading the voices of an active plugin:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// # let (mut plugin, mut processor) = plugin.activate::<f32>(
/// #     tutti_clap::tutti_units::SampleRate::new(48_000.0).ok_or("rate")?,
/// #     tutti_clap::tutti_units::Samples::new(1),
/// #     tutti_clap::tutti_buffers::MaxBlock::new(tutti_clap::tutti_units::Samples::new(256))
/// #         .ok_or("block")?,
/// #     tutti_clap::EventCapacity::new(16, 256),
/// # )?;
/// use tutti_clap::VoiceInfoFlags;
///
/// let voices = plugin.voice_info().ok_or("not a synthesizer")?.get().ok_or("no answer")?;
/// assert_eq!((voices.voice_count, voices.voice_capacity), (4, 8));
/// assert!(voices.flags.contains(VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES));
/// # Ok(())
/// # }
/// ```
///
/// `get` is `[main-thread & active]`, so an inactive plugin has no such view:
///
/// ```compile_fail,E0599
/// # use tutti_clap::{Inactive, Plugin};
/// fn voices(plugin: &mut Plugin<Inactive>) {
///     let _ = plugin.voice_info();
/// }
/// ```
///
/// Whether overlapping notes may be sent:
///
/// ```no_run
/// use tutti_clap::VoiceInfoFlags;
/// use tutti_clap::{Active, Plugin};
///
/// fn may_overlap(plugin: &mut Plugin<Active>) -> bool {
///     plugin
///         .voice_info()
///         .and_then(|voices| voices.get())
///         .is_some_and(|info| info.flags.contains(VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES))
/// }
/// ```
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::VOICE_INFO`](crate::HostExtensions::VOICE_INFO) with
/// [`Host::with_extensions`](crate::Host::with_extensions) promises to read the voice info again
/// after [`Changed::VOICE_INFO`](crate::Changed::VOICE_INFO) shows in
/// [`Notices::changed`](crate::Notices::changed). It also sends overlapping `NOTE_ON` events only
/// when [`SUPPORTS_OVERLAPPING_NOTES`](VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES) is set.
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
    /// The voice info (`[main-thread & active]`); `None` when the plugin has none, or an answer
    /// that breaks `1 <= voice_count <= voice_capacity` (voice-info.h).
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

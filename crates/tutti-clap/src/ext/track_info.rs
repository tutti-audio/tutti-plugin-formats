//! `track-info.h`: what the host says about the track a plugin is on.
//!
//! The plugin reads it from the host (`clap_host_track_info::get`), which the binding answers from
//! the [`TrackInfo`] the app gave: with [`create_plugin`](crate::factory::plugin_factory::PluginFactory::create_plugin)
//! and later [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info).

use std::ffi::CString;
use std::marker::PhantomData;
use std::ptr;

use bitflags::bitflags;
use clap_sys::ext::track_info::{
    CLAP_EXT_TRACK_INFO, CLAP_EXT_TRACK_INFO_COMPAT, CLAP_TRACK_INFO_HAS_AUDIO_CHANNEL,
    CLAP_TRACK_INFO_HAS_TRACK_COLOR, CLAP_TRACK_INFO_HAS_TRACK_NAME, CLAP_TRACK_INFO_IS_FOR_BUS,
    CLAP_TRACK_INFO_IS_FOR_MASTER, CLAP_TRACK_INFO_IS_FOR_RETURN_TRACK, clap_plugin_track_info,
    clap_track_info,
};

use rgb::RGBA8;

use crate::color;
use crate::error::{Error, ErrorKind, Operation};
use crate::ext::audio_ports::PortType;
use crate::ext::{View, write_field};
use crate::plugin::{Main, PluginPtr};

bitflags! {
    /// What kind of track the plugin is on (`CLAP_TRACK_INFO_IS_FOR_*`): three independent bits.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct TrackFlags: u32 {
        /// A return track: initialize with wet 100%.
        const RETURN = 1;
        /// A bus track: initialize for bus processing.
        const BUS = 2;
        /// The master: initialize for channel processing.
        const MASTER = 4;
    }
}

/// The track a plugin is on (`clap_track_info`): each `Option` is one of CLAP's `HAS_*` flags.
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::audio_ports::PortType;
/// use tutti_clap::ext::track_info::{TrackFlags, TrackInfo};
///
/// let track = TrackInfo::default()
///     .with_name("Drums")
///     .with_audio(2, Some(PortType::Stereo))
///     .with_flags(TrackFlags::BUS);
/// assert!(track.flags.contains(TrackFlags::BUS));
/// ```
///
/// The plugin reads the track through `track_info.get`, which fills a `clap_track_info` whose
/// `audio_port_type` points into storage the binding owns. The header gives that pointer no longer lifetime
/// than the plugin's `get` call, so the pointer is valid during that call only: a plugin that keeps it
/// reads freed or replaced storage ([`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info)
/// replaces it).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TrackInfo {
    /// The track's name (`HAS_TRACK_NAME`), under 256 bytes and without a NUL.
    pub name: Option<String>,
    /// The track's colour (`HAS_TRACK_COLOR`).
    pub color: Option<RGBA8>,
    /// The track's audio channel count, up to `i32::MAX`, and port type (`HAS_AUDIO_CHANNEL`; see
    /// [`AudioPortInfo`](crate::ext::audio_ports::AudioPortInfo)).
    pub audio: Option<(u32, Option<PortType>)>,
    /// The kind of track.
    pub flags: TrackFlags,
}

impl TrackInfo {
    /// The info with the track's `name`.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The info with the track's `color`.
    #[must_use]
    pub fn with_color(mut self, color: RGBA8) -> Self {
        self.color = Some(color);
        self
    }

    /// The info with the track's audio channel count and port type.
    #[must_use]
    pub fn with_audio(mut self, channels: u32, port_type: Option<PortType>) -> Self {
        self.audio = Some((channels, port_type));
        self
    }

    /// The info with the kind of track.
    #[must_use]
    pub fn with_flags(mut self, flags: TrackFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// A [`TrackInfo`] as the C struct a plugin copies, with the string its `audio_port_type` points at.
pub(crate) struct StoredTrackInfo {
    pub(crate) info: clap_track_info,
    _port_type: Option<CString>,
}

impl StoredTrackInfo {
    /// The string the info's `audio_port_type` points at, which the caller keeps alive.
    pub(crate) fn into_port_type(self) -> Option<CString> {
        self._port_type
    }
}

impl TrackInfo {
    /// The C form of the info.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the name holds a NUL or is 256 bytes or more, the channel count is
    /// above `i32::MAX`, or the port type holds a NUL.
    pub(crate) fn to_c(&self) -> Result<StoredTrackInfo, Error> {
        let invalid = |reason| Error::new(Operation::TrackInfo, ErrorKind::InvalidInput, reason);
        let mut info = clap_track_info {
            flags: 0,
            name: [0; 256],
            color: color::to_c(color::TRANSPARENT),
            audio_channel_count: 0,
            audio_port_type: ptr::null(),
        };
        let mut flags = 0u64;
        for (set, bit) in [
            (
                self.flags.contains(TrackFlags::RETURN),
                CLAP_TRACK_INFO_IS_FOR_RETURN_TRACK,
            ),
            (
                self.flags.contains(TrackFlags::BUS),
                CLAP_TRACK_INFO_IS_FOR_BUS,
            ),
            (
                self.flags.contains(TrackFlags::MASTER),
                CLAP_TRACK_INFO_IS_FOR_MASTER,
            ),
        ] {
            if set {
                flags |= bit;
            }
        }
        if let Some(name) = &self.name {
            if !write_field(&mut info.name, name) {
                return Err(invalid("the track name holds a NUL or is too long"));
            }
            flags |= CLAP_TRACK_INFO_HAS_TRACK_NAME;
        }
        if let Some(color) = self.color {
            info.color = color::to_c(color);
            flags |= CLAP_TRACK_INFO_HAS_TRACK_COLOR;
        }
        let mut owned = None;
        if let Some((channels, port_type)) = &self.audio {
            info.audio_channel_count = i32::try_from(*channels)
                .map_err(|_| invalid("the track's channel count is above i32::MAX"))?;
            flags |= CLAP_TRACK_INFO_HAS_AUDIO_CHANNEL;
            match port_type {
                None => {}
                Some(PortType::Other(name)) => {
                    let text = CString::new(name.as_str())
                        .map_err(|_| invalid("the track's port type holds a NUL"))?;
                    info.audio_port_type = text.as_ptr();
                    owned = Some(text);
                }
                Some(known) => {
                    info.audio_port_type = known.known().map_or(ptr::null(), |c| c.as_ptr());
                }
            }
        }
        info.flags = flags;
        Ok(StoredTrackInfo {
            info,
            _port_type: owned,
        })
    }
}

/// The plugin's track-info hook (`clap_plugin_track_info`).
///
/// The same ABI answers to the stable id and to its `_COMPAT` id.
#[derive(Debug)]
pub struct PluginTrackInfo<'a, C> {
    view: View<'a, clap_plugin_track_info>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginTrackInfo<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_TRACK_INFO, CLAP_EXT_TRACK_INFO_COMPAT])?,
            _context: PhantomData,
        })
    }

    /// Tells the plugin the track info changed (`[main-thread]`); it reads the new info from the host.
    ///
    /// [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info) stores the info and calls this.
    pub fn changed(&self) {
        if let Some(changed) = self.view.ext().changed {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { changed(self.view.plugin()) };
        }
    }
}

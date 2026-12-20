//! `track-info.h`: what the host says about the track a plugin is on.
//!
//! The plugin reads it from the host (`clap_host_track_info::get`), which the binding answers from
//! the [`TrackInfo`] the app gave: with [`create_plugin`](crate::factory::plugin_factory::PluginFactory::create_plugin)
//! and later [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info).
//!
//! A plugin on a bus, a return or the master initializes differently from one on an instrument track, and a
//! gui may show the track's name and colour. The host owns that information, so the binding keeps one
//! [`TrackInfo`] per plugin and answers the plugin's reads with it.
//!
//! # Using it
//!
//! 1. Build a [`TrackInfo`] with its `with_*` methods: each field is one of CLAP's `HAS_*` flags, so a field
//!    left unset is a fact the host does not give.
//! 2. Pass it to [`create_plugin`](crate::factory::plugin_factory::PluginFactory::create_plugin) when the
//!    plugin is made, or `None` for a plugin that has no track.
//! 3. When the track changes (renamed, recoloured, moved to another kind),
//!    [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info) stores the new value and then
//!    tells the plugin ([`PluginTrackInfo::changed`]); the plugin reads the new info from the host. `None`
//!    says the plugin is on no track.
//!
//! # What the host must do
//!
//! The flag [`HostExtensions::TRACK_INFO`](crate::host::HostExtensions::TRACK_INFO) offers
//! `clap.track-info/1` to the plugin; its promise is that the app keeps the stored info true, by calling
//! `update_track_info` whenever the track changes. There is nothing to re-read: the plugin's `changed` is
//! not a notice, since the host is the one who knows.
//!
//! # Errors
//!
//! [`ErrorKind::InvalidInput`], and nothing stored, for a name that holds a NUL or is 256 bytes or more, a
//! channel count above `i32::MAX`, or a port type that holds a NUL: from
//! [`create_plugin`](crate::factory::plugin_factory::PluginFactory::create_plugin) and from
//! `update_track_info`.
//!
//! # Examples
//!
//! Tell a plugin it moved to a bus track:
//!
//! ```no_run
//! use tutti_clap::ext::audio_ports::PortType;
//! use tutti_clap::ext::track_info::{TrackFlags, TrackInfo};
//! use tutti_clap::plugin::{Inactive, Plugin};
//! use tutti_clap::color::Rgba8;
//!
//! fn move_to_bus(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
//!     let bus = TrackInfo::default()
//!         .with_name("Drum bus")
//!         .with_color(Rgba8 { r: 200, g: 80, b: 40, a: 255 })
//!         .with_audio(2, Some(PortType::Stereo))
//!         .with_flags(TrackFlags::BUS);
//!     plugin.update_track_info(Some(bus))
//! }
//! ```
//!
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput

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

use color::Rgba8;

use crate::clap_color;
use crate::error::{Error, ErrorKind};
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
/// The default is a track with no name, no colour, no audio and no flag.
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
#[derive(Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TrackInfo {
    /// The track's name (`HAS_TRACK_NAME`), under 256 bytes and without a NUL.
    pub name: Option<String>,
    /// The track's colour (`HAS_TRACK_COLOR`).
    pub color: Option<Rgba8>,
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
    pub fn with_color(mut self, color: Rgba8) -> Self {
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
    /// The string the info's `audio_port_type` points at, handed to the caller to keep alive (or to replace
    /// with an equal one it already keeps, repointing the info).
    pub(crate) fn take_port_type(&mut self) -> Option<CString> {
        self._port_type.take()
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
        let invalid = |what| Error::new(ErrorKind::InvalidInput, "create the plugin", what);
        let mut info = clap_track_info {
            flags: 0,
            name: [0; 256],
            color: clap_color::to_c(clap_color::TRANSPARENT),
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
            info.color = clap_color::to_c(color);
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

/// The plugin's track-info hook (`clap_plugin_track_info`): [`changed`](Self::changed), `[main-thread]`.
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
    /// [`Plugin::update_track_info`](crate::plugin::Plugin::update_track_info) stores the info and calls this;
    /// call it alone only to repeat the notification of an info that is already stored. A plugin with no
    /// `changed` is not called.
    pub fn changed(&self) {
        if let Some(changed) = self.view.ext().changed {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { changed(self.view.plugin()) };
        }
    }
}

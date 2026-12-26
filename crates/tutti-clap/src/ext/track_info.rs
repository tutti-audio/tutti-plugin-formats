use std::ffi::CString;
use std::marker::PhantomData;
use std::ptr;
use tutti_buffers::ChannelCount;

use bitflags::bitflags;
use clap_sys::ext::track_info::{
    CLAP_EXT_TRACK_INFO, CLAP_EXT_TRACK_INFO_COMPAT, CLAP_TRACK_INFO_HAS_AUDIO_CHANNEL,
    CLAP_TRACK_INFO_HAS_TRACK_COLOR, CLAP_TRACK_INFO_HAS_TRACK_NAME, CLAP_TRACK_INFO_IS_FOR_BUS,
    CLAP_TRACK_INFO_IS_FOR_MASTER, CLAP_TRACK_INFO_IS_FOR_RETURN_TRACK, clap_plugin_track_info,
    clap_track_info,
};

use rgb::RGBA8;

use crate::color;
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
/// use tutti_clap::PortType;
/// use tutti_clap::tutti_buffers::ChannelCount;
/// use tutti_clap::{TrackFlags, TrackInfo};
///
/// let track = TrackInfo::default()
///     .with_name("Drums")
///     .with_audio(ChannelCount::STEREO, Some(PortType::Stereo))
///     .with_flags(TrackFlags::BUS);
/// assert!(track.flags.contains(TrackFlags::BUS));
/// ```
///
/// The plugin reads the track through `track_info.get`, which fills a `clap_track_info` whose
/// `audio_port_type` points into storage the binding owns. The header gives that pointer no longer
/// lifetime than the plugin's `get` call, so the pointer is valid during that call only: a plugin
/// that keeps it reads freed or replaced storage
/// ([`Plugin::update_track_info`](crate::Plugin::update_track_info) replaces it).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TrackInfo {
    /// The track's name (`HAS_TRACK_NAME`), under 256 bytes and without a NUL.
    pub name: Option<String>,
    /// The track's colour (`HAS_TRACK_COLOR`).
    pub color: Option<RGBA8>,
    /// The track's audio channel count and port type (`HAS_AUDIO_CHANNEL`; see
    /// [`AudioPortInfo`](crate::AudioPortInfo)).
    pub audio: Option<(ChannelCount, Option<PortType>)>,
    /// The kind of track.
    pub flags: TrackFlags,
}

impl TrackInfo {
    /// The info with the track's `name`.
    ///
    /// # Examples
    ///
    /// See [`TrackInfo`] for an example.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The info with the track's `color`.
    ///
    /// # Examples
    ///
    /// See [`TrackInfo`] for an example.
    #[must_use]
    pub fn with_color(mut self, color: RGBA8) -> Self {
        self.color = Some(color);
        self
    }

    /// The info with the track's audio channel count and port type.
    ///
    /// # Examples
    ///
    /// See [`TrackInfo`] for an example.
    #[must_use]
    pub fn with_audio(mut self, channels: ChannelCount, port_type: Option<PortType>) -> Self {
        self.audio = Some((channels, port_type));
        self
    }

    /// The info with the kind of track.
    ///
    /// # Examples
    ///
    /// See [`TrackInfo`] for an example.
    #[must_use]
    pub fn with_flags(mut self, flags: TrackFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// A [`TrackInfo`] as the C struct a plugin copies, with the string its `audio_port_type` points
/// at.
pub(crate) struct StoredTrackInfo {
    pub(crate) info: clap_track_info,
    _port_type: Option<CString>,
}

impl StoredTrackInfo {
    /// The string the info's `audio_port_type` points at, handed to the caller to keep alive (or to
    /// replace with an equal one it already keeps, repointing the info).
    pub(crate) fn take_port_type(&mut self) -> Option<CString> {
        self._port_type.take()
    }
}

impl TrackInfo {
    /// The C form of the info.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the name holds a NUL or is 256 bytes or more, the channel
    /// count is above `i32::MAX`, or the port type holds a NUL.
    pub(crate) fn to_c(&self) -> Result<StoredTrackInfo, Error> {
        let invalid = |what| Error::new(ErrorKind::InvalidInput, "create the plugin", what);
        let mut info = clap_track_info {
            flags: 0,
            name: [0; 256],
            color: color::to_c(color::COLOR_TRANSPARENT),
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
            info.audio_channel_count = i32::from(u16::from(*channels));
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

/// Lets a plugin show the name and colour of the track it is on, in its own window.
///
/// An app usually does not need this type:
/// [`Plugin::update_track_info`](crate::Plugin::update_track_info) stores the track and notifies
/// the plugin. Ask for it with [`Plugin::track_info`](crate::Plugin::track_info) only to repeat
/// that notification. This is `clap_plugin_track_info`; the same ABI answers to the stable id and
/// to its `_COMPAT` id.
///
/// # Examples
///
/// Telling a plugin which track it is on:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::TrackInfo;
///
/// let track = TrackInfo::default().with_name("Drums");
/// plugin.update_track_info(Some(track))?;
///
/// // Later, to say it again:
/// plugin.track_info().ok_or("shows no track")?.changed();
/// # Ok(())
/// # }
/// ```
///
/// Telling a plugin it moved to a bus:
///
/// ```no_run
/// use tutti_clap::PortType;
/// use tutti_clap::{TrackFlags, TrackInfo};
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::rgb::RGBA8;
/// use tutti_clap::tutti_buffers::ChannelCount;
///
/// fn move_to_bus(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
///     let bus = TrackInfo::default()
///         .with_name("Drum bus")
///         .with_color(RGBA8 { r: 200, g: 80, b: 40, a: 255 })
///         .with_audio(ChannelCount::STEREO, Some(PortType::Stereo))
///         .with_flags(TrackFlags::BUS);
///     plugin.update_track_info(Some(bus))
/// }
/// ```
///
/// # Using it
///
/// A plugin on a bus, a return or the master initializes differently from one on an instrument
/// track. The host owns that information, so the binding keeps one [`TrackInfo`] per plugin and
/// answers the plugin's `clap_host_track_info::get` with it.
///
/// 1. Build a [`TrackInfo`] with its `with_*` methods: a field left unset is a fact the host does
///    not give.
/// 2. Pass it to
///    [`PluginFactory::create_plugin_with_track_info`](crate::PluginFactory::create_plugin_with_track_info)
///    when the plugin is made;
///    [`PluginFactory::create_plugin`](crate::PluginFactory::create_plugin) makes a plugin that has
///    no track.
/// 3. When the track changes (renamed, recoloured, moved to another kind),
///    [`Plugin::update_track_info`](crate::Plugin::update_track_info) stores the new value and then
///    tells the plugin. `None` says the plugin is on no track.
///
/// # What the host must do
///
/// The flag [`HostExtensions::TRACK_INFO`](crate::HostExtensions::TRACK_INFO) offers
/// `clap.track-info/1` to the plugin. Its promise is that the app keeps the stored info true, by
/// calling `update_track_info` whenever the track changes. There is nothing to re-read: the
/// plugin's `changed` is not a notice, since the host is the one who knows.
///
/// A name that holds a NUL or is 256 bytes or more, or a port type that holds a NUL, is
/// [`ErrorKind::InvalidInput`] and nothing is stored.
///
/// # Specification
///
/// `track-info.h`.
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

    /// Tells the plugin the track info changed (`[main-thread]`); it reads the new info from the
    /// host.
    ///
    /// [`Plugin::update_track_info`](crate::Plugin::update_track_info) stores the info and calls
    /// this; call it alone only to repeat the notification of an info that is already stored. A
    /// plugin with no `changed` is not called.
    pub fn changed(&self) {
        if let Some(changed) = self.view.ext().changed {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { changed(self.view.plugin()) };
        }
    }
}

use std::marker::PhantomData;

use clap_sys::ext::draft::project_location::{
    CLAP_EXT_PROJECT_LOCATION, CLAP_PROJECT_LOCATION_AUDIO_TRACK, CLAP_PROJECT_LOCATION_DEVICE,
    CLAP_PROJECT_LOCATION_HAS_COLOR, CLAP_PROJECT_LOCATION_HAS_INDEX,
    CLAP_PROJECT_LOCATION_HYBRID_TRACK, CLAP_PROJECT_LOCATION_INSTRUMENT_TRACK,
    CLAP_PROJECT_LOCATION_MASTER_TRACK, CLAP_PROJECT_LOCATION_NESTED_DEVICE_CHAIN,
    CLAP_PROJECT_LOCATION_PROJECT, CLAP_PROJECT_LOCATION_RETURN_TRACK, CLAP_PROJECT_LOCATION_TRACK,
    CLAP_PROJECT_LOCATION_TRACK_GROUP, clap_plugin_project_location, clap_project_location_element,
};
use rgb::RGBA8;

use crate::color;
use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::{View, write_field};
use crate::plugin::{Main, PluginPtr};
use crate::string_sizes::{CLAP_NAME_SIZE, CLAP_PATH_SIZE};

/// What a path element is (`clap_project_location_kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LocationKind {
    /// A document, project or session.
    Project,
    /// A group of tracks.
    TrackGroup,
    /// A single track.
    Track,
    /// A single device.
    Device,
    /// A nested device chain; its parent is a device.
    NestedDeviceChain,
}

impl From<LocationKind> for u32 {
    fn from(kind: LocationKind) -> u32 {
        match kind {
            LocationKind::Project => CLAP_PROJECT_LOCATION_PROJECT,
            LocationKind::TrackGroup => CLAP_PROJECT_LOCATION_TRACK_GROUP,
            LocationKind::Track => CLAP_PROJECT_LOCATION_TRACK,
            LocationKind::Device => CLAP_PROJECT_LOCATION_DEVICE,
            LocationKind::NestedDeviceChain => CLAP_PROJECT_LOCATION_NESTED_DEVICE_CHAIN,
        }
    }
}

impl TryFrom<u32> for LocationKind {
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_PROJECT_LOCATION_PROJECT => Ok(Self::Project),
            CLAP_PROJECT_LOCATION_TRACK_GROUP => Ok(Self::TrackGroup),
            CLAP_PROJECT_LOCATION_TRACK => Ok(Self::Track),
            CLAP_PROJECT_LOCATION_DEVICE => Ok(Self::Device),
            CLAP_PROJECT_LOCATION_NESTED_DEVICE_CHAIN => Ok(Self::NestedDeviceChain),
            other => Err(UnknownValue::new("location kind", other)),
        }
    }
}

/// What a track is (`clap_project_location_track_kind`; the header spells the first
/// `INSTUMENT_TRACK`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TrackKind {
    /// An instrument track.
    InstrumentTrack,
    /// An audio track.
    AudioTrack,
    /// Both an instrument and an audio track.
    HybridTrack,
    /// A return track.
    ReturnTrack,
    /// A master track.
    MasterTrack,
}

impl From<TrackKind> for u32 {
    fn from(kind: TrackKind) -> u32 {
        match kind {
            TrackKind::InstrumentTrack => CLAP_PROJECT_LOCATION_INSTRUMENT_TRACK,
            TrackKind::AudioTrack => CLAP_PROJECT_LOCATION_AUDIO_TRACK,
            TrackKind::HybridTrack => CLAP_PROJECT_LOCATION_HYBRID_TRACK,
            TrackKind::ReturnTrack => CLAP_PROJECT_LOCATION_RETURN_TRACK,
            TrackKind::MasterTrack => CLAP_PROJECT_LOCATION_MASTER_TRACK,
        }
    }
}

impl TryFrom<u32> for TrackKind {
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_PROJECT_LOCATION_INSTRUMENT_TRACK => Ok(Self::InstrumentTrack),
            CLAP_PROJECT_LOCATION_AUDIO_TRACK => Ok(Self::AudioTrack),
            CLAP_PROJECT_LOCATION_HYBRID_TRACK => Ok(Self::HybridTrack),
            CLAP_PROJECT_LOCATION_RETURN_TRACK => Ok(Self::ReturnTrack),
            CLAP_PROJECT_LOCATION_MASTER_TRACK => Ok(Self::MasterTrack),
            other => Err(UnknownValue::new("track kind", other)),
        }
    }
}

/// One element of the path from the project to the device (`clap_project_location_element`).
///
/// `index` and `color` are `Some` exactly when CLAP's `HAS_INDEX` and `HAS_COLOR` flags are set.
/// The `track_kind` is relevant only for [`LocationKind::Track`] (project-location.h): it is `Some`
/// for a track and `None` for every other kind.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProjectLocationElement {
    /// What the element is.
    pub kind: LocationKind,
    /// What the track is, for a track.
    pub track_kind: Option<TrackKind>,
    /// The index within the parent element.
    pub index: Option<u32>,
    /// The host's internal id, for lookups; under [`CLAP_PATH_SIZE`] bytes.
    pub id: String,
    /// The name shown to the user; under [`CLAP_NAME_SIZE`] bytes.
    pub name: String,
    /// The element's colour.
    pub color: Option<RGBA8>,
}

impl ProjectLocationElement {
    /// An element of `kind` with the host's `id` and the shown `name`, and no track kind, index or
    /// colour.
    ///
    /// # Examples
    ///
    /// See [`PluginProjectLocation`] for an example.
    #[must_use]
    pub fn new(kind: LocationKind, id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            kind,
            track_kind: None,
            index: None,
            id: id.into(),
            name: name.into(),
            color: None,
        }
    }

    /// The element with the track kind `track_kind`, which a [`LocationKind::Track`] needs.
    ///
    /// # Examples
    ///
    /// See [`PluginProjectLocation`] for an example.
    #[must_use]
    pub fn with_track_kind(mut self, track_kind: TrackKind) -> Self {
        self.track_kind = Some(track_kind);
        self
    }

    /// The element with its `index` within the parent element.
    ///
    /// # Examples
    ///
    /// See [`PluginProjectLocation`] for an example.
    #[must_use]
    pub fn with_index(mut self, index: u32) -> Self {
        self.index = Some(index);
        self
    }

    /// The element with its `color`.
    ///
    /// # Examples
    ///
    /// See [`PluginProjectLocation`] for an example.
    #[must_use]
    pub fn with_color(mut self, color: RGBA8) -> Self {
        self.color = Some(color);
        self
    }
}

impl ProjectLocationElement {
    fn to_c(&self, call: &'static str) -> Result<clap_project_location_element, Error> {
        let invalid = |what| Error::new(ErrorKind::InvalidInput, call, what);
        let track_kind = match (self.kind, self.track_kind) {
            (LocationKind::Track, Some(kind)) => kind.into(),
            (LocationKind::Track, None) => return Err(invalid("a track needs its track kind")),
            (_, None) => 0,
            (_, Some(_)) => return Err(invalid("only a track has a track kind")),
        };
        let mut raw = clap_project_location_element {
            flags: 0,
            kind: self.kind.into(),
            track_kind,
            index: self.index.unwrap_or(0),
            id: [0; CLAP_PATH_SIZE],
            name: [0; CLAP_NAME_SIZE],
            color: color::to_c(crate::color::COLOR_TRANSPARENT),
        };
        if self.index.is_some() {
            raw.flags |= CLAP_PROJECT_LOCATION_HAS_INDEX;
        }
        if let Some(c) = self.color {
            raw.flags |= CLAP_PROJECT_LOCATION_HAS_COLOR;
            raw.color = color::to_c(c);
        }
        if !write_field(&mut raw.id, &self.id) {
            return Err(invalid("an id holds a NUL or does not fit"));
        }
        if !write_field(&mut raw.name, &self.name) {
            return Err(invalid("a name holds a NUL or does not fit"));
        }
        Ok(raw)
    }
}

/// Tells a plugin where it sits (project, track, slot), so its window can say "Drums, insert 2".
///
/// Ask for this with [`Plugin::project_location`](crate::Plugin::project_location), which answers
/// `None` when the plugin does not show it. This is `clap_plugin_project_location`, a draft, and it
/// is `[main-thread]`, in an inactive or an active plugin.
///
/// # Examples
///
/// Placing a plugin on the second audio track of a song:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{ErrorKind, LocationKind, ProjectLocationElement, TrackKind};
/// use tutti_clap::rgb::RGBA8;
///
/// let project = ProjectLocationElement::new(LocationKind::Project, "p1", "Song");
/// let track = ProjectLocationElement::new(LocationKind::Track, "t2", "Drums")
///     .with_track_kind(TrackKind::AudioTrack)
///     .with_index(1)
///     .with_color(RGBA8::new(200, 40, 40, 255));
///
/// let mut location = plugin.project_location().ok_or("shows no location")?;
/// location.set(&[project, track])?;
///
/// // A track has to say what kind of track it is.
/// let vague = ProjectLocationElement::new(LocationKind::Track, "t3", "Bass");
/// assert_eq!(location.set(&[vague]).unwrap_err().kind(), ErrorKind::InvalidInput);
/// # Ok(())
/// # }
/// ```
///
/// A device on the third track:
///
/// ```no_run
/// use tutti_clap::{LocationKind, ProjectLocationElement, TrackKind};
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::rgb::RGBA8;
///
/// fn place(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
///     let path = [
///         ProjectLocationElement::new(LocationKind::Project, "song", "My song"),
///         ProjectLocationElement::new(LocationKind::Track, "t3", "Lead")
///             .with_track_kind(TrackKind::InstrumentTrack)
///             .with_index(2)
///             .with_color(RGBA8 { r: 200, g: 60, b: 40, a: 255 }),
///         ProjectLocationElement::new(LocationKind::Device, "d1", "Synth").with_index(0),
///     ];
///     if let Some(mut location) = plugin.project_location() {
///         location.set(&path)?;
///     }
///     Ok(())
/// }
/// # let _ = place;
/// ```
///
/// # Using it
///
/// The path runs from the project down to the plugin's device: a project, a track group, a track, a
/// nested device chain, the device. A plugin uses it to label itself in its own gui ("Drums / Kick
/// / Reverb") or to colour itself like its track.
///
/// 1. Build the path as a slice of [`ProjectLocationElement`]s, the project first and the device
///    itself last.
/// 2. Call [`set`](Self::set), and call it again whenever the location changes: the plugin is
///    moved, renamed or recoloured.
///
/// The extension is the plugin's only, so the host has no duty. CLAP's `set` returns nothing, so
/// the plugin cannot refuse a location.
#[derive(Debug)]
pub struct PluginProjectLocation<'a, C> {
    view: View<'a, clap_plugin_project_location>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginProjectLocation<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_PROJECT_LOCATION])?,
            _context: PhantomData,
        })
    }

    /// Tells the plugin its location (`[main-thread]`): the path from the project (first) to the
    /// device itself (last), as project-location.h expects. CLAP's `set` is `void`; the `Result` is
    /// the binding's own argument check.
    ///
    /// An empty `path` is passed on as no elements.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when a string holds a NUL or does
    /// not fit its field (an id under [`CLAP_PATH_SIZE`] bytes, a name under [`CLAP_NAME_SIZE`]
    /// bytes, each with its NUL), a track has no track kind or another kind has one, or the path
    /// has more than `u32::MAX` elements; [`ErrorKind::Malformed`] when the plugin has no `set`.
    ///
    /// # Examples
    ///
    /// See [`PluginProjectLocation`] for an example.
    pub fn set(&mut self, path: &[ProjectLocationElement]) -> Result<(), Error> {
        let elements = path
            .iter()
            .map(|element| element.to_c("set the project location"))
            .collect::<Result<Vec<_>, _>>()?;
        let count = u32::try_from(elements.len()).map_err(|_| {
            Error::new(
                ErrorKind::InvalidInput,
                "set the project location",
                "too many elements",
            )
        })?;
        let set = self.view.ext().set.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "set the project location",
                "the plugin has no set",
            )
        })?;
        // SAFETY: the plugin's own function; `elements` is readable for `count` and lives until it returns.
        unsafe { set(self.view.plugin(), elements.as_ptr(), count) };
        Ok(())
    }
}

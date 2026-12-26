use std::marker::PhantomData;

use clap_sys::ext::draft::tuning::{CLAP_EXT_TUNING, clap_plugin_tuning};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::Samples;

use crate::error::{Error, ErrorKind};
use crate::events::{DecodeError, PortIndex, RawEvent};
use crate::ext::View;
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};

/// A tuning change (`clap_event_tuning`): the tuning to use on a port and channel, sent as
/// [`EventBody::Tuning`](crate::EventBody::Tuning). `None` is CLAP's `-1`, global.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TuningEvent {
    /// The note port, or every port.
    pub port_index: Option<PortIndex>,
    /// The channel, or every channel.
    pub channel: Option<MidiChannel>,
    /// The tuning, one of [`HostTuningPool`]'s.
    pub tuning_id: Id,
}

impl TuningEvent {
    /// The tuning `tuning_id` on every port and channel.
    ///
    /// # Examples
    ///
    /// See [`TuningEvent::with_channel`](Self::with_channel) for an example.
    #[must_use]
    pub const fn new(tuning_id: Id) -> Self {
        Self {
            port_index: None,
            channel: None,
            tuning_id,
        }
    }

    /// The event for the note port `port_index` only.
    ///
    /// # Examples
    ///
    /// See [`with_channel`](Self::with_channel) for an example.
    #[must_use]
    pub const fn with_port_index(mut self, port_index: PortIndex) -> Self {
        self.port_index = Some(port_index);
        self
    }

    /// The event for `channel` only.
    ///
    /// # Examples
    ///
    /// Using tuning 1 on one channel of the first note port:
    ///
    /// ```
    /// use tutti_clap::{Id, PortIndex, TuningEvent};
    /// use tutti_midi1::MidiChannel;
    ///
    /// let event = TuningEvent::new(Id::new(1).unwrap())
    ///     .with_port_index(PortIndex::new(0).unwrap())
    ///     .with_channel(MidiChannel::new(2).unwrap());
    /// assert!(event.port_index.is_some() && event.channel.is_some());
    /// ```
    #[must_use]
    pub const fn with_channel(mut self, channel: MidiChannel) -> Self {
        self.channel = Some(channel);
        self
    }
}

impl TryFrom<&RawEvent<'_>> for TuningEvent {
    type Error = DecodeError;

    /// Reads a tuning event a plugin pushed, which arrives as a raw event of
    /// [`EVENT_SPACE_TUNING`](crate::EVENT_SPACE_TUNING).
    fn try_from(raw: &RawEvent<'_>) -> Result<Self, DecodeError> {
        crate::codec::decode_tuning(raw)
    }
}

/// A tuning of the host's pool (`clap_tuning_info`).
///
/// The name is checked when the value is made, so a pool never holds one that cannot be given to a
/// plugin.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "TuningInfoWire"))]
pub struct TuningInfo {
    tuning_id: Id,
    name: String,
    is_dynamic: bool,
}

/// The fields of a serialized [`TuningInfo`], which reads back through [`TuningInfo::new`]'s
/// checks.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct TuningInfoWire {
    tuning_id: Id,
    name: String,
    is_dynamic: bool,
}

#[cfg(feature = "serde")]
impl TryFrom<TuningInfoWire> for TuningInfo {
    type Error = Error;

    fn try_from(wire: TuningInfoWire) -> Result<Self, Error> {
        let tuning = Self::new(wire.tuning_id, wire.name)?;
        Ok(if wire.is_dynamic {
            tuning.dynamic()
        } else {
            tuning
        })
    }
}

impl TuningInfo {
    /// A tuning with `name`, whose values do not vary with time (see [`dynamic`](Self::dynamic)).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the name has a NUL or does not fit CLAP's
    /// [`CLAP_NAME_SIZE`](crate::CLAP_NAME_SIZE) bytes with its NUL.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Id, TuningInfo};
    ///
    /// let just = TuningInfo::new(Id::new(1).unwrap(), "Just intonation")?;
    /// assert!(!just.is_dynamic());
    /// assert!(TuningInfo::new(Id::new(2).unwrap(), "a\0b").is_err());
    /// # Ok::<(), tutti_clap::Error>(())
    /// ```
    pub fn new(tuning_id: Id, name: impl Into<String>) -> Result<Self, Error> {
        let name = name.into();
        let invalid = |what| Error::new(ErrorKind::InvalidInput, "create a tuning", what);
        if name.contains('\0') {
            return Err(invalid("the tuning's name holds a NUL"));
        }
        if name.len() >= crate::string_sizes::CLAP_NAME_SIZE {
            return Err(invalid("the tuning's name does not fit CLAP's name size"));
        }
        Ok(Self {
            tuning_id,
            name,
            is_dynamic: false,
        })
    }

    /// The same tuning, marked as one whose values vary with time.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Id, TuningInfo};
    ///
    /// let morphing = TuningInfo::new(Id::new(1).unwrap(), "Morph")?.dynamic();
    /// assert!(morphing.is_dynamic());
    /// # Ok::<(), tutti_clap::Error>(())
    /// ```
    #[must_use]
    pub fn dynamic(mut self) -> Self {
        self.is_dynamic = true;
        self
    }

    /// The tuning's id.
    #[must_use]
    pub fn tuning_id(&self) -> Id {
        self.tuning_id
    }

    /// The displayable name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the values vary with time.
    #[must_use]
    pub fn is_dynamic(&self) -> bool {
        self.is_dynamic
    }
}

/// The audio-thread half of the host's tuning (`clap_host_tuning::get_relative` and `should_play`),
/// registered with [`Host::with_tuning`](crate::Host::with_tuning).
///
/// Called on the audio thread, so an implementation never allocates, locks or waits. The binding
/// calls it only when the calling thread is inside the plugin's `process` or one of its thread-pool
/// tasks (tuning.h: `[audio-thread & in-process]`); otherwise it answers `0.0` or `true` itself.
/// `channel` is `None` for CLAP's `-1`, global (tuning.h); a call whose channel is outside -1..=15
/// or whose key is outside 0..=127 gets the same neutral answers.
///
/// # Examples
///
/// See [`HostTuningPool`] for an example.
pub trait HostTuning: Send + Sync {
    /// The tuning in semitones against equal temperament with A4 = 440 Hz, at `offset` frames into
    /// the block. An unknown `tuning_id` (`None` is CLAP's invalid id) gets a sensible value: the
    /// app's.
    fn relative(
        &self,
        tuning_id: Option<Id>,
        channel: Option<MidiChannel>,
        key: NoteNumber,
        offset: Samples,
    ) -> f64;

    /// Whether the note should be played.
    fn should_play(
        &self,
        tuning_id: Option<Id>,
        channel: Option<MidiChannel>,
        key: NoteNumber,
    ) -> bool;
}

/// The main-thread half of the host's tuning (`clap_host_tuning::get_tuning_count` and `get_info`),
/// registered with [`Host::with_tuning`](crate::Host::with_tuning).
///
/// # Examples
///
/// An app with one tuning, a quarter tone up everywhere:
///
/// ```
/// use tutti_clap::{Host, HostTuning, HostTuningPool, Id, TuningInfo};
/// use tutti_midi1::channel_voice::NoteNumber;
/// use tutti_clap::tutti_units::Samples;
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
/// use tutti_midi1::MidiChannel;
///
/// struct Audio;
/// impl HostTuning for Audio {
///     fn relative(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber, _: Samples) -> f64 {
///         0.5 // semitones
///     }
///     fn should_play(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber) -> bool {
///         true
///     }
/// }
///
/// struct Pool(Vec<TuningInfo>);
/// impl HostTuningPool for Pool {
///     fn tunings(&self) -> &[TuningInfo] {
///         &self.0
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let pool = Pool(vec![TuningInfo::new(Id::new(1).unwrap(), "Quarter up")?]);
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let host = Host::new(main, "my-host", "0.1")?.with_tuning(Audio, pool);
/// # let _ = host;
/// # Ok(())
/// # }
/// ```
///
/// A host whose one tuning is equal temperament:
///
/// ```no_run
/// use tutti_clap::{HostTuning, HostTuningPool, TuningInfo};
/// use tutti_clap::Host;
/// use tutti_clap::Id;
/// use tutti_clap::tutti_midi1::MidiChannel;
/// use tutti_clap::tutti_midi1::channel_voice::NoteNumber;
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
/// use tutti_clap::tutti_units::Samples;
///
/// // A host whose one tuning is equal temperament, which every key plays at.
/// struct Equal;
/// impl HostTuning for Equal {
///     fn relative(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber, _: Samples) -> f64 {
///         0.0
///     }
///     fn should_play(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber) -> bool {
///         true
///     }
/// }
/// struct Pool(Vec<TuningInfo>);
/// impl HostTuningPool for Pool {
///     fn tunings(&self) -> &[TuningInfo] {
///         &self.0
///     }
/// }
///
/// fn host(main: MainThreadMarker) -> Result<Host, tutti_clap::Error> {
///     let equal = TuningInfo::new(Id::new(1).unwrap(), "Equal temperament")?;
///     Ok(Host::new(main, "demo", "1")?.with_tuning(Equal, Pool(vec![equal])))
/// }
/// # let _ = host;
/// ```
///
/// # What the host must do
///
/// The extension is mostly the host's. The app implements two traits and registers both with
/// [`Host::with_tuning`](crate::Host::with_tuning), which is the offer (there is no
/// [`HostExtensions`](crate::HostExtensions) flag): [`HostTuning`], the audio thread's half, and
/// `HostTuningPool`, the main thread's. The binding answers CLAP's count and info from the slice
/// each time, so the pool may change between calls. After it changes (a tuning is added or removed)
/// the app tells each plugin with [`PluginTuning::changed`](crate::PluginTuning::changed), so it
/// lists the pool again.
pub trait HostTuningPool {
    /// The tunings of the pool, in index order: the binding answers CLAP's count and info from this
    /// slice each time a plugin asks, so the app may change it between calls.
    fn tunings(&self) -> &[TuningInfo];
}

/// Tells a plugin that the app's list of tunings changed, so its window offers the new one.
///
/// A *tuning* says how high each note sounds, other than the usual equal temperament. The app keeps
/// the list, in [`HostTuningPool`]. Ask for this with [`Plugin::tuning`](crate::Plugin::tuning),
/// which answers `None` when the plugin takes no tunings. This is `clap_plugin_tuning`, a draft,
/// and it is `[main-thread]`, in an inactive or an active plugin.
///
/// # Examples
///
/// After adding a tuning to the pool:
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
/// plugin.tuning().ok_or("takes no tunings")?.changed();
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// A tuning maps each MIDI key to a pitch offset from equal temperament, which lets a host retune
/// every plugin with one scale (just intonation, a microtonal scale). A plugin lists the host's
/// tunings to the user and asks the host, per note and in the audio thread, how far a key is from
/// equal temperament and whether it should sound at all. To select a tuning, send a [`TuningEvent`]
/// ([`EventBody::Tuning`](crate::EventBody::Tuning)) in the plugin's input events. The event lives
/// in its own event space, [`EVENT_SPACE_TUNING`](crate::EVENT_SPACE_TUNING).
#[derive(Debug)]
pub struct PluginTuning<'a, C> {
    view: View<'a, clap_plugin_tuning>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginTuning<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_TUNING])?,
            _context: PhantomData,
        })
    }

    /// Tells the plugin a tuning was added to or removed from the pool (`[main-thread]`): the
    /// plugin lists the pool again. Does nothing when the plugin has no `changed`; CLAP's call
    /// returns nothing, so there is no error to report.
    ///
    /// # Examples
    ///
    /// See [`PluginTuning`] for an example.
    pub fn changed(&mut self) {
        if let Some(changed) = self.view.ext().changed {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { changed(self.view.plugin()) };
        }
    }
}

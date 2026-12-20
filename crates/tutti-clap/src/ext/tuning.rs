//! `tuning.h` (draft, `clap.tuning/2`): a host's pool of tunings, and the event that selects one.
//!
//! A tuning maps each MIDI key to a pitch offset from equal temperament, which lets a host retune every
//! plugin with one scale (just intonation, a microtonal scale). The host keeps a pool of tunings, each with
//! an id; a plugin lists them to the user and picks one with a [`TuningEvent`], and asks the host, per note
//! and in the audio thread, how far a key is from equal temperament and whether it should sound at all.
//! This is a draft: it may change in any CLAP release.
//!
//! The tuning event lives in its own event space, [`space::TUNING`](crate::events::space::TUNING).
//!
//! # The host's duty
//!
//! The extension is mostly the host's, and the app implements two traits for it and registers both with
//! [`Host::offer_tuning`](crate::host::Host::offer_tuning), which is the offer (there is no
//! [`HostExtensions`](crate::host::HostExtensions) flag):
//!
//! - [`HostTuning`], the audio thread's half: [`relative`](HostTuning::relative) and
//!   [`should_play`](HostTuning::should_play). It must never allocate, lock or wait.
//! - [`HostTuningPool`], the main thread's half: the [`TuningInfo`]s a plugin lists. The binding answers
//!   CLAP's count and info from the slice each time, so the pool may change between calls.
//!
//! After the pool changes (a tuning is added or removed) the app tells each plugin with
//! [`PluginTuning::changed`], so it lists the pool again.
//!
//! # Using the plugin side
//!
//! Take the view with [`Plugin::tuning`](crate::plugin::Plugin::tuning) on an inactive or an active plugin
//! (`[main-thread]`; `None` when the plugin has no such extension) and call
//! [`changed`](PluginTuning::changed). To select a tuning, send a [`TuningEvent`]
//! ([`EventBody::Tuning`](crate::events::EventBody::Tuning)) in the plugin's input events.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::ext::tuning::{HostTuning, HostTuningPool, TuningInfo};
//! use tutti_clap::host::{Host, HostInfo};
//! use tutti_clap::id::Id;
//! use tutti_clap::tutti_midi1::MidiChannel;
//! use tutti_clap::tutti_midi1::channel_voice::NoteNumber;
//! use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
//! use tutti_clap::tutti_units::Samples;
//!
//! // A host whose one tuning is equal temperament, which every key plays at.
//! struct Equal;
//! impl HostTuning for Equal {
//!     fn relative(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber, _: Samples) -> f64 {
//!         0.0
//!     }
//!     fn should_play(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber) -> bool {
//!         true
//!     }
//! }
//! struct Pool(Vec<TuningInfo>);
//! impl HostTuningPool for Pool {
//!     fn tunings(&self) -> &[TuningInfo] {
//!         &self.0
//!     }
//! }
//!
//! fn host(main: MainThreadMarker) -> Result<Host, tutti_clap::Error> {
//!     let equal = TuningInfo::new(Id::new(1).unwrap(), "Equal temperament")?;
//!     Ok(Host::new(main, &HostInfo::new("demo", "1"))?.offer_tuning(Equal, Pool(vec![equal])))
//! }
//! # let _ = host;
//! ```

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
/// [`EventBody::Tuning`](crate::events::EventBody::Tuning). `None` is CLAP's `-1`, global.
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
    #[must_use]
    pub const fn new(tuning_id: Id) -> Self {
        Self {
            port_index: None,
            channel: None,
            tuning_id,
        }
    }

    /// The event for the note port `port_index` only.
    #[must_use]
    pub const fn with_port_index(mut self, port_index: PortIndex) -> Self {
        self.port_index = Some(port_index);
        self
    }

    /// The event for `channel` only.
    #[must_use]
    pub const fn with_channel(mut self, channel: MidiChannel) -> Self {
        self.channel = Some(channel);
        self
    }
}

impl TryFrom<&RawEvent<'_>> for TuningEvent {
    type Error = DecodeError;

    /// Reads a tuning event a plugin pushed, which arrives as a raw event of
    /// [`space::TUNING`](crate::events::space::TUNING).
    fn try_from(raw: &RawEvent<'_>) -> Result<Self, DecodeError> {
        crate::codec::decode_tuning(raw)
    }
}

/// A tuning of the host's pool (`clap_tuning_info`).
///
/// The name is checked when the value is made, so a pool never holds one that cannot be given to a plugin.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "TuningInfoWire"))]
pub struct TuningInfo {
    tuning_id: Id,
    name: String,
    is_dynamic: bool,
}

/// The fields of a serialized [`TuningInfo`], which reads back through [`TuningInfo::new`]'s checks.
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
    /// [`NAME_SIZE`](crate::string_sizes::NAME_SIZE) bytes with its NUL.
    pub fn new(tuning_id: Id, name: impl Into<String>) -> Result<Self, Error> {
        let name = name.into();
        let invalid = |reason| Error::new(ErrorKind::InvalidInput, reason);
        if name.contains('\0') {
            return Err(invalid("the tuning's name holds a NUL"));
        }
        if name.len() >= crate::string_sizes::NAME_SIZE {
            return Err(invalid("the tuning's name does not fit CLAP's name size"));
        }
        Ok(Self {
            tuning_id,
            name,
            is_dynamic: false,
        })
    }

    /// The same tuning, marked as one whose values vary with time.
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

/// The audio-thread half of the host's tuning (`clap_host_tuning::get_relative` and `should_play`), registered
/// with [`Host::offer_tuning`](crate::host::Host::offer_tuning).
///
/// Called on the audio thread, so an implementation never allocates, locks or waits. The binding calls it
/// only when the calling thread is inside the plugin's `process` or one of its thread-pool tasks
/// (tuning.h: `[audio-thread & in-process]`); otherwise it answers `0.0` or `true` itself. `channel` is
/// `None` for CLAP's `-1`, global (tuning.h); a call whose channel is outside -1..=15 or whose key is
/// outside 0..=127 gets the same neutral answers.
pub trait HostTuning: Send + Sync {
    /// The tuning in semitones against equal temperament with A4 = 440 Hz, at `offset` frames into the
    /// block. An unknown `tuning_id` (`None` is CLAP's invalid id) gets a sensible value: the app's.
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
/// registered with [`Host::offer_tuning`](crate::host::Host::offer_tuning).
pub trait HostTuningPool {
    /// The tunings of the pool, in index order: the binding answers CLAP's count and info from this slice
    /// each time a plugin asks, so the app may change it between calls.
    fn tunings(&self) -> &[TuningInfo];
}

/// The plugin's tuning hook (`clap_plugin_tuning`); `[main-thread]`, in an inactive or an active plugin.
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

    /// Tells the plugin a tuning was added to or removed from the pool (`[main-thread]`): the plugin lists
    /// the pool again. Does nothing when the plugin has no `changed`; CLAP's call returns nothing, so there
    /// is no error to report.
    pub fn changed(&mut self) {
        if let Some(changed) = self.view.ext().changed {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { changed(self.view.plugin()) };
        }
    }
}

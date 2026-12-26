//! Lets your application host ARA plug-ins, such as pitch and timing editors.
//!
//! An audio *plug-in* is a library that a program (the *host*) loads to work on its sound. An
//! ordinary effect is handed the sound a *block* at a time, a few milliseconds each, and knows only
//! what has played so far. A pitch editor needs more: to draw every note of a vocal take before you
//! press play, and to move one of them, it must see the whole recording.
//!
//! ARA (Audio Random Access) is the extension to the plug-in formats that gives it that. The host
//! and the plug-in keep a shared picture of the song, and the plug-in may read any part of the
//! audio at any time.
//!
//! "ARA Audio Random Access" is a registered trademark of Celemony Software GmbH. This crate is a
//! binding to that API: it is not made, endorsed or certified by Celemony Software GmbH, and says
//! nothing about whether software built on it is compatible with ARA plug-ins.
//!
//! # What the host gives and gets
//!
//! The host gives the plug-in:
//!
//! - a description of the song (the *model*, below), and every change to it;
//! - the samples of the recordings, when the plug-in asks ([`AudioAccess`]);
//! - a place to save the plug-in's edits to and load them from;
//! - if it wants to, the song's tempo, bars, keys and chords ([`ContentAccess`]).
//!
//! The plug-in gives back:
//!
//! - the edited sound, through the ordinary plug-in it is bound to;
//! - notices of what it changed ([`Event`]) and how far its analysis is ([`Notices`]);
//! - what it found in the audio, such as the notes and the tempo ([`Note`], [`TempoEntry`]);
//! - requests to start, stop or move playback ([`PlaybackRequest`]), which the host may ignore.
//!
//! This crate starts no thread, reads no file and opens no audio device. Your application does that
//! work, and hands over the samples, streams and content.
//!
//! # The model
//!
//! The model is a small tree of six kinds of object. A four second vocal take, of which two seconds
//! are heard eight seconds into the song, looks like this:
//!
//! ```text
//! document "demo song"
//! ├── musical context "Song"              the song's tempo and bars
//! │   └── region sequence "Vocals"        a track
//! │       └── playback region             2 s of the edit, heard from 8 s  ──┐
//! └── audio source "vocal-take-1"         4 s of recorded audio              │ plays
//!     └── audio modification              the plug-in's edits of that audio ◄┘
//! ```
//!
//! The audio source is never changed. All editing happens in a modification of it, and one source
//! can have several. The plug-in's side of the whole tree is its *document controller*.
//!
//! # Examples
//!
//! Building that arrangement. A loaded plug-in has a [`Factory`], which describes it and makes
//! document controllers:
//!
//! ```
//! # #[allow(dead_code, unused_imports)]
//! # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
//! # use arrangement::*;
//! # let main = main_thread();
//! # let factory = factory(); // from the loaded plug-in
//! # let audio = NoAudio; // your `AudioAccess`, which hands out samples
//! use tutti_ara::tutti_buffers::ChannelCount;
//! use tutti_ara::tutti_units::{SampleRate, Samples, Seconds};
//! use tutti_ara::*;
//!
//! let init = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
//! let services = HostServices::builder(audio).with_model_updates().build();
//! let document = DocumentProperties::new().with_name("demo song");
//! let mut controller = init.create_controller(main, services, &document)?;
//!
//! // Changes to the model are made in an edit cycle.
//! let mut edit = controller.edit()?;
//!
//! let song = MusicalContextId::new(1);
//! edit.create_musical_context(song, &MusicalContextProperties::new())?;
//!
//! let vocals = RegionSequenceId::new(1);
//! edit.create_region_sequence(vocals, &RegionSequenceProperties::new(song).with_name("Vocals"))?;
//!
//! // The recording: four seconds of stereo at 48 kHz.
//! let take = AudioSourceId::new(1);
//! let recording = AudioSourceProperties::new(
//!     PersistentId::try_from("vocal-take-1")?, // stays the same when the song is saved and reopened
//!     Samples::new(4 * 48_000),
//!     SampleRate::HZ_48000,
//!     ChannelCount::STEREO,
//! );
//! edit.create_audio_source(take, &recording)?;
//!
//! let tuned = AudioModificationId::new(1);
//! let edits = AudioModificationProperties::new(PersistentId::try_from("vocal-take-1-tuned")?);
//! edit.create_audio_modification(tuned, take, &edits)?;
//!
//! // Its first two seconds, heard 8 s into the song.
//! let two_seconds = Seconds::new(2.0);
//! let region = PlaybackRegionProperties::new(
//!     vocals,
//!     TimeRange::new(Seconds::new(0.0), two_seconds),
//!     TimeRange::new(Seconds::new(8.0), two_seconds),
//! );
//! edit.create_playback_region(PlaybackRegionId::new(1), tuned, &region)?;
//! edit.finish();
//!
//! // Now the plug-in may read the recording.
//! controller.enable_samples_access(take)?;
//!
//! // The source cannot be destroyed while a modification refers to it.
//! let refused = controller.edit()?.destroy_audio_source(take);
//! assert_eq!(refused.unwrap_err().kind(), ErrorKind::Busy);
//!
//! controller.close(main)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # The life of a plug-in
//!
//! 1. Load the plug-in with its format's crate and take its [`Factory`]: `clap::factory`,
//!    `vst3::factory` or `au::factory`, each behind a crate feature. [`Factory::from_raw`] is the
//!    `unsafe` way for another loader. `clap::factories` and `vst3::factories` list all of a
//!    library's.
//! 2. [`Factory::initialize`] agrees on the version of ARA to speak (the [`Generation`]).
//! 3. [`Initialized::create_controller`] makes a [`DocumentController`] for one document. It takes
//!    the [`HostServices`], which are what the plug-in may call back.
//! 4. [`DocumentController::edit`] opens an edit cycle. The [`Edit`] guard creates, updates and
//!    destroys the model objects.
//! 5. `clap::bind`, `vst3::bind` or `au::bind` attaches a plug-in instance to the controller, which
//!    is how the edited sound is heard. See [`Roles`].
//! 6. While the song is open, call
//!    [`notify_model_updates`](DocumentController::notify_model_updates) now and then, and read
//!    [`events`](DocumentController::events) and
//!    [`take_notices`](DocumentController::take_notices).
//! 7. To save the song, [`store`](DocumentController::store) the plug-in's archive with it. To
//!    reopen it, build the model again and [`restore`](Edit::restore) the archive.
//! 8. [`DocumentController::close`] ends the document.
//!
//! # Which type?
//!
//! | To | Use |
//! |---|---|
//! | find out what a plug-in can do before loading a song into it | [`FactoryInfo`] |
//! | hand the plug-in samples | [`AudioAccess`] and [`AudioReader`] |
//! | tell the plug-in the song's tempo, bars, keys and chords | [`ContentAccess`] |
//! | read the notes or the tempo the plug-in found | [`DocumentController::content_reader`] |
//! | save and load the plug-in's edits | [`DocumentController::store`] and [`Edit::restore`] |
//! | choose the plug-in's analysis algorithm | [`DocumentController::processing_algorithms`] |
//! | play or show regions with a plug-in instance | [`PlaybackRenderer`], [`EditorRenderer`], [`EditorView`] |
//! | know how long a region sounds before and after itself | [`HeadTailTimes`] |
//! | use a plug-in that runs in another process | [`EventQueue`], [`ServiceFacts`], the `serde` feature |
//!
//! # Threads
//!
//! A *main thread* (ARA calls it the model thread) does all the editing. A
//! [`DocumentController`] stays on the thread that made it (it is `!Send`), and making one takes a
//! [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker), the proof of being there.
//!
//! An *audio thread* (or render thread) is the one that produces sound and must never wait. The
//! plug-in's calls back may arrive on any thread. One that names an object that no longer exists is
//! answered with a harmless value and counted in [`Counts`].
//!
//! ## Marking audio threads
//!
//! The crate knows an audio thread only by a mark: a
//! [`RealtimeScope`](tutti_rt_scope::RealtimeScope) entered on it. `tutti-clap`, `tutti-vst3` and
//! `tutti-au` enter one around every real-time call into a plug-in. **A thread that runs a
//! plug-in's processing by any other route must enter one itself:**
//!
//! ```
//! use tutti_ara::tutti_rt_scope::RealtimeScope;
//!
//! let _scope = RealtimeScope::enter();
//! assert!(RealtimeScope::is_inside());
//! ```
//!
//! Inside a scope, a `tutti_rt_lock` lock that is taken, or a `tutti_rt_scope::ControlDrop` that is
//! dropped, panics in a debug build. An allocation is not caught: that takes a global allocator
//! that asks [`is_inside`](tutti_rt_scope::RealtimeScope::is_inside) in `alloc` and `dealloc`.
//!
//! # Errors
//!
//! Calls return [`Error`], which has an [`ErrorKind`] to match on. A call the ARA rules forbid is
//! refused before the plug-in sees it, as with the [`Busy`](ErrorKind::Busy) above.
//!
//! # A plug-in in another process
//!
//! An application may run the plug-in in one process and keep its song in another. This crate then
//! runs on the plug-in's side, and the calls are sent to it:
//!
//! - The `serde` feature implements `Serialize` and `Deserialize` for the values that cross. A type
//!   with a rule is checked when it is read back. Properties and [`PersistentId`] borrow their
//!   strings from the input, so the format must be able to lend them.
//! - [`Edit::suspend`] and [`DocumentController::resume_edit`] keep an edit cycle open between
//!   messages.
//! - [`HostServices::facts`], [`audio_access`](HostServices::audio_access) and
//!   [`with_content`](HostServices::with_content) let the song's side say what it offers and answer
//!   questions. [`HostServicesBuilder::with_playback_notify`] tells the plug-in's side that a
//!   playback request waits.
//! - [`EventQueue`] queues the events that arrived, as a controller queues its own.
//! - [`AudioBuffers::from_f32`] and [`from_f64`](AudioBuffers::from_f64) call an [`AudioReader`] on
//!   your own memory.
//! - [`Error::new`] makes your own refusals.
//!
//! # Re-exported crates
//!
//! Items are named from the crate root. The exception is the code for each plug-in format, in the
//! modules `clap`, `vst3` and `au`.
//!
//! The crates whose types appear in this API are re-exported, so that you get the version this
//! crate is built with: [`tutti_units`] (quantities), [`tutti_music`] (`Note`, `TimeSignature`),
//! [`tutti_buffers`] (`ChannelCount`), [`rgb`] (colors), [`tutti_rt_main_thread`],
//! [`tutti_rt_scope`], [`tutti_ara_sys`] (the C types), and with their features `tutti_clap`,
//! `tutti_vst3` and `tutti_au`. `bitflags` is not re-exported: the flag types are used through
//! their own methods and the standard traits.
//!
//! ```
//! use tutti_ara::tutti_music::TimeSignature;
//! use tutti_ara::tutti_units::Seconds;
//! use tutti_ara::{rgb::RGB8, tutti_ara_sys::ARAFactory};
//! ```
//!
//! # Platform-specific behavior
//!
//! A 64-bit target is required: the build fails on any other. The `au` module exists on macOS only,
//! and works with version 2 Audio Units. Version 3 units carry ARA over a message channel, which
//! this crate does not support.
//!
//! # Safety
//!
//! Loading a plug-in runs its code. Every call of this crate can be made from safe Rust once a
//! [`Factory`] exists, but nothing here can make the plug-in's own code safe.
//!
//! # Crate features
//!
//! All are off by default.
//!
//! - `clap`: the `clap` module, to reach the ARA factory of a CLAP plug-in and bind an instance.
//! - `vst3`: the `vst3` module, the same for VST 3.
//! - `au`: the `au` module, the same for Audio Units, on macOS.
//! - `serde`: `Serialize` and `Deserialize` for the plain values.

#[cfg(not(target_pointer_width = "64"))]
compile_error!(
    "tutti-ara needs a 64-bit target: a host ref carries its kind in the top byte of a pointer-sized integer"
);

mod algorithms;
mod archive;
mod assertion;
mod audio;
mod content;
mod controller;
mod controller_state;
mod counts;
mod error;
mod events;
mod factory;
mod head_tail;
mod host;
mod host_content;
mod license;
mod model;
mod playback;
mod properties;
mod registry;
#[cfg_attr(
    not(any(
        feature = "clap",
        feature = "vst3",
        all(feature = "au", target_os = "macos")
    )),
    allow(
        dead_code,
        reason = "only the format glue modules bind an instance and build a playback renderer"
    )
)]
mod roles;
#[cfg(all(test, feature = "serde"))]
mod serde_tests;
mod slot;
mod table;
mod value;

#[cfg(all(feature = "au", target_os = "macos"))]
pub mod au;
#[cfg(feature = "clap")]
pub mod clap;
#[cfg(feature = "vst3")]
pub mod vst3;

pub use algorithms::{AlgorithmIndex, AlgorithmProperties, ProcessingAlgorithms};
pub use archive::{ArchiveInfo, ChunkInfo, RestoreFilter, StoreFilter};
pub use assertion::{AssertCounts, AssertMode, Assertion};
pub use audio::{
    AudioAccess, AudioBuffers, AudioReader, ChannelLengthError, ReadError, ReadFailure,
    ReaderFormat,
};
pub use content::{
    Availability, BarSignature, Chord, ContentEvent, ContentGrade, ContentReader, ContentTarget,
    KeySignature, Note, TempoEntry, Tuning,
};
pub use controller::{DocumentController, Edit};
pub use counts::{Counts, thread_realtime_reads};
pub use error::{CloseError, CreateError, Error, ErrorKind, UnknownValue};
pub use events::{
    AnalysisNotice, Event, EventQueue, Events, MAX_READ_FAILURES, ModelUpdate, Notices,
};
pub use factory::{Companion, Factory, FactoryInfo, Initialized, KeepAlive};
pub use head_tail::{HeadTail, HeadTailTimes};
pub use host::{HostServices, HostServicesBuilder, ServiceFacts};
pub use host_content::{
    ContentAccess, HostContentEvent, HostContentRequest, HostContentSource, HostContentSubject,
};
pub use playback::PlaybackRequest;
pub use properties::{
    AudioModificationProperties, AudioSourceProperties, DocumentProperties,
    MusicalContextProperties, PlaybackRegionProperties, RegionSequenceProperties,
};
pub use rgb;
pub use roles::{
    EditorRenderer, EditorView, ExtensionInstance, PlaybackRenderer, Roles, ViewSelection,
};
pub use tutti_ara_sys;
#[cfg(all(feature = "au", target_os = "macos"))]
pub use tutti_au;
pub use tutti_buffers;
#[cfg(feature = "clap")]
pub use tutti_clap;
pub use tutti_music;
pub use tutti_rt_main_thread;
pub use tutti_rt_scope;
pub use tutti_units;
#[cfg(feature = "vst3")]
pub use tutti_vst3;
pub use value::{
    AnalysisState, AudioModificationId, AudioSourceId, ChannelArrangement, ClapAmbisonic,
    ContentTypeId, ContentUpdateFlags, Generation, InvalidAmbisonic, ModificationTime,
    MusicalContextId, PersistentId, PersistentIdBuf, PersistentIdError, PlaybackRegionId,
    PlaybackTime, RegionSequenceId, TimeRange, TransformationFlags,
};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

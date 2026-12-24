//! A safe Rust host binding to ARA 2.3 (Audio Random Access): the document controller, its model and the
//! interfaces the plug-in calls back. The core modules depend on no plug-in format crate.
//!
//! "ARA Audio Random Access" is a registered trademark of Celemony Software GmbH. This crate is a binding to
//! that API: it is not made, endorsed or certified by Celemony Software GmbH, and says nothing about whether
//! software built on it is compatible with ARA plug-ins.
//!
//! Every item is named from the crate root except the format glue, which lives in the public modules `clap`,
//! `vst3` and `au` (each behind its feature, `au` on macOS alone), the format namespaces, like `std::os::unix`.
//!
//! ARA lets a host share its document with a plug-in: the host mirrors its arrangement (musical contexts,
//! region sequences, audio sources, audio modifications, playback regions) into the plug-in's **document
//! controller**, answers the plug-in's calls for audio and archives, and binds plug-in instances to the
//! controller. This crate is the host side of that, in the style of `tutti-clap`. The core modules depend on no
//! plug-in format crate: where ARA's own header names a companion API ([`Companion`], the
//! [`ChannelArrangement`] data types, which are `ARAInterface.h`'s) they say so, and how a CLAP plug-in, a
//! VST 3 plug-in or an Audio Unit reaches its factory and is bound is the glue of the `clap`, `vst3` and `au` cargo
//! features (the modules of those names, each over its one format crate).
//!
//! # The path of an app
//!
//! 1. The glue gives the [`Factory`] of a loaded plug-in (`clap::factory`, `vst3::factory`, `au::factory`, or
//!    a CLAP or VST 3 library's `factories`); the one `unsafe` way to make one is [`Factory::from_raw`].
//! 2. [`Factory::initialize`] picks the newest [`Generation`] both sides speak and gives an [`Initialized`].
//! 3. [`Initialized::create_controller`] makes a [`DocumentController`] from [`HostServices`] and the
//!    [`DocumentProperties`].
//! 4. [`DocumentController::edit`] opens an edit cycle; the [`Edit`] guard has the model calls (create, update
//!    and destroy of each object kind) and ends the cycle when it is dropped. [`Edit::finish`] also calls
//!    `notifyModelUpdates`.
//! 5. The app calls [`DocumentController::notify_model_updates`] periodically and drains
//!    [`take_notices`](DocumentController::take_notices) and [`events`](DocumentController::events).
//! 6. [`DocumentController::close`] destroys the controller; the last [`Initialized`] clone's drop calls
//!    `uninitializeARA`.
//!
//! ```no_run
//! use tutti_ara::{
//!     AssertMode, AudioAccess, DocumentProperties, Factory, Generation, HostServices,
//!     MusicalContextId, MusicalContextProperties,
//! };
//! use tutti_rt_main_thread::MainThreadMarker;
//!
//! fn build(
//!     factory: &Factory,
//!     main: MainThreadMarker,
//!     audio: impl AudioAccess,
//! ) -> Result<(), tutti_ara::Error> {
//!     let init = factory.initialize(main, Generation::V2_3Final, AssertMode::Count)?;
//!     let services = HostServices::builder(audio).with_model_updates().build();
//!     let mut controller = init
//!         .create_controller(main, services, &DocumentProperties::new().with_name("song"))?;
//!     let mut edit = controller.edit()?;
//!     edit.create_musical_context(MusicalContextId::new(1), &MusicalContextProperties::new())?;
//!     edit.finish();
//!     for event in controller.events() {
//!         println!("{event:?}");
//!     }
//!     controller.close(main)?;
//!     Ok(())
//! }
//! ```
//!
//! # Threads
//!
//! The controller, its edit cycles and every model call belong to the model thread (the main thread): they
//! take a [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker) or hold one, and the handle is `!Send`.
//! The plug-in's callbacks may arrive on any thread; they find their controller by a generation-checked key
//! and answer a fallback (counted in [`Counts`]) for a ref that names nothing.
//!
//! # Errors
//!
//! Every fallible call returns [`Error`], with an [`ErrorKind`]. The binding's own refusals happen before the
//! plug-in is reached; see [Error details](#error-details).
//!
//! # Dependencies in the public API
//!
//! Every dependency crate whose types the API names is re-exported at the root, so an app gets the revision this
//! crate was built against: [`tutti_units`] (quantities), [`tutti_music`] (`Note`, `TimeSignature`),
//! [`tutti_rt_main_thread`] (`MainThreadMarker`), [`tutti_ara_sys`] (the `ARAFactory` of [`Factory::from_raw`]),
//! [`rgb`] (colors), [`tutti_buffers`] (`ChannelCount`), and `tutti_clap`, `tutti_vst3` and `tutti_au` with the
//! `clap`, `vst3` and `au` features (the plug-ins the glue binds). [`tutti_rt_scope`] is there for the app's own render threads (below). `bitflags` is not re-exported:
//! the flag types it generates are used through their own inherent methods and the standard traits.
//!
//! ```
//! use tutti_ara::tutti_music::TimeSignature;
//! use tutti_ara::tutti_rt_main_thread::MainThreadMarker;
//! use tutti_ara::tutti_rt_scope::RealtimeScope;
//! use tutti_ara::tutti_units::Seconds;
//! use tutti_ara::{rgb::RGB8, tutti_ara_sys::ARAFactory};
//! let _scope = RealtimeScope::enter();
//! assert!(RealtimeScope::is_inside());
//! ```
//!
//! # Plug-in instances and realtime threads
//!
//! `clap::bind`, `vst3::bind` and `au::bind` (the glue) bind a plug-in instance and give an [`ExtensionInstance`] with its [`Roles`]:
//! the [`PlaybackRenderer`], [`EditorRenderer`] and [`EditorView`] views (see [`Roles`]). A
//! render thread asks for a region's head and tail time through a [`HeadTailTimes`] handle, which takes no lock
//! and allocates nothing.
//!
//! **The format crates enter a [`RealtimeScope`](tutti_rt_scope::RealtimeScope) around every audio-thread call
//! they make into a plug-in that renders in real time** (`tutti-clap`'s `AudioThread`, `tutti-vst3`'s and `tutti-au`'s
//! `Processor`). What the scope catches: a
//! `tutti_rt_lock` lock taken inside it and the drop of a `tutti_rt_scope::ControlDrop` both panic in a debug
//! build, and a host callback checks [`RealtimeScope::is_inside`](tutti_rt_scope::RealtimeScope::is_inside)
//! before it looks anything up, so the render-thread calls of this crate take no lock. The scope does **not**
//! catch an allocation: only a checking global allocator does, one that asks `is_inside` in `alloc` and
//! `dealloc` (this crate's tests install one; an app may). [`Counts`]' render-thread fields (`realtime_reads`,
//! `realtime_requests`) count what the plug-in asks of this crate from such a thread. A thread the app runs a
//! plug-in's processing on outside the bindings' calls must mark itself with a scope.
#![doc = include_str!("../docs/reference.md")]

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

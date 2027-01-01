#![cfg_attr(docsrs, feature(doc_cfg))]
//! Loads VST® 3 audio plugins and runs audio through them, from safe Rust.
//!
//! A *plugin* is a piece of audio software, such as a reverb or a synthesizer, that other programs
//! can load. VST 3 is one format for such plugins. The program that loads and runs them is the
//! *host*, and this crate is for writing hosts. A plugin ships as a `.vst3` *bundle* (a folder) or
//! library file, called a *module*. VST is a registered trademark of Steinberg Media Technologies
//! GmbH. The crate binds the SDK 3.8.0.
//!
//! You can list the plugins in a module, create one, and feed it *blocks* (short chunks) of audio,
//! notes and knob movements. You can also read its parameters, save its state, open its editor
//! window and react to what it asks of you.
//!
//! The crate does only what you call. It starts no thread, runs no event loop, scans no folder,
//! saves nothing to disk and opens no audio device. It does not help you write a plugin.
//!
//! # Examples
//!
//! Load an effect, run two blocks of a sine wave through it and shut it down. One thread plays both
//! the main thread and the audio thread, as when rendering to a file. For a real-time host, with
//! the audio on its own thread, see [`Processor`].
//!
//! ```
//! use tutti_vst3::{
//!     AudioBufferMut, AudioInput, BlockCapacity, Direction, Host, Module, ParamPoint, ParamQueue,
//!     Process, ProcessSetup,
//!     tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut},
//!     tutti_param::ParamId,
//!     tutti_rt_main_thread::MainThreadMarker,
//!     tutti_units::{Normalized, SampleRate, Samples},
//! };
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # // The test plugin of this repository has a known gain. Its library must be built before the
//! # // doctests run. The block's gain follows the parameter changes given to `process`.
//! # let path = tutti_vst3_test_plugin::library_path();
//! // 1. Open the module (a `.vst3` bundle or a library file) and take its factory.
//! //    Opening runs the plugin's code: see "Safety" below.
//! let main = MainThreadMarker::new().ok_or("not on the main thread")?;
//! let module = Module::open(main, path)?;
//! let factory = module.factory(main);
//!
//! // 2. Pick a class (one kind of plugin in the module). One that cannot be read is skipped.
//! let class = factory
//!     .class_infos()?
//!     .filter_map(Result::ok)
//!     .find(|class| class.is_effect())
//!     .ok_or("no effect")?;
//!
//! // 3. Describe your program, and create the plugin with it.
//! let host = Host::new(main, "my host")?;
//! let plugin = factory.create_plugin(&host, &class.id)?;
//!
//! // 4. Set it up, then activate it. This gives the handle for the main thread and the
//! //    `Processor` for the audio thread.
//! const BLOCK: usize = 64;
//! let setup = ProcessSetup::new(
//!     MaxBlock::new(Samples::new(BLOCK)).ok_or("block")?,
//!     SampleRate::new(48_000.0).ok_or("rate")?,
//! );
//! let mut plugin = plugin.setup_processing::<f32>(setup)?;
//! plugin.activate_default_buses()?; // the inputs and outputs the plugin marks as on by default
//! let (mut plugin, mut processor) =
//!     plugin.activate(BlockCapacity::default(), BlockCapacity::default())?;
//!
//! // 5. A block has one buffer for each active audio bus (a group of channels). The test
//! //    effect has a stereo input, a mono side input that stays off, and a stereo output.
//! let layout = plugin.bus_layout();
//! assert_eq!(layout.active_audio(Direction::Input).collect::<Vec<_>>(), [ChannelCount::STEREO]);
//! assert_eq!(layout.active_audio(Direction::Output).collect::<Vec<_>>(), [ChannelCount::STEREO]);
//!
//! // 6. Take the audio-thread role on this thread, and process blocks. The plugin is borrowed
//! //    until the role ends, and comes back beside it as `active`.
//! let (mut audio, active) = plugin.enter_on_main_thread(&mut processor)?;
//! let mut processing = audio.start_processing()?;
//! let sine: Vec<f32> = (0..2 * BLOCK).map(|i| ((i % BLOCK) as f32 * 0.05).sin()).collect();
//! let mut out = vec![0.0f32; 2 * BLOCK];
//! let peak_of = |data: &[f32]| data.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
//! for block in 0..2 {
//!     // In the second block, turn the gain knob (parameter 7, from 0 to 1) to 0.25,
//!     // which for this plugin is a gain of 0.5.
//!     let points = [ParamPoint::new(Samples::new(0), Normalized::new(0.25).ok_or("value")?)];
//!     let queues = [ParamQueue::new(ParamId::new(7), &points)];
//!     let changes = if block == 1 { &queues[..] } else { &[] };
//!
//!     let input = [AudioInput::from(Planes::new(&sine, ChannelCount::STEREO)?)];
//!     let mut output = [AudioBufferMut::from(PlanesMut::new(&mut out, ChannelCount::STEREO)?)];
//!     processing.process(
//!         Process::<f32>::new(Samples::new(BLOCK))
//!             .audio_inputs(&input)
//!             .audio_outputs(&mut output)
//!             .in_changes(changes),
//!     )?;
//!
//!     // 7. After a call into the plugin, read what it asked of you.
//!     let _notices = active.take_notices();
//!     active.host_events().for_each(drop);
//!
//!     let expected = peak_of(&sine) * if block == 1 { 0.5 } else { 1.0 };
//!     println!("block {block}: peak {}", peak_of(&out));
//!     # assert!((peak_of(&out) - expected).abs() < 1e-4, "the test plugin's gain is 1.0, then 0.5");
//! }
//!
//! // 8. Release the role, deactivate and close. Dropping the plugin does the same, but
//! //    these calls say what went wrong.
//! audio.stop_processing()?;
//! drop(audio);
//! let stopped = plugin.deactivate()?;
//! assert!(stopped.refused.is_none(), "the plugin accepted setActive(false)");
//! stopped.plugin.close()?;
//! # Ok(())
//! # }
//! ```
//!
//! Complete programs that take the path of any module:
//! [`vst3_list_plugins.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/vst3_list_plugins.rs),
//! [`vst3_offline_render.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/vst3_offline_render.rs)
//! and, with two threads,
//! [`vst3_realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/vst3_realtime_host.rs).
//!
//! # The life of a plugin
//!
//! 1. [`Module::open`] loads a module, and [`Module::factory`] gets its [`Factory`].
//! 2. [`Factory::class_infos`] lists the classes; [`Factory::create_plugin`] creates one, as a
//!    [`Plugin<Inactive>`](Plugin).
//! 3. [`setup_processing`](Plugin::setup_processing) gives it the sample rate and block size. It
//!    is then a [`Plugin<SetUp>`](Plugin).
//! 4. Choose the buses, for instance with
//!    [`activate_default_buses`](Plugin::activate_default_buses).
//! 5. [`activate`](Plugin::activate) gives a [`Plugin<Active>`](Plugin) and a [`Processor`].
//! 6. On the audio thread, [`Processor::enter`] gives an [`AudioThread`] for one block, and
//!    [`process`](Processing::process) runs it.
//! 7. [`deactivate`](Plugin::deactivate), then [`close`](Plugin::close) or drop.
//!
//! A call that does not fit the plugin's state does not compile. See [`Plugin`].
//!
//! # Threads
//!
//! VST 3 marks each call as for the UI thread, the processing thread or any thread. The types
//! follow it.
//!
//! - The *main thread* has [`Host`], [`Plugin`], its views and errors that give a plugin back.
//!   They are `!Send` and `!Sync`.
//! - The *audio thread* (the one your sound driver calls, which must never wait) has the
//!   [`Processor`], which is `Send` and `Sync`, and the [`AudioThread`] it gives out, which is
//!   neither. A [`Process`], an [`OutEvents`] and a [`DataJob`] are `Send` but not `Sync`.
//! - Any thread may have a [`Module`], an [`Error`], [`Edits`] and plain data such as events and
//!   ids.
//! - [`Module::open`], [`Module::factory`] and [`Host::new`] take a marker of the main thread.
//!   Every other main-thread call goes through a value made with them.
//!
//! A [`Factory`] and its [`ClassInfos`] walk stay on the main thread.
//!
//! To show that you are on the main thread, make a
//! [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker) there (`new` returns `None` on any
//! other thread). A plugin hosted inside
//! another application, or a test harness that runs tests on threads it spawned, uses the
//! `unsafe` `new_unchecked`, and that thread then counts as the main thread while the marker lives.
//! The binding's main-thread checks compare the calling thread with the one that made the marker.
//!
//! While the audio thread is inside a block, the main thread keeps working. See
//! [`Plugin`](Plugin#while-the-audio-thread-is-processing). Which threads a plugin may call *you*
//! from is under [`Host`](Host#which-threads-a-plugin-may-call-from).
//!
//! # Which type?
//!
//! To find and load plugins:
//!
//! - The folders to search: [`search_paths`] with a [`SearchEnv`].
//! - The file inside a bundle: [`module_binary`].
//! - A bundle's plugins without loading it: the `moduleinfo` module (feature `moduleinfo`).
//!
//! To run audio:
//!
//! - The blocks and their audio: [`Process`], [`AudioInput`] and [`AudioBufferMut`].
//! - Which buses a plugin has: [`Plugin::buses`] and [`BusLayout`].
//! - Notes and other events: [`Event`], and [`OutEvents`] for the plugin's own.
//! - Knob movements: [`ParamQueue`] and [`OutChanges`].
//! - Tempo and position: [`Transport`].
//!
//! To work with a plugin:
//!
//! | What a user notices | Accessor or call | Type |
//! |---|---|---|
//! | Knobs and switches | [`Plugin::params`] | [`PluginParams`] |
//! | Settings saved with a project | [`Plugin::state`] | [`PluginState`] |
//! | Preset files (`.vstpreset`) | [`preset_folders`] | [`PresetFile`] |
//! | The plugin's window | [`Plugin::gui`] | [`PluginGui`] |
//! | What the plugin asks of you | [`Plugin::take_notices`], [`Plugin::host_events`], [`Plugin::take_edits`] | [`Notices`], [`HostEvent`] |
//! | Groups of parameters and built-in programs | [`Plugin::units`] | [`PluginUnits`] |
//! | Changing one sounding note | [`Plugin::note_expressions`] | [`PluginNoteExpressions`] |
//! | A MIDI knob moving a parameter | [`Plugin::midi_mapping`] | [`PluginMidiMapping`] |
//! | A menu on right click | [`Plugin::run_menu_item`] | [`HostContextMenu`] |
//!
//! # Conventions
//!
//! - A quantity has a unit type where `tutti_units` has one, such as
//!   [`Samples`](tutti_units::Samples) or [`Normalized`](tutti_units::Normalized).
//!   A field with no unit stays a bare number.
//! - A class has a [`ClassId`], an interface an [`InterfaceId`], a unit a [`UnitId`] and a program
//!   list a [`ProgramListId`]. A parameter's id is the shared `tutti_param::ParamId`.
//! - `new` on a range-checked type returns `Option` (or `Result`), so an id VST 3 reserves is
//!   refused. A set of bits has `from_bits` and `bits`, and a byte id `from_bytes` and `to_bytes`.
//! - A `with_` method sets a value on a builder. A record whose fields VST 3 may extend is
//!   `#[non_exhaustive]`, so a new field is not a breaking change.
//! - A list a plugin reports is an `ExactSizeIterator` and `FusedIterator`. Each item is a call
//!   into the plugin, and an `Err` item does not end the walk. [`DataQueues`], whose length is not
//!   known ahead, is neither.
//!
//! # Errors
//!
//! Every call that can fail returns an [`Error`]. Match on its [`ErrorKind`] to decide what to do,
//! and print it for people: the text names the call that failed.
//!
//! A call that takes a plugin by value and fails gives it back inside a [`Failed`], so no error
//! loses the plugin. See [`Failed`] for how it works with `?`.
//!
//! What the binding refuses or drops without returning an error is counted: see [`Counts`] and
//! [`ProcessorCounts`].
//!
//! # Platform-specific behavior
//!
//! - The run loop (timers and file descriptors a plugin registers) exists on Linux only.
//! - A plugin's editor is embedded in an X11 window on Linux. A Wayland window is refused with
//!   [`ErrorKind::Unsupported`].
//! - The module's entry hook and the layout of a bundle differ by system: see [`Module::open`]
//!   and [`module_binary`].
//!
//! # Safety
//!
//! A plugin is native code in your process. Loading a module runs its code, and a faulty plugin can
//! crash, hang or corrupt the host. [`Module::open`] is a safe function on the understanding that
//! you choose which files to open, as when running a program. To survive a bad plugin, run it in a
//! process of its own, which this crate does not do.
//!
//! What a plugin can get wrong through the VST 3 interface is checked, and gives an error rather
//! than undefined behavior:
//!
//! - every argument of `setup_processing`, `activate` and `process`, against what the plugin
//!   declared, *before* the plugin is called;
//! - every string, count and pointer the plugin returns. Text is never repaired, a string from a
//!   fixed array is read no further than the array, and a value out of range is
//!   [`ErrorKind::Malformed`];
//! - the thread of every callback from the plugin, with a panic guard around each;
//! - the objects lent to a plugin, which are never freed while its module has a user, and never
//!   while the plugin holds a count on them
//!   ([`Counts`](Counts#objects-lent-to-a-plugin)).
//!
//! The crate has no safe method on the bare pointers of [`Plugin::raw_component_interface`],
//! [`Factory::raw_create_instance`] and [`Module::raw_factory`]. Using them is your `unsafe`.
//! [`Plugin::raw_plugin`] is `unsafe` itself, because a call through it can change the plugin
//! behind the binding's back.
//!
//! The crate cannot make your app do its part. A command you do not read is lost when the queue
//! fills, and an interface you offer and do not serve breaks a promise to the plugin
//! ([`Notices`]).
//!
//! # Types from other crates
//!
//! Every crate whose types appear in this API is re-exported at the root. Write
//! `tutti_vst3::tutti_units::Samples` to get the version this crate was built with.
//!
//! | Type | Crate | Made with |
//! |---|---|---|
//! | `SampleRate`, `Samples`, `ParamId`, `Normalized`, `Latency` | [`tutti_units`] | `SampleRate::new(48_000.0)`, `Samples::new(64)`, `Normalized::new(0.5)` |
//! | `MaxBlock`, `ChannelCount`, `Planes`, `PlanesMut` | [`tutti_buffers`] | `MaxBlock::new(Samples::new(512))`, `PlanesMut::new(&mut data, channels)` |
//! | `Events`, `Timed` | [`tutti_events`] | `Events::new(&events, block_length)` |
//! | `NoteNumber`, `MidiChannel` | [`tutti_midi1`] | `NoteNumber::new(60)` |
//! | `MainThreadMarker` | [`tutti_rt_main_thread`] | `MainThreadMarker::new()` |
//!
//! *Planar* audio, as `Planes` has it, is each channel's samples in turn, back to back. The others
//! are [`tutti_param`], [`keyboard_types`] (keys sent to an editor), [`raw_window_handle`] (the
//! window an editor goes into) and [`rgb`] (a channel's color). `bitflags` is not re-exported.
//!
//! These crates are before version 1.0: `rgb` 0.8, `raw-window-handle` 0.6, `keyboard-types` 0.8
//! and the `tutti_*` crates (pinned by git revision). Any may break in a minor release, and so may
//! this crate where it exposes them. A breaking change in one of them is a breaking release of
//! `tutti-vst3`.
//!
//! # Crate features
//!
//! No feature is on by default.
//!
//! - **`serde`**: `Serialize` and `Deserialize` for the plain data types, such as ids, flags and
//!   [`ClassInfo`]. A range-checked value is read through its `new`.
//! - **`moduleinfo`**: the `moduleinfo` module, which reads a bundle's `moduleinfo.json`, and
//!   `Module::compatibility`. It adds no dependency.
//! - **`representation`**: `Representation`, the XML a plugin writes for a remote control. It adds
//!   the `quick-xml` crate.
//!
//! The crate needs `std`.
//!
// `moduleinfo` is a feature and `compat` is not: `compat` is part of the SDK's own interface set
// (`IPluginCompatibility`), which any host that loads a module may need, while `moduleinfo` is a second way to
// list classes that a host opts into, with a JSON5 reader of its own to compile.
pub use keyboard_types;
pub use raw_window_handle;
pub use rgb;
pub use tutti_buffers;
pub use tutti_events;
pub use tutti_midi1;
pub use tutti_param;
pub use tutti_rt_main_thread;
pub use tutti_units;

mod callbacks;
mod exchange;
mod frame;
// The run loop as the host's objects keep it: real on Linux, empty types elsewhere.
#[cfg_attr(target_os = "linux", path = "host_run_loop/linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "host_run_loop/other.rs")]
mod host_run_loop;
mod host_state;
mod keys;
mod main_cell;
mod menu;
mod notifier;
mod objects;
mod parking;
mod role_token;
mod text;
mod tresult;

pub mod function_name;
pub mod musical_character;
pub mod musical_instrument;
pub mod musical_style;
pub mod plug_type;
pub mod preset_attribute;

mod audio_buffer;
mod bus;
mod compat;
mod error;
mod events;
mod ext;
mod factory;
mod host;
mod id;
mod module;
#[cfg(feature = "moduleinfo")]
mod moduleinfo;
mod param_changes;
mod plugin;
mod preset;
mod process;
mod search;
mod speakers;
mod stream;

pub use audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput, SilenceFlags};
pub use bus::{
    AudioBusLayout, BusInfo, BusLayout, BusType, Direction, IoMode, MediaType, ProposalReply,
    RoutingInfo,
};
pub use compat::PluginCompatibility;
pub use events::{
    BlockCapacity, BusChannel, ChordEvent, ChordMask, DataKind, Event, EventBody, EventCapacity,
    ExpressionOutOfRange, ExpressionPan, ExpressionTuning, ExpressionVolume, FrameRate,
    LegacyMidiCcOut, LoopRange, NoteExpression, NoteExpressionTypeId, NoteId, NoteOff, NoteOn,
    PolyPressure, ScaleEvent, SignatureNumber, Smpte, TimeSignature, Transport, TransportChord,
    Tuning,
};
pub use ext::automation_state::PluginAutomationState;
pub use ext::channel_context::{ChannelContext, ChannelPluginLocation, PluginChannelContext};
pub use ext::context_menu::{
    ContextMenuItem, HostContextMenu, HostMenu, MAX_ITEMS, MAX_MENUS, Popup,
};
pub use ext::controller::{KnobMode, ParamInfo, PluginParams};
pub use ext::data_exchange::{
    DEFAULT_ALIGNMENT, DataDispatch, DataExchangeLimit, DataJob, DataQueueId, DataQueueInfo,
    DataQueues, MAX_ALIGNMENT, MAX_BLOCKS, MAX_QUEUES,
};
pub use ext::gui::{HostGui, PlatformType, PluginGui, ViewRect};
pub use ext::messaging::{AttributeIter, Attributes, Message, PluginMessaging, Side, Value};
pub use ext::midi_mapping::{
    CtrlNumber, MappingKind, Midi1Assignment, Midi1Assignments, Midi2Assignment, Midi2Assignments,
    Midi2Controller, PluginMidiLearn, PluginMidiMapping,
};
pub use ext::note_expression::{
    KeyswitchInfo, KeyswitchType, NoteExpressionInfo, PhysicalUiMapping, PhysicalUiType,
    PluginKeyswitches, PluginNoteExpressions, PluginPhysicalUi, ValueDescription,
};
pub use ext::param_names::{PluginParamFunction, PluginRemapParam};
pub use ext::prefetch::{PluginPrefetchable, Prefetchable};
#[cfg(feature = "representation")]
pub use ext::representation::{
    LayerKind, Representation, RepresentationCell, RepresentationLayer, RepresentationPage,
};
pub use ext::representation::{MAX_FIELD_LEN, PluginXmlRepresentation, RepresentationInfo};
#[cfg(target_os = "linux")]
pub use ext::run_loop::{FdIter, Fds, RunLoop, Timer, TimerIter, Timers};
pub use ext::state::{MAX_BLOB_LEN, PluginState, StateContext, StateType};
pub use ext::unit::{
    PluginProgramData, PluginUnitData, PluginUnits, ProgramInfo, ProgramListInfo, UnitInfo,
    UnitTree,
};
pub use factory::{Cardinality, Category, ClassInfo, Factory, FactoryInfo, InfoSource};
pub use host::{
    DEFAULT_COMMAND_CAPACITY, DEFAULT_EDIT_CAPACITY, Host, HostEvent, Notices, ProgressKind,
    system_time,
};
pub use id::{ClassId, InterfaceId, ParseIdError, ProgramListId, SpeakerMask, UnitId, inline_uid};
pub use module::Module;
pub use module::bundle::{
    bundle_architecture, bundle_architectures, module_binary, module_binary_candidates,
    module_binary_for, module_info_path,
};
#[cfg(feature = "moduleinfo")]
pub use moduleinfo::{
    Compatibility, ModuleClass, ModuleInfo, ModuleInfoError, ModuleInfoErrorKind, ScaleFactor,
    Snapshot,
};
pub use param_changes::{ChangeCapacity, ParamPoint, ParamQueue};
pub use plugin::{
    Active, Audio, AudioThread, Counts, Deactivated, Edits, Inactive, InstanceId, Main, Plugin,
    PluginClosed, PreActive, Processing, Processor, ProcessorCounts, RawInterface, SetUp, State,
};
pub use preset::{PresetFile, PresetProgramData};
pub use process::{
    OutChanges, OutChangesIter, OutEvents, OutEventsIter, Process, ProcessMode, ProcessSetup, Tail,
};
pub use search::{
    BUNDLE_EXTENSION, Level, Os, SearchEnv, SearchPath, preset_folder_name, preset_folders,
    search_paths,
};
pub use speakers::TryFromChannelMapError;

pub use bus::BusFlags;
pub use error::{Error, ErrorKind, Failed};
pub use events::{ContextRequirements, EventFlags};
pub use ext::automation_state::AutomationState;
pub use ext::context_menu::ItemFlags;
pub use ext::controller::{ParamFlags, ParamInfos};
pub use ext::note_expression::{Expressions, Keyswitches, NoteExpressionFlags};
pub use ext::unit::{ProgramLists, Programs, Units};
pub use factory::{ClassFlags, ClassInfos, FactoryFlags};
pub use host::{Changed, HostExtensions, RestartFlags};
pub use plugin::Buses;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

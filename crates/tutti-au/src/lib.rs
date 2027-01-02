//! Find, load and play Apple's Audio Unit plugins on macOS.
// What follows is dropped with the crate on another system, examples included.
#![cfg(target_os = "macos")]
//!
//! A *plugin* is an instrument or an effect that runs inside another program, the *host*. This
//! crate is for writing the host. Audio Units are Apple's plugin format, and Apple's word for one
//! plugin on the system is a *unit*.
//!
//! With it you can list the units of a Mac, load one, send it audio, notes and parameter changes,
//! show its window and save its settings. A *parameter* is one setting of a plugin, such as the mix
//! of a delay.
//!
//! The crate keeps Apple's names, without their prefixes, and writes Apple's threading rules as
//! types. It starts no thread, opens no audio device and logs nothing.
//!
//! # Examples
//!
//! Audio goes through a plugin one *block* at a time: a short run of *frames*, where a frame is one
//! sample for each channel. This loads Apple's delay effect and plays one block through it:
//!
//! ```
//! use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
//! use tutti_au::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
//! use tutti_au::tutti_units::{Frame, SampleRate, Samples};
//! use tutti_au::{AudioBufferMut, Component, ComponentId, FourCc, Host, Process, component_type};
//! # use tutti_au::tutti_rt_main_thread::MainThreadMarker;
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let main = MainThreadMarker::new().ok_or("not the main thread")?;
//!
//! // 1. Find a unit in the system's registry, by its three codes.
//! let component = Component::find(ComponentId {
//!     kind: component_type::EFFECT,
//!     subtype: FourCc::new(*b"dely"),
//!     manufacturer: FourCc::new(*b"appl"),
//! })
//! .ok_or("the unit is not installed")?;
//!
//! // 2. Instantiate it. The system answers in its own time, for some units only while the main
//! //    thread's run loop turns. An app that runs one asks again when `Host::with_notify` wakes
//! //    it; this program turns it here.
//! let mut instantiation = component.instantiate(&Host::new(main));
//! let plugin = loop {
//!     match instantiation.try_take() {
//!         Some(plugin) => break plugin?,
//!         // SAFETY: the run loop's mode is a constant the system defines.
//!         None => CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.01, true),
//!     };
//! };
//!
//! // 3. Enable the inputs that will be used, then activate: this gives the processor for the audio
//! //    thread.
//! for mut bus in plugin.input_buses().iter() {
//!     bus.set_enabled(true);
//! }
//! let block = Samples::new(512);
//! let rate = SampleRate::new(48_000.0).ok_or("a rate")?;
//! let (plugin, mut processor) = plugin.activate(rate, MaxBlock::new(block).ok_or("a block")?)?;
//!
//! // 4. Render.
//! let input = vec![0.25; 2 * 512];
//! let mut output = vec![0.0; 2 * 512];
//! processor.process(
//!     Process::new(block, Frame::new(0))
//!         .audio_inputs(&[Planes::new(&input, ChannelCount::STEREO)?])
//!         .audio_outputs(&mut [AudioBufferMut::from(PlanesMut::new(
//!             &mut output,
//!             ChannelCount::STEREO,
//!         )?)]),
//! )?;
//! assert!(output.iter().any(|&sample| sample != 0.0));
//!
//! // 5. Deactivate, or drop the plugin, which does the same.
//! let plugin = plugin.deactivate();
//! # Ok(())
//! # }
//! ```
//!
//! A block also takes parameter changes and notes, each at a frame of its own. This one turns the
//! delay's mix all the way up at frame 100:
//!
//! ```
//! use tutti_au::tutti_events::{Events, Timed};
//! use tutti_au::tutti_units::Samples;
//! use tutti_au::{Event, OutEvents, ParameterEvent};
//! # use tutti_au::tutti_buffers::MaxBlock;
//! # use tutti_au::tutti_units::{Frame, SampleRate};
//! # use tutti_au::{Component, ComponentId, FourCc, Host, Process, component_type};
//! # use tutti_au::tutti_rt_main_thread::MainThreadMarker;
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let main = MainThreadMarker::new().ok_or("not the main thread")?;
//! # let component = Component::find(ComponentId {
//! #     kind: component_type::EFFECT,
//! #     subtype: FourCc::new(*b"dely"),
//! #     manufacturer: FourCc::new(*b"appl"),
//! # }).ok_or("the unit is not installed")?;
//! # let mut instantiation = component.instantiate(&Host::new(main));
//! # let plugin = loop {
//! #     match instantiation.try_take() {
//! #         Some(plugin) => break plugin?,
//! #         None => std::thread::yield_now(),
//! #     }
//! # };
//!
//! // A project saves the key path. An event names the parameter by its address.
//! let parameters = plugin.parameters();
//! let mix = parameters.iter().find(|p| p.key_path() == "global.0").ok_or("a mix")?;
//! let change = ParameterEvent {
//!     address: mix.address(),
//!     value: mix.max_value(),
//!     ramp: Samples::ZERO,
//! };
//!
//! // These go to `Process::in_events` and `Process::out_events`.
//! let block = Samples::new(512);
//! let changes = [Timed::new(Samples::new(100), Event::from(change))];
//! let in_events = Events::new(&changes, block)?;
//! let mut out_events = OutEvents::with_capacity(64); // for the MIDI the unit sends
//! # for mut bus in plugin.input_buses().iter() { bus.set_enabled(true); }
//! # let rate = SampleRate::new(48_000.0).ok_or("a rate")?;
//! # let (_plugin, mut processor) = plugin.activate(rate, MaxBlock::new(block).ok_or("a block")?)?;
//! # let silence = tutti_au::tutti_buffers::Planes::new(&[], tutti_au::tutti_buffers::ChannelCount::EMPTY)?;
//! # let mut output = vec![0.0; 2 * 512];
//! # let output = tutti_au::tutti_buffers::PlanesMut::new(&mut output, tutti_au::tutti_buffers::ChannelCount::STEREO)?;
//! # processor.process(Process::new(block, Frame::new(0)).audio_inputs(&[silence])
//! #     .audio_outputs(&mut [output.into()]).in_events(in_events).out_events(&mut out_events))?;
//! # Ok(())
//! # }
//! ```
//!
//! # The life of a plugin
//!
//! 1. [`Component::all`] lists the units the system knows, and [`Component::find`] finds one. A
//!    [`Component`] is an entry in that list: no plugin code has been loaded yet.
//! 2. [`Component::instantiate`] starts making a plugin, and [`Instantiation::try_take`] gives it
//!    once it is there. [`Component::instantiate_in`] also says which [process](AudioUnitProcess)
//!    is wanted for it.
//! 3. The new [`Plugin`] is [`Inactive`]. Its [buses](Buses) can be set up: a *bus* is one input or
//!    output, such as a stereo pair.
//! 4. [`Plugin::activate`] prepares it to render and gives a [`Processor`].
//! 5. [`Processor::process`] renders one block, given as a [`Process`].
//! 6. [`Plugin::deactivate`], or dropping the plugin, ends this.
//!
//! # Threads
//!
//! The *main thread* is the one that started the program and runs the user interface. The *audio
//! thread* is the one that renders, and it must never wait.
//!
//! | Thread | Types |
//! |---|---|
//! | main | [`Host`], [`Instantiation`], [`Plugin`], [`Buses`], [`Bus`], [`Parameter`], [`ViewRequest`], [`View`]: none is `Send` |
//! | audio | [`Processor`], which is `Send`: move it to the thread that renders |
//! | any | [`Component`], [`Error`] and the plain values |
//!
//! [`Processor::process`] never waits. [`Plugin::deactivate`], and dropping an active plugin, wait
//! for the block the processor is rendering.
//!
//! # Which type?
//!
//! - To show the units of this Mac, use [`Component`] and its [`ComponentId`].
//! - To read and change settings while nothing plays, use [`Parameter`]. While audio renders, send
//!   [`ParameterEvent`]s.
//! - To send notes, use a [`MidiEvent`], and collect what the unit sends in [`OutEvents`].
//! - To save a plugin in a project, use [`Plugin::full_state_for_document`]. The *state* is all of
//!   its settings, as bytes.
//! - To offer ready-made sounds, use [`Preset`]: a named state.
//! - To tell a plugin where the song is, use [`MusicalContext`] and [`TransportState`].
//! - To show the plugin's own window, use [`Plugin::request_view`]. Your app must have its
//!   `NSApplication` for the window of a unit in another process.
//! - To learn what a plugin changed by itself, use [`Plugin::take_notices`] and
//!   [`Plugin::take_edits`].
//!
//! # Errors
//!
//! A call that can fail returns a [`Result`] with an [`Error`]. [`Error::kind`] says what sort of
//! failure it was, and [`Error::status`] gives Apple's code when there is one. A failed
//! [`Plugin::activate`] returns [`Failed`], which gives the plugin back.
//!
//! # Platform-specific behavior
//!
//! The crate is empty on every system but macOS.
//!
//! Audio Units come in two versions. Both are hosted through `AUAudioUnit`, as Apple's header
//! offers: there is one [`Plugin`], and which version a unit is shows only in its
//! [`ComponentFlags`].
//!
//! Left to the system, a version 2 unit usually runs in your program and a version 3 unit usually
//! in a process of its own. [`Component::instantiate_in`] asks for a separate process, and
//! [`Plugin::is_loaded_in_process`] tells where the unit is.
//!
//! These are not offered:
//!
//! - Units that open an audio device: `AUAudioUnit`'s hardware input and output.
//! - MIDI-CI profiles, message channels and `migrateFromPlugin`.
//! - The workgroup of a host's own render threads (`renderContextObserver`), for an app that
//!   renders on several.
//! - The MIDI protocol a unit asks for: each message is sent as it is, and the system translates
//!   it.
//!
//! # Safety
//!
//! Loading a plugin runs its code. The crate makes its own calls checkable from safe Rust, but it
//! cannot make a plugin's code safe: load only plugins you trust. The one `unsafe` method is
//! [`Plugin::v2_property`].
//!
//! # Crate features
//!
//! - `serde` (off by default): `Serialize` and `Deserialize` for the plain data types, such as ids,
//!   flags, events, presets and sizes.

mod buffer_list;
mod bus;
mod channel_layout;
mod component;
mod error;
mod events;
mod four_cc;
mod host;
mod host_blocks;
mod instantiation;
mod main_object;
mod notices;
mod parameter;
mod plugin;
mod preset;
mod process;
mod render_quality;
mod shared_unit;
mod state;
mod transport;
mod v2;
mod view;

pub use bus::{Bus, Buses};
pub use component::{Component, ComponentFlags, ComponentId, ComponentVersion, component_type};
pub use error::{Error, ErrorKind, Failed, Status};
pub use events::{Event, MidiEvent, OutEvents, ParameterAddress, ParameterEvent};
pub use four_cc::{FourCc, ParseFourCcError};
pub use host::{Host, InstanceId};
pub use instantiation::{AudioUnitProcess, Instantiation};
pub use notices::{Notices, ParameterEdit, ParameterEditKind};
pub use parameter::{DisplayScale, Parameter, ParameterFlags, ParameterUnit};
pub use plugin::{Active, ChannelCapability, Counts, Inactive, Plugin, State};
pub use preset::Preset;
pub use process::{AudioBufferMut, Process, Processor};
pub use render_quality::RenderQuality;
pub use transport::{MusicalContext, TransportFlags, TransportState};
pub use view::{View, ViewConfiguration, ViewRequest, ViewSize};
pub use {tutti_buffers, tutti_events, tutti_music, tutti_rt_main_thread, tutti_ump, tutti_units};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

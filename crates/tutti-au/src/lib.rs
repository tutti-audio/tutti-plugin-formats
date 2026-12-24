//! A safe Rust host binding to Audio Units, versions 2 and 3, on macOS.
// What follows is dropped with the crate on another system, examples included.
#![cfg(target_os = "macos")]
//!
//! It is for the author of a *host*: it lists the system's units, instantiates them and renders with them. It
//! mirrors Apple's own design, with Apple's names without their prefixes and Apple's threading rules as types. It
//! starts no thread and logs nothing.
//!
//! Both versions are hosted through `AUAudioUnit`, as Apple's header offers: there is one [`Plugin`], and which
//! version a unit is shows only in its [`ComponentFlags`]. The crate is empty on every system but macOS.
//!
//! # Quick start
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
//! // 2. Instantiate it. The system answers in its own time, for some units only while the main thread's run loop
//! //    turns. An app that runs one asks again when `Host::with_notify` wakes it; this program turns it here.
//! let mut instantiation = component.instantiate(&Host::new(main));
//! let plugin = loop {
//!     match instantiation.try_take() {
//!         Some(plugin) => break plugin?,
//!         None => CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.01, true),
//!     };
//! };
//!
//! // 3. Enable the inputs that will be used, then activate: this gives the processor for the audio thread.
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
//!         .audio_outputs(&mut [AudioBufferMut::from(PlanesMut::new(&mut output, ChannelCount::STEREO)?)]),
//! )?;
//! assert!(output.iter().any(|&sample| sample != 0.0));
//!
//! // 5. Deactivate, or drop the plugin, which does the same.
//! let plugin = plugin.deactivate();
//! # Ok(())
//! # }
//! ```
//!
//! # Parameters and events
//!
//! A block takes parameter changes and MIDI, each at a frame, and gives the MIDI the unit sends:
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
//! // A project saves the key path. The address is what an event names the parameter by.
//! let parameters = plugin.parameters();
//! let mix = parameters.iter().find(|p| p.key_path() == "global.0").ok_or("a mix")?;
//! let change = ParameterEvent {
//!     address: mix.address(),
//!     value: mix.max_value(),
//!     ramp: Samples::ZERO,
//! };
//!
//! // For `Process::in_events` and `Process::out_events`.
//! let block = Samples::new(512);
//! let changes = [Timed::new(Samples::new(100), Event::from(change))];
//! let in_events = Events::new(&changes, block)?;
//! let mut out_events = OutEvents::with_capacity(64);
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
//! # Threads
//!
//! | Thread | Types |
//! |---|---|
//! | main | [`Host`], [`Instantiation`], [`Plugin`], [`Buses`], [`Bus`], [`Parameter`], [`ViewRequest`], [`View`]: none is `Send` |
//! | audio | [`Processor`], which is `Send`: move it to the thread that renders |
//! | any | [`Component`], [`Error`] and the plain values |
//!
//! [`Processor::process`] never waits. [`Plugin::deactivate`], and dropping an active plugin, wait for the block
//! the processor is rendering.
//!
//! # What is not offered
//!
//! - A choice of the process a unit runs in: the system decides, and usually runs a version 3 unit in a process of its own.
//! - Units that open an audio device: `AUAudioUnit`'s hardware input and output.
//! - MIDI-CI profiles, message channels and `migrateFromPlugin`.
//! - The workgroup of a host's own render threads (`renderContextObserver`), for an app that renders on several.
//! - The MIDI protocol a unit asks for: each message is sent as it is, and the system translates it.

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
pub use instantiation::Instantiation;
pub use notices::{Notices, ParameterEdit, ParameterEditKind};
pub use parameter::{DisplayScale, Parameter, ParameterFlags, ParameterUnit};
pub use plugin::{Active, ChannelCapability, Counts, Inactive, Plugin, State};
pub use preset::Preset;
pub use process::{AudioBufferMut, Process, Processor};
pub use transport::{MusicalContext, TransportFlags, TransportState};
pub use view::{View, ViewConfiguration, ViewRequest, ViewSize};
pub use {tutti_buffers, tutti_events, tutti_music, tutti_rt_main_thread, tutti_ump, tutti_units};

//! A safe Rust host binding to Audio Units, versions 2 and 3, on macOS.
// What follows is dropped with the crate on another system, examples included.
#![cfg(target_os = "macos")]
//!
//! It is for the author of a *host*: it lists the system's units, instantiates them and renders with them. It
//! mirrors Apple's own design, with Apple's names without their prefixes and Apple's threading rules as types. It
//! holds no policy, starts no thread and logs nothing.
//!
//! Both versions are hosted through `AUAudioUnit`, as Apple's header offers: there is one [`Plugin`], and which
//! version a unit is shows only in its [`ComponentFlags`]. The crate is empty on every system but macOS.
//!
//! # Quick start
//!
//! ```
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
//! // 2. Instantiate it. The system answers in its own time: an app asks again when `Host::with_notify` wakes its
//! //    main thread, and lets its run loop turn meanwhile.
//! let mut instantiation = component.instantiate(&Host::new(main));
//! let plugin = loop {
//!     match instantiation.try_take() {
//!         Some(plugin) => break plugin?,
//!         None => std::thread::yield_now(),
//!     }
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
//! # Threads
//!
//! | Thread | Types |
//! |---|---|
//! | main | [`Host`], [`Instantiation`], [`Plugin`], [`Buses`], [`Bus`]: none is `Send` |
//! | audio | [`Processor`], which is `Send`: move it to the thread that renders |
//! | any | [`Component`], [`Error`] and the plain values |
//!
//! [`Processor::process`] never waits. [`Plugin::deactivate`], and dropping an active plugin, wait for the block
//! the processor is rendering.

mod bus;
mod channel_layout;
mod component;
mod error;
mod four_cc;
mod host;
mod instantiation;
mod plugin;
mod process;

pub use bus::{Bus, Buses};
pub use component::{Component, ComponentFlags, ComponentId, ComponentVersion, component_type};
pub use error::{Error, ErrorKind, Failed, Status};
pub use four_cc::{FourCc, ParseFourCcError};
pub use host::{Host, InstanceId};
pub use instantiation::Instantiation;
pub use plugin::{Active, Inactive, Plugin, State};
pub use process::{AudioBufferMut, Process, Processor};
pub use {tutti_buffers, tutti_rt_main_thread, tutti_units};

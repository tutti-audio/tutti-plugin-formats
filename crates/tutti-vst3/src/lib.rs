#![cfg_attr(docsrs, feature(doc_cfg))]
//! A safe Rust host binding to VST® 3 (SDK 3.8.0) audio plugins.
//!
//! VST is a registered trademark of Steinberg Media Technologies GmbH.
//!
//! The crate is for the author of a *host*: it loads a `.vst3` module ([`module`]), lists its classes
//! ([`factory`]), creates a plugin ([`plugin`]), processes blocks of audio, events and parameter changes
//! ([`process`]) and records what a plugin asked of its host ([`host`]). [`search::search_paths`] names the folders a
//! host searches for `.vst3` bundles. Raw COM stays in the private
//! `tutti-vst3-sys` layer.
//!
//! # Features
//!
//! - `serde`: `Serialize` and `Deserialize` for the plain data types.
//! - `moduleinfo`: the `moduleinfo` module, which reads a bundle's `moduleinfo.json` (its classes, without
//!   loading the module). It adds no dependency.
//!
//! # Trust
//!
//! A plugin is native code in the host's process: loading a module runs its initializers, and a plugin that
//! over-releases or keeps a host object past its life can corrupt the host. The binding contains what it can:
//! every object a plugin is lent is pinned and parked ([`Plugin::parked_objects`](plugin::Plugin::parked_objects))
//! instead of freed: inert, reused by the next request of its kind when the plugin's references look balanced
//! (or it never touched the count) and kept until the module is unloaded when it still holds one,
//! and every callback runs under a panic guard. The host-owned objects that live as long as the plugin
//! (the host context, the component handler, the connection proxies, the messages and attribute lists) are
//! ordinary reference-counted objects: a plugin that releases one more than it took frees the host's own
//! reference, which is an accepted risk of VST 3's COM model. The app decides which libraries to open.
//!
//! # Audio-thread collections
//!
//! The lists a block fills (the process-time event and parameter lists, [`process::OutEvents`] and
//! [`process::OutChanges`]) are `Vec`s whose capacity is reserved when the plugin is activated or the list is
//! built, and every push is checked against it: a push past it is refused and counted, and nothing grows or
//! allocates in a block. They become `tutti_rt_capped_vec::CappedVec`s when the crate adopts the split
//! `tutti-rt` crates.
//!
//! The edit controller is [`ext::controller`] (parameters), the state is [`ext::state`] and the connection
//! between the plugin's halves is [`ext::messaging`]. The editor is [`ext::gui`]. The units and programs are [`ext::unit`], the note expressions, key switches and physical UI [`ext::note_expression`], the MIDI mapping and MIDI learn [`ext::midi_mapping`]; the channel context, the XML representation, the automation state and the other small controller interfaces are [`ext::channel_context`], [`ext::representation`], [`ext::automation_state`], [`ext::prefetch`] and [`ext::param_names`]. The blocks a plugin's processor sends its controller are [`ext::data_exchange`].

pub use keyboard_types;
pub use raw_window_handle;
pub use rgb;
pub use tutti_buffers;
pub use tutti_events;
pub use tutti_midi1;
pub use tutti_rt_main_thread;
pub use tutti_units;

mod callbacks;
mod exchange;
mod frame;
mod keys;
mod main_cell;
mod menu;
mod notifier;
mod objects;
mod parking;
mod role_token;
mod shared;
mod text;
mod thread_id;
mod tresult;

pub mod audio_buffer;
pub mod bus;
pub mod compat;
mod error;
pub mod events;
pub mod ext;
pub mod factory;
pub mod host;
pub mod id;
pub mod module;
#[cfg(feature = "moduleinfo")]
pub mod moduleinfo;
pub mod param_changes;
pub mod plugin;
pub mod process;
pub mod search;
mod stream;

pub use error::{
    ActivateError, CloseError, ConfigureError, DeactivateError, Error, ErrorKind, Operation,
};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

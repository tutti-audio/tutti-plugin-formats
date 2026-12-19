#![doc = include_str!("../README.md")]
//!
//! # Modules
//!
//! The modules are CLAP's header tree: [`entry`], [`factory`] ([`factory::plugin_factory`],
//! [`factory::preset_discovery`], and with the `unstable-drafts` feature `factory::plugin_invalidation` and
//! `factory::plugin_state_converter`), [`plugin`], [`host`], [`process`], [`audio_buffer`], [`events`],
//! [`fixedpoint`], [`id`], [`version`], [`string_sizes`], [`timestamp`], [`universal_plugin_id`], [`color`],
//! [`ext`] (one module per extension header) and [`plugin_features`]. Every item has one path, its header's
//! module. The crate root holds the errors ([`Error`], [`ErrorKind`], [`Operation`] and the errors that hand
//! a plugin back) and re-exports the crates whose types the API names: [`raw_window_handle`], [`rgb`],
//! [`tutti_buffers`], [`tutti_events`], [`tutti_midi1`], [`tutti_rt_main_thread`], [`tutti_ump`] and
//! [`tutti_units`].
//!
//! # Threads
//!
//! CLAP's thread annotations are checked by the types. A handle that runs `[main-thread]` calls stays on
//! its thread: [`Host`](host::Host), [`Plugin`](plugin::Plugin), every extension view
//! (`ext::*::Plugin*<'_, C>`, whichever context `C` it was taken in) and the errors that hand a plugin back are
//! `!Send` and `!Sync`; [`AudioThread`](plugin::AudioThread) and the views taken from it are too. What CLAP
//! makes `[thread-safe]` or hands to the audio callback is `Send` (and `Sync` where its rustdoc says so):
//! [`Entry`](entry::Entry), [`Processor`](plugin::Processor), the factories, [`Error`] and the plain data
//! records. Each type's rustdoc states its own answer; `tests/host/auto_traits.rs` asserts the positive ones
//! and the doctests below pin the negative ones.
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::plugin::Plugin<tutti_clap::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::host::Host>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::ext::state::PluginState<'static, tutti_clap::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_sync<T: Sync>() {}
//! is_sync::<tutti_clap::ext::state::PluginState<'static, tutti_clap::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::ext::params::PluginParams<'static, tutti_clap::plugin::Audio>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::plugin::AudioThread<'static>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_sync<T: Sync>() {}
//! is_sync::<tutti_clap::plugin::AudioThread<'static>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_clap::ActivateError>();
//! ```
//!
//! # The typestate's edges
//!
//! A plugin is `Plugin<Inactive>` until `activate`, which gives a `Plugin<Active>` and the audio-thread
//! [`Processor`](plugin::Processor); `deactivate` gives the `Inactive` plugin back. A call off an edge does
//! not compile, and each block below names one and fails for that reason.
//!
//! An active plugin cannot be activated again:
//!
//! ```compile_fail,E0599
//! use tutti_clap::plugin::{Active, Plugin};
//! fn again(plugin: Plugin<Active>) {
//!     let _ = plugin.activate(todo!(), todo!(), todo!(), todo!());
//! }
//! ```
//!
//! An inactive plugin cannot be deactivated:
//!
//! ```compile_fail,E0599
//! use tutti_clap::plugin::{Inactive, Plugin};
//! fn never_active(plugin: Plugin<Inactive>) {
//!     let _ = plugin.deactivate();
//! }
//! ```
//!
//! The audio thread's calls belong to [`AudioThread`](plugin::AudioThread), not to the main-thread handle:
//!
//! ```compile_fail,E0599
//! use tutti_clap::plugin::{Active, Plugin};
//! fn on_main(plugin: &mut Plugin<Active>) {
//!     let _ = plugin.start_processing();
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use tutti_clap::plugin::{Active, Plugin};
//! fn on_main(plugin: &mut Plugin<Active>) {
//!     let _ = plugin.process(todo!::<tutti_clap::process::Process<'_, '_, '_, f32>>());
//! }
//! ```
//!
//! A block of `f32` takes `f32` buffers:
//!
//! ```compile_fail,E0308
//! use tutti_clap::audio_buffer::AudioBufferMut;
//! use tutti_clap::process::Process;
//! use tutti_units::Samples;
//! fn mixed(out: &mut [AudioBufferMut<'_, f64>]) {
//!     let _ = Process::<f32>::new(Samples::new(64)).audio_outputs(out);
//! }
//! ```
//!
//! A text a view writes into the caller's buffer does not outlive the buffer:
//!
//! ```compile_fail,E0597
//! use tutti_clap::plugin::{Inactive, Plugin};
//! use tutti_units::ParamId;
//! fn outlives(plugin: &mut Plugin<Inactive>) {
//!     let params = plugin.params().unwrap();
//!     let text;
//!     {
//!         let mut buffer = [0u8; 32];
//!         text = params.value_to_text(ParamId::new(1), 0.5, &mut buffer);
//!     }
//!     let _ = text;
//! }
//! ```
//!
//! A view borrows the plugin mutably, so two views of one plugin are never alive together:
//!
//! ```compile_fail,E0499
//! use tutti_clap::plugin::{Inactive, Plugin};
//! fn two(plugin: &mut Plugin<Inactive>) {
//!     let params = plugin.params();
//!     let state = plugin.state();
//!     let _ = (params, state);
//! }
//! ```
//!
//! # Dependencies in the public API
//!
//! Every dependency crate whose types the API names is re-exported at the root, so an app writes
//! `tutti_clap::tutti_units::Samples` and gets the revision this crate was built against, never "expected
//! `Samples`, found `Samples`": [`tutti_units`] (quantities and ids), [`tutti_buffers`] (audio views and
//! `Float`), [`tutti_events`] (`Events`, `Timed`), [`tutti_midi1`] and [`tutti_ump`] (MIDI messages),
//! [`tutti_rt_main_thread`] (`MainThreadMarker`), [`rgb`] and [`raw_window_handle`]. `bitflags` is not
//! re-exported: the flag types it generates are used through their own inherent methods and the standard
//! traits, and no signature names a `bitflags` item.
//!
//! These crates are **pre-1.0**: `rgb` 0.8, `raw-window-handle` 0.6 and the `tutti_*` crates (which this
//! crate pins by git revision) may break in a minor release, and so may this crate's API where it exposes
//! them. A semver-breaking change of one of them is a breaking release of `tutti-clap`.
//!
//! # Conventions
//!
//! - **Typed values.** A quantity that has a `tutti_units` unit uses it (`Samples`, `Beat`, `Seconds`,
//!   `ParamId`, ...). A field with no unit stays a bare number: a [`Transport`](events::Transport)'s `tempo`,
//!   `tempo_inc` and `tsig_num`, a channel count.
//! - **Ids.** Only a parameter's id has its own type (`tutti_units::ParamId`); every other CLAP id (ports,
//!   configurations, pages, triggers) is an [`Id`](id::Id), a `u32` that is never `CLAP_INVALID_ID`.
//! - **`new` and `from_raw`.** `new` checks a range and returns `Option` (or `Result`); `from_raw` takes the
//!   value CLAP's ABI carries and cannot fail, as [`BeatTime`](fixedpoint::BeatTime) does.
//! - **Records.** A public record whose fields CLAP may extend is `#[non_exhaustive]`, so a new field is not
//!   a breaking change. One a plugin produces (`ParamInfo`, `Descriptor`, `AudioPortInfo`, `VoiceInfo`, ...)
//!   is read through its fields and never built by the app. One the app builds has a constructor: `new`
//!   takes the required fields and `with_x` sets an optional one (`ParamValue::new(id, value)
//!   .with_cookie(..)`); when every field is optional the type is `Default` and takes `with_x`
//!   (`Transport`, `TrackInfo`, `NoteAddress`). The closed records are those CLAP's header fixes:
//!   [`Version`](version::Version) and [`UniversalPluginId`](universal_plugin_id::UniversalPluginId).
//! - **Names.** A setter is `with_x` on a builder (consuming) and the getter of the same value is `x()`.
//!   Draft items are offered or named like the stable ones.
//!
//! # Trust
//!
//! A plugin library is native code. Loading one with [`entry::Entry::open`] and calling it trusts it to
//! follow CLAP, as running any program does; the binding makes every call a plugin can mishandle checkable
//! from safe Rust, but it cannot make a plugin's own code safe.
//!
//! The binding reads a plugin's `bool` fields and `bool` returns as Rust `bool`s, as `clap-sys` types them. A
//! plugin's C code that stores a byte other than 0 or 1 there makes the read undefined behaviour before the
//! binding can look at it, so that is part of what loading a plugin trusts it not to do.

#[cfg(feature = "unstable-drafts")]
mod call_scope;
mod callbacks;
mod codec;
mod error;
mod notifier;
mod role_token;
mod shared;
mod stream;
mod thread_id;

pub mod audio_buffer;
pub mod color;
pub mod entry;
pub mod events;
pub mod ext;
pub mod factory;
pub mod fixedpoint;
pub mod host;
pub mod id;
pub mod plugin;
pub mod plugin_features;
pub mod process;
pub mod string_sizes;
pub mod timestamp;
pub mod universal_plugin_id;
pub mod version;

pub use raw_window_handle;
pub use rgb;
pub use tutti_buffers;
pub use tutti_events;
pub use tutti_midi1;
pub use tutti_rt_main_thread;
pub use tutti_ump;
pub use tutti_units;

pub use error::{
    ActivateError, CloseError, DeactivateError, Error, ErrorKind, IncompatibleVersion, Operation,
};

/// Without the `unstable-drafts` feature none of the draft items exist: each block names one and fails to
/// compile for that reason (E0432 an unresolved import, E0599 a missing variant, constant or method).
///
/// ```compile_fail,E0432
/// use tutti_clap::events::space;
/// ```
///
/// ```compile_fail,E0432
/// use tutti_clap::ext::scratch_memory::ScratchPool;
/// ```
///
/// ```compile_fail,E0599
/// let _ = tutti_clap::host::HostExtensions::UNDO;
/// ```
///
/// ```compile_fail,E0599
/// fn triggers(entry: &tutti_clap::entry::Entry) {
///     let _ = entry.plugin_invalidation_factory();
/// }
/// ```
///
/// ```compile_fail,E0599
/// fn background(plugin: tutti_clap::plugin::Plugin<tutti_clap::plugin::Inactive>) {
///     let _ = plugin.save_in_background(Vec::<u8>::new(), todo!());
/// }
/// ```
#[cfg(not(feature = "unstable-drafts"))]
const _DRAFTS_ARE_ABSENT: () = ();

/// A plugin whose background activation is running is `Plugin<Activating>`: it has no `activate` and no
/// `params` of an inactive plugin, which would race the job.
///
/// ```compile_fail,E0599
/// use tutti_clap::plugin::{Activating, Plugin};
/// fn racing(plugin: Plugin<Activating>) {
///     let _ = plugin.activate(todo!(), todo!(), todo!(), todo!());
/// }
/// ```
///
/// ```compile_fail,E0599
/// use tutti_clap::plugin::{Activating, Plugin};
/// fn racing(plugin: &mut Plugin<Activating>) {
///     let _ = plugin.params();
/// }
/// ```
#[cfg(feature = "unstable-drafts")]
const _TRANSITIONS_HAVE_NO_INACTIVE_CALLS: () = ();

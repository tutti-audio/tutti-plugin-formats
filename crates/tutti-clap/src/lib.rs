#![cfg_attr(docsrs, feature(doc_cfg))]
//! Load CLAP audio plugins and run them inside your program.
//!
//! A *plugin* is an instrument or an effect that another program loads: a synthesizer, say, or a
//! reverb. The program that loads it is the *host*. [CLAP](https://github.com/free-audio/clap), the
//! CLever Audio Plugin API, is one format such plugins come in, shipped as `.clap` files.
//!
//! With this crate your program is the host. It can find the plugins in a file, make one, send it
//! audio and notes, change its parameters, save its settings and open its window.
//!
//! The crate is a safe Rust binding to the host side of CLAP 1.2.10. It keeps CLAP's names, without
//! the `clap_` prefix and the `get_` verb. CLAP says which thread may make each call, and in which
//! state of the plugin; here those rules are types, so a forbidden call does not compile.
//!
//! What to do with the plugin stays with your program. The crate starts no thread, runs no event
//! loop, scans no folder, saves nothing to disk and opens no audio device. It does not help you
//! write a plugin (it never builds a `clap_plugin`), and it shares no type with bindings of other
//! plugin formats.
//!
//! # Examples
//!
//! ## Quick start
//!
//! Load an effect, run a *block* (a short run of audio, here 64 frames, where a frame is one sample
//! for each channel) of a sine wave through it, and shut it down.
//!
//! One thread does everything here, as when rendering to a file. For sound in real time, see
//! [a real-time host](Processor#a-real-time-host).
//!
//! ```
//! use tutti_clap::{
//!     AudioBufferMut, AudioInput, Entry, EventCapacity, Host, Process, Requests, plugin_feature,
//!     tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut},
//!     tutti_rt_main_thread::MainThreadMarker,
//!     tutti_units::{Frame, SampleRate, Samples},
//! };
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let path = tutti_clap_test_plugin::library_path();
//! // 1. Open the library (any `.clap` file) and find the factory that lists its plugins.
//! let entry = Entry::open(path)?;
//! let factory = entry.plugin_factory().ok_or("the library has no plugins")?;
//!
//! // 2. Pick an effect, skipping a description that cannot be read.
//! let descriptor = factory
//!     .descriptors()
//!     .filter_map(Result::ok)
//!     .find(|d| d.has_feature(plugin_feature::AUDIO_EFFECT))
//!     .ok_or("no audio effect")?;
//!
//! // 3. Describe your program, on the main thread, and create the plugin.
//! let main = MainThreadMarker::new().ok_or("not on the main thread")?;
//! let host = Host::new(main, "my-host", "0.1")?;
//! let plugin = factory.create_plugin(&host, &descriptor.id)?;
//!
//! // 4. Activate: you get the main thread's plugin and the audio thread's `Processor`.
//! const BLOCK: usize = 64;
//! let (mut plugin, mut processor) = plugin.activate::<f32>(
//!     SampleRate::new(48_000.0).ok_or("rate")?,
//!     Samples::new(1),
//!     MaxBlock::new(Samples::new(BLOCK)).ok_or("block")?,
//!     EventCapacity::new(16, 256),
//! )?;
//!
//! // 5. This thread is both main and audio thread. Start processing four blocks
//! // of one stereo input and output.
//! let (mut audio, active) = plugin.enter_on_main_thread(&mut processor)?;
//! let mut processing = audio.start_processing()?;
//! let sine: Vec<f32> = (0..2 * BLOCK).map(|i| ((i % BLOCK) as f32 * 0.05).sin()).collect();
//! let mut out = vec![0.0f32; 2 * BLOCK];
//! for block in 0..4 {
//!     let input = [AudioInput::from(Planes::new(&sine, ChannelCount::STEREO)?)];
//!     let mut output = [AudioBufferMut::from(PlanesMut::new(&mut out, ChannelCount::STEREO)?)];
//!     processing.process(
//!         Process::<f32>::new(Samples::new(BLOCK))
//!             .steady_time(Frame::new(block * BLOCK as u64))
//!             .audio_inputs(&input)
//!             .audio_outputs(&mut output),
//!     )?;
//!
//!     // 6. Read what the plugin asked for, and answer it.
//!     if active.take_notices().requests.contains(Requests::CALLBACK) {
//!         active.on_main_thread();
//!     }
//! }
//! let peak = out.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
//! println!("peak {peak}");
//! # let in_peak = sine.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
//! # assert!((peak - 2.0 * in_peak).abs() < 1e-4, "the test plugin doubles its input");
//!
//! // 7. Stop, deactivate and close.
//! audio.stop_processing();
//! drop(audio);
//! let plugin = plugin.deactivate()?;
//! plugin.close()?;
//! # Ok(())
//! # }
//! ```
//!
//! Loading a library runs its code: see [Safety](#safety). A plugin lists one audio port per input
//! and output; read [`Plugin::audio_ports`] before activating, and build your buffers from what it
//! says.
//!
//! [`enter_on_main_thread`](Plugin::enter_on_main_thread) returns the [`AudioThread`] and the
//! plugin together. Calls on the plugin go through that returned `&mut Plugin` until the
//! `AudioThread` drops.
//!
//! A call that fails on the way returns the plugin, which `?` turns into an error. See
//! [Errors](#errors).
//!
//! The test plugin of this repository doubles its input, and it must be built before this example
//! runs. Its parameters read the same whatever was sent to them, so do not use it to check that a
//! change arrived.
//!
//! Three programs in the repository take the path of any `.clap` file:
//! [`clap_list_plugins`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/clap_list_plugins.rs),
//! [`clap_offline_render`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/clap_offline_render.rs)
//! and
//! [`clap_realtime_host`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/clap_realtime_host.rs).
//!
//! # The life of a plugin
//!
//! A plugin is *inactive* until you *activate* it, which fixes the sample rate and the largest
//! block. Only an active plugin processes audio. The state is a type parameter of [`Plugin`].
//!
//! 1. Open the library with [`Entry::open`] (any thread).
//! 2. List its plugins with [`Entry::plugin_factory`] and [`PluginFactory::descriptors`]. A
//!    [`Descriptor`] is a plugin's name, id and features.
//! 3. Describe your program with [`Host::new`] (main thread).
//! 4. Make a plugin with [`PluginFactory::create_plugin`], which gives a
//!    [`Plugin<Inactive>`](Plugin) (main thread).
//! 5. Look at it through its [extension accessors](#extensions), such as `audio_ports()`,
//!    `params()` and `state()`. An *extension* is an optional part of CLAP that a plugin may or may
//!    not offer.
//! 6. [`activate`](Plugin::activate) it (main thread). You get a `Plugin<Active>` for the main
//!    thread and a [`Processor`] for the audio thread.
//! 7. For each block, [`enter`](Processor::enter) the processor, which gives an [`AudioThread`];
//!    [`start_processing`](AudioThread::start_processing); then [`process`](Processing::process).
//! 8. [`deactivate`](Plugin::deactivate), then [`close`](Plugin::close) or drop it (main thread).
//!
//! Each state has only the calls CLAP allows in it: an inactive plugin has no `process`, and an
//! active one cannot be activated again. [`Plugin`](Plugin#states) has the states and what closing
//! and dropping do.
//!
//! # Threads
//!
//! The *main thread* is where the program does its ordinary work. The *audio thread* is the one the
//! sound system calls for each block; it must never allocate, lock or wait. CLAP marks every call
//! `[main-thread]`, `[audio-thread]` or `[thread-safe]`, and the types check those marks.
//!
//! | Thread | Types | Rule |
//! |---|---|---|
//! | main | [`Host`], [`Plugin<S>`](Plugin), every extension view, the errors that hand a plugin back | `!Send` and `!Sync`. [`Host::new`] is the one call that takes a [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker); every other main-thread call goes through the `Host` or a `Plugin` made with it |
//! | audio | [`Processor`] (`Send + Sync`: it moves to the callback) and the [`AudioThread`] it hands out | one holder at a time; `AudioThread` is `!Send` and so are the views taken from it |
//! | any | [`Entry`], the factories, [`Error`], the plain data records | `Send`, `Sync` where the item's rustdoc says so |
//!
//! A [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker) proves that the calling thread is
//! the main thread. Make it where your main-thread code starts, with
//! [`MainThreadMarker::new`](tutti_rt_main_thread::MainThreadMarker::new), which returns `None` on
//! any other thread.
//!
//! A plugin hosted inside another program, or a test running on a spawned thread, uses the `unsafe`
//! `new_unchecked`: that thread then acts as the main thread for as long as the marker lives. A
//! [`Host`] records its thread, and a plugin made with it belongs to that thread.
//!
//! The audio thread takes the *audio-thread role* to call into the plugin. [`Processor::enter`]
//! never waits: it returns [`ErrorKind::Busy`] while the main thread is deactivating, and
//! [`ErrorKind::Gone`] after. On the plugin's own main thread it returns
//! [`ErrorKind::WrongThread`].
//!
//! A thread that is both main and audio thread (an offline render, also called a bounce) uses
//! [`Plugin::enter_on_main_thread`] instead. It makes main-thread calls through the `&mut Plugin`
//! that is returned beside the [`AudioThread`].
//!
//! While the audio thread is inside a block, the main thread keeps working: [what may run
//! meanwhile](Plugin#while-the-audio-thread-is-running). Calls into the plugin on the audio thread
//! run inside a [realtime scope](AudioThread#the-realtime-scope).
//!
//! # Which type?
//!
//! **To see what is installed**, [`search_paths`] gives the folders CLAP plugins live in and
//! [`PluginFactory::descriptors`] lists what one file offers.
//!
//! **To process audio**, fill a [`Process`] with [`AudioInput`]s and [`AudioBufferMut`]s. The
//! plugin's [audio ports](PluginAudioPorts) say how many buffers and channels it expects,
//! where a *port* is one input or output of the plugin, such as a stereo pair.
//!
//! **To send notes or parameter changes**, build [`Event`]s: see [Events](Event#a-blocks-events). A
//! *parameter* is one setting of a plugin, such as a filter's cutoff; see [`PluginParams`].
//!
//! **To save and restore settings** (the plugin's *state*; a *preset* is a stored sound), see
//! [`PluginState`] and [`PluginPresetLoad`].
//!
//! **To open the plugin's own window**, its *editor*, see [`PluginGui`].
//!
//! **To ask how late the output is** (*latency*) or how long it keeps sounding after the input
//! stops (the *tail*), see [`PluginLatency`] and [`PluginTail`].
//!
//! **To answer what a plugin asks of you**, see [the host side](#the-host-side). To restart it after
//! a change of sample rate, see [acting on requests](Requests#acting-on-them).
//!
//! **To keep a value of your own with a plugin**, give it to [`Plugin::keep_until_destroyed`]
//! before the plugin is used.
//!
//! # Extensions
//!
//! An extension is an optional part of CLAP. Each has an accessor on [`Plugin`] that gives a *view*,
//! or `None` when the plugin has not got the extension.
//!
//! A view has a *context*, `Inactive`, `Active` or `Audio`, which decides the calls it has. Every
//! view is `!Send` and `!Sync`.
//!
//! An iterator of a view is `ExactSizeIterator + FusedIterator`, not double-ended. It makes one call
//! to the plugin for each item, in index order. A list the plugin counts above 1,048,576 (2^20)
//! items is one [`ErrorKind::Malformed`].
//!
//! | What you notice | Accessor | Type |
//! |---|---|---|
//! | the audio inputs and outputs | [`audio_ports`](Plugin::audio_ports) | [`PluginAudioPorts`] |
//! | switching a port off | [`audio_ports_activation`](Plugin::audio_ports_activation) | [`PluginAudioPortsActivation`] |
//! | layouts the plugin offers | [`audio_ports_config`](Plugin::audio_ports_config), [`audio_ports_config_info`](Plugin::audio_ports_config_info) | [`PluginAudioPortsConfig`], [`PluginAudioPortsConfigInfo`] |
//! | asking for a layout | [`configurable_audio_ports`](Plugin::configurable_audio_ports) | [`PluginConfigurableAudioPorts`] |
//! | surround and ambisonic sound | [`surround`](Plugin::surround), [`ambisonic`](Plugin::ambisonic) | [`PluginSurround`], [`PluginAmbisonic`] |
//! | the note inputs, and names of notes | [`note_ports`](Plugin::note_ports), [`note_name`](Plugin::note_name) | [`PluginNotePorts`], [`PluginNoteName`] |
//! | the settings | `params` | [`PluginParams`] |
//! | knob pages, and marks on automated settings | [`remote_controls`](Plugin::remote_controls), [`param_indication`](Plugin::param_indication) | [`PluginRemoteControls`], [`PluginParamIndication`] |
//! | saving and restoring | [`state`](Plugin::state), [`state_context`](Plugin::state_context) | [`PluginState`], [`PluginStateContext`] |
//! | stored sounds | [`preset_load`](Plugin::preset_load) | [`PluginPresetLoad`] |
//! | the window and its menu | [`gui`](Plugin::gui), [`context_menu`](Plugin::context_menu) | [`PluginGui`], [`PluginContextMenu`] |
//! | delay, ring-out and voices | `latency`, [`tail`](Plugin::tail), `voice_info` | [`PluginLatency`], [`PluginTail`], [`PluginVoiceInfo`] |
//! | rendering to a file | [`render`](Plugin::render) | [`PluginRender`] |
//! | the track the plugin is on | [`track_info`](Plugin::track_info) | [`PluginTrackInfo`] |
//! | being called now and then | [`timer_support`](Plugin::timer_support), `posix_fd_support` (Unix) | [`PluginTimerSupport`], `PluginPosixFdSupport` |
//!
//! With `unstable-drafts`, CLAP's drafts are bound too. They may change in any CLAP release and are
//! outside the crate's semver promise. A draft with a duty for the host reaches you as a [`Notices`]
//! field, a [`Changed`] or [`Requests`] flag, or a [`HostEvent`] variant.
//!
//! # The host side
//!
//! A plugin tells its host things, such as "call me back" or "my latency changed". The binding runs
//! none of your code in those callbacks: it records each call, and you read the record afterwards.
//!
//! So after every call into the plugin, after every block, and when [`Host::with_notify`]'s wake
//! fires:
//!
//! 1. [`take_notices`](Plugin::take_notices), and act on what it names;
//! 2. on [`Requests::CALLBACK`], call [`on_main_thread`](Plugin::on_main_thread);
//! 3. read [`host_events`](Plugin::host_events) and [`plugin_logs`](Plugin::plugin_logs).
//!
//! [`Host`](Host#reading-what-plugins-tell-you) shows the loop and says what is offered to a
//! plugin. [`Requests`](Requests#acting-on-them) says what to do for each request, restarting
//! included.
//!
//! # Errors
//!
//! Every call that can fail returns [`Error`]. It has an [`ErrorKind`], a sentence that names the
//! call, and sometimes a [source](std::error::Error::source). Act on the kind; the sentence is for
//! people. The [`ErrorKind`] page lists each kind, its cause and what a host can do.
//!
//! `Display` leaves out the source, so walk [`source()`](std::error::Error::source) to print the
//! cause.
//!
//! A call that consumes a plugin and fails returns it in [`Failed`]: `activate`, `deactivate` and
//! `close` do. `into_inner` returns the plugin and `into_parts` the plugin and the [`Error`].
//!
//! `Failed` holds the plugin, so it is `!Send`. Its `Display` says what did not happen and its
//! `source` is the cause, as with [`std::io::IntoInnerError`]. The [`Error`] inside is
//! `Send + Sync`.
//!
//! `Failed` converts into [`Error`], dropping the plugin. So `?` works in a function that returns
//! [`Error`] or `Box<dyn std::error::Error>`. One that returns `anyhow::Result` or
//! `Box<dyn Error + Send + Sync>` needs `.map_err(Error::from)?`. To keep the plugin, take it out
//! first.
//!
//! An error passed up with `?` still names the call that failed:
//!
//! ```
//! use tutti_clap::Entry;
//! use tutti_clap::EventCapacity;
//! use tutti_clap::{Active, Inactive, Plugin, Processor};
//! use tutti_clap::tutti_buffers::MaxBlock;
//! use tutti_clap::tutti_units::{SampleRate, Samples};
//! use tutti_clap::Error;
//!
//! fn open(path: &str) -> Result<Entry, Error> {
//!     let entry = Entry::open(path)?;
//!     Ok(entry)
//! }
//!
//! // The handback error of `activate` converts too, and says which call it was.
//! fn start(plugin: Plugin<Inactive>) -> Result<(Plugin<Active>, Processor), Error> {
//!     let max = MaxBlock::new(Samples::new(256)).unwrap();
//!     Ok(plugin.activate::<f32>(SampleRate::new(48_000.0).unwrap(), Samples::new(1), max, EventCapacity::new(16, 0))?)
//! }
//! # let _ = start;
//!
//! let error = open("/no/such/library.clap").unwrap_err();
//! assert!(error.reason().starts_with("open the library: "));
//! ```
//!
//! [`Failed`] has an example that retries a refused activation.
//!
//! # Platform-specific behavior
//!
//! - On macOS a `.clap` plugin is a *bundle* (a folder that acts as one file), and the library
//!   inside it is found through its `Info.plist` ([`module_binary`]). Elsewhere the `.clap` file is
//!   the library.
//! - The folders [`search_paths`] returns differ by system.
//! - Telling a plugin that a file descriptor is ready (`clap.posix-fd-support`) exists on Unix
//!   only.
//! - The plugin's window is given a parent through [`raw_window_handle`], whose kinds differ by
//!   system.
//!
//! # Safety
//!
//! A plugin library is native code. [`Entry::open`] loads it, which runs its initializers, and
//! every call into it runs its code. `Entry::open` is a safe function on the understanding that
//! opening a library means trusting it to follow CLAP, as running any program does.
//!
//! What can be checked from safe Rust is checked, so that a plugin that misuses the API gives an
//! error and not undefined behavior:
//!
//! - every argument of `activate` and `process` against what the plugin declared (frame range, port
//!   and channel counts, buffer lengths, `f64` support, in-place pairs, event ranges and order, a
//!   steady time that never goes backward), **before** the plugin is called;
//! - every string, count and pointer the plugin returns. A string that is not UTF-8 is an error,
//!   never repaired. A C string in a fixed array is bounded by the array. A missing function is
//!   [`ErrorKind::Malformed`]. Events outside CLAP's ranges are refused and counted;
//! - the thread of every host callback, with a panic guard around each, so no panic unwinds into C.
//!
//! What cannot be checked:
//!
//! - the plugin's own code. A plugin that crashes, corrupts memory or never returns takes the host
//!   down or hangs it. So does one that returns a `bool` with a byte other than 0 or 1, which is
//!   undefined behavior before the binding can look. Running plugins in another process guards
//!   against this; this crate has no part in that;
//! - the pointers of [`raw_extension`](Plugin::raw_extension) and
//!   [`raw_factory`](Entry::raw_factory): using them is your `unsafe`.
//!   [`raw_plugin`](Plugin::raw_plugin) is an `unsafe fn`, because a call through it can change the
//!   plugin's state unseen;
//! - your program's side. A command you never read is lost when the queue fills, and an extension
//!   you offer and do not serve breaks your promise to the plugin.
//!
//! # Crate features
//!
//! Neither is on by default.
//!
//! - **`unstable-drafts`**: CLAP's draft extensions and factories (`ext/draft`, `factory/draft`),
//!   both the plugin's side and the host's. It adds the `Activating` and `Deactivating` states and
//!   the background state jobs, which you run on a thread of your own. A draft may change before it
//!   is final, so these items are **outside this crate's semver promise**.
//! - **`serde`**: `Serialize` and `Deserialize` for the plain data: ids, units, versions,
//!   timestamps, flags, closed enums, what a plugin says of itself ([`Descriptor`],
//!   `AudioPortInfo`, `VoiceInfo`, ...) and what your program declares (`TrackInfo`, `Transport`,
//!   the preset-discovery declarations). A range-checked value deserializes through its `new`.
//!
//!   A *cookie* (a pointer the plugin issued for one activation) is never written: `ParamInfo` and
//!   `TriggerInfo` read it back as `None`, and `ParamValue`, `ParamMod`, `TriggerEvent` and
//!   [`HostEvent`] are not serializable. A `PortType` or `WindowApi` is written as its name. A path
//!   serializes only when it is UTF-8.
//!
//! # Dependencies in the public API
//!
//! Every crate whose types appear in the API is re-exported, so you write
//! `tutti_clap::tutti_units::Samples` and get the version this crate was built with:
//! [`tutti_units`] (quantities and ids), [`tutti_buffers`] (audio buffers), [`tutti_events`]
//! (`Events`, `Timed`), [`tutti_midi1`] and [`tutti_ump`] (MIDI messages), [`tutti_rt_main_thread`]
//! (`MainThreadMarker`), [`rgb`] ([colors](COLOR_TRANSPARENT)) and [`raw_window_handle`] (the
//! window of the [`gui`](PluginGui)). `bitflags` is not re-exported: use the flag types through
//! their own methods and the standard traits.
//!
//! The values you make to call the API:
//!
//! | Type | Crate | Made with |
//! |---|---|---|
//! | `SampleRate`, `Samples`, `Frame`, `ParamId`, `Seconds` | [`tutti_units`] | `SampleRate::new(48_000.0)` (an `Option`), `Samples::new(64)` |
//! | `MaxBlock`, `ChannelCount`, `Planes`, `PlanesMut` | [`tutti_buffers`] | `MaxBlock::new(Samples::new(512))`; a port's `channel_count` is a `ChannelCount` (which has `STEREO`, `from_count(u16)` and `clamped(usize)`, and no `new`); `PlanesMut::new(&mut data, channels)` (planar: one channel's samples after another's) |
//! | `Events`, `Timed` | [`tutti_events`] | the events of a block ([`Process::in_events`]) |
//! | `MainThreadMarker` | [`tutti_rt_main_thread`] | `MainThreadMarker::new()` on the main thread |
//!
//! These crates, and `rgb` 0.8 and `raw-window-handle` 0.6, are **pre-1.0** and may break in a
//! minor release. A semver-breaking change of one of them is a breaking release of `tutti-clap`.
//!
//! # Conventions
//!
//! - **Typed values.** A quantity with a `tutti_units` unit uses it (`Samples`, `Beat`, `Seconds`,
//!   `ParamId`, ...). A [`Transport`] (tempo and play position) is made of them and converts CLAP's
//!   fixed-point times and flags. A count with no unit is a bare number; `ChannelCount::try_from`
//!   turns the `u32` of an [`AudioPortInfo`] into a channel count.
//! - **Ids.** A parameter's id is `tutti_param::ParamId`. Every other CLAP id (ports,
//!   configurations, pages, triggers) is an [`Id`], a `u32` that is never `CLAP_INVALID_ID`.
//! - **`new` and `from_raw`.** `new` checks a range and returns `Option` or `Result`. `from_raw`
//!   takes the value CLAP carries and cannot fail, as on [`BeatTime`].
//! - **Records.** A record CLAP may extend is `#[non_exhaustive]`. One a plugin produces
//!   (`ParamInfo`, `Descriptor`, ...) you only read. One you build has `new` for the required
//!   fields and `with_x` for each optional one (`ParamValue::new(id, value).with_cookie(..)`); when
//!   every field is optional it is `Default` (`Transport`, `TrackInfo`, `NoteAddress`). [`Version`]
//!   and [`UniversalPluginId`] are fixed by CLAP and are not `#[non_exhaustive]`.
//! - **Names.** A setter is `with_x`, and the getter of the same value is `x()`. Draft items are
//!   offered and named like the stable ones.
//! - **Lists.** What a plugin lists (descriptors, ports, parameters) is an iterator that is
//!   `ExactSizeIterator + FusedIterator`. Each item asks the plugin, and may be an `Err`; the
//!   iterator goes on after it, so `filter_map(Result::ok)` keeps the readable items. A list the
//!   plugin counts above 1,048,576 (2^20) items is one [`Malformed`](ErrorKind::Malformed) `Err`
//!   and no more.

#[cfg(feature = "unstable-drafts")]
mod busy;
#[cfg(feature = "unstable-drafts")]
mod call_scope;
mod callback_request;
mod callbacks;
mod channel_map;
mod codec;
mod completion;
mod cookie_epoch;
mod error;
mod host_state;
mod logs;
mod notifier;
mod role_token;
mod stream;

mod audio_buffer;
mod color;
mod entry;
mod events;
mod ext;
mod factory;
mod fixedpoint;
mod host;
mod id;
mod plugin;
mod port_activation;
mod process;
mod search;
mod string_sizes;
mod timestamp;
mod universal_plugin_id;
mod version;

pub mod plugin_feature;

pub use audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput, ConstantMask};
pub use color::COLOR_TRANSPARENT;
pub use entry::{Entry, module_binary, module_binary_for};
pub use events::{
    BeatsTimeline, Cookie, Event, EventBody, EventCapacity, Expression, LoopRange, Midi, Midi2,
    MidiSysex, Note, NoteAddress, NoteExpression, NoteId, NoteOn, NoteOnAddress, Pan, ParamMod,
    ParamValue, PortIndex, RawEvent, SecondsTimeline, SignatureNumber, Tempo, TempoIncrement,
    TimeSignature, Transport, TransportError,
};
#[cfg(feature = "unstable-drafts")]
pub use events::{DecodeError, EVENT_SPACE_TRIGGERS, EVENT_SPACE_TUNING};
pub use ext::ambisonic::{
    AmbisonicConfig, AmbisonicNormalization, AmbisonicOrdering, PluginAmbisonic,
};
pub use ext::audio_ports::{
    AudioPortInfo, AudioPortInfos, Direction, PluginAudioPorts, PortType, UnknownPortType,
};
pub use ext::audio_ports_activation::{PluginAudioPortsActivation, SampleSize};
pub use ext::audio_ports_config::{
    AudioPortsConfig, Configs, MainPort, PluginAudioPortsConfig, PluginAudioPortsConfigInfo,
};
#[cfg(feature = "unstable-drafts")]
pub use ext::background_activation::{ActivateJob, Activated, DeactivateJob, Deactivated};
#[cfg(feature = "unstable-drafts")]
pub use ext::background_progress::Progress;
#[cfg(feature = "unstable-drafts")]
pub use ext::background_state_context::{LoadJob, SaveJob};
pub use ext::configurable_audio_ports::{
    ConfigurationRequest, PluginConfigurableAudioPorts, PortDetails,
};
pub use ext::context_menu::{
    ContextMenuBuilder, ContextMenuItem, ContextMenuItemKind, ContextMenuTarget, HostContextMenu,
    PluginContextMenu,
};
#[cfg(feature = "unstable-drafts")]
pub use ext::extensible_audio_ports::PluginExtensibleAudioPorts;
#[cfg(feature = "unstable-drafts")]
pub use ext::flush_events::PluginFlushEvents;
#[cfg(feature = "unstable-drafts")]
pub use ext::gain_adjustment_metering::PluginGainAdjustmentMetering;
pub use ext::gui::{
    Embedding, GuiClosed, GuiNotices, GuiSize, HostGui, PluginGui, ResizeHints, UnknownWindowApi,
    WindowApi,
};
pub use ext::latency::PluginLatency;
#[cfg(feature = "unstable-drafts")]
pub use ext::mini_curve_display::{
    AxisName, AxisNames, CurveData, CurveHints, CurveKind, PluginMiniCurveDisplay,
};
pub use ext::note_name::{NoteName, NoteNames, PluginNoteName};
pub use ext::note_ports::{NoteDialect, NotePortInfo, NotePortInfos, PluginNotePorts};
#[cfg(feature = "unstable-drafts")]
pub use ext::octave_number::PluginOctaveNumber;
pub use ext::param_indication::{AutomationState, PluginParamIndication};
pub use ext::params::{ParamInfo, ParamInfos, PluginParams};
#[cfg(feature = "unstable-drafts")]
pub use ext::params_origin::PluginParamsOrigin;
#[cfg(unix)]
pub use ext::posix_fd_support::{Fds, PluginPosixFdSupport};
pub use ext::preset_load::{PluginPresetLoad, PresetLocation, PresetLocationOwned};
#[cfg(feature = "unstable-drafts")]
pub use ext::project_location::{
    LocationKind, PluginProjectLocation, ProjectLocationElement, TrackKind,
};
pub use ext::remote_controls::{
    Pages, PluginRemoteControls, REMOTE_CONTROLS_PER_PAGE, RemoteControlsPage,
};
pub use ext::render::{PluginRender, RenderMode};
#[cfg(feature = "unstable-drafts")]
pub use ext::resource_directory::{Collect, DirectoryAccess, Files, PluginResourceDirectory};
#[cfg(feature = "unstable-drafts")]
pub use ext::scratch_memory::ScratchPool;
pub use ext::state::PluginState;
pub use ext::state_context::{PluginStateContext, StateContext};
pub use ext::surround::{PluginSurround, SurroundChannel, speaker_arrangement};
pub use ext::tail::{PluginTail, tail_from_raw};
pub use ext::thread_pool::HostThreadPool;
pub use ext::timer_support::{PluginTimerSupport, Timer, Timers};
pub use ext::track_info::{PluginTrackInfo, TrackInfo};
#[cfg(feature = "unstable-drafts")]
pub use ext::transport_control::TransportRequest;
#[cfg(feature = "unstable-drafts")]
pub use ext::triggers::{PluginTriggers, TriggerEvent, TriggerInfo, Triggers};
#[cfg(feature = "unstable-drafts")]
pub use ext::tuning::{HostTuning, HostTuningPool, PluginTuning, TuningEvent, TuningInfo};
#[cfg(feature = "unstable-drafts")]
pub use ext::undo::{Delta, PluginUndoContext, PluginUndoDelta, UndoDeltaProperties, UndoEvent};
pub use ext::voice_info::{PluginVoiceInfo, VoiceInfo};
#[cfg(feature = "unstable-drafts")]
pub use ext::webview::PluginWebview;
pub use factory::plugin_factory::{PluginDescriptors, PluginFactory};
#[cfg(feature = "unstable-drafts")]
pub use factory::plugin_invalidation::{InvalidationSource, PluginInvalidationFactory, Sources};
#[cfg(feature = "unstable-drafts")]
pub use factory::plugin_state_converter::{
    ConverterDescriptors, PluginStateConverterFactory, StateConverter, StateConverterDescriptor,
};
pub use factory::preset_discovery::{
    Created, Declarations, Filetype, IndexerInfo, Location, MetadataReceiver,
    PresetDiscoveryFactory, PresetFlags, Provider, ProviderDescriptor, ProviderDescriptors, Ready,
    Soundpack,
};
pub use fixedpoint::{BEATTIME_FACTOR, BeatTime, OutOfFixedRange, SECTIME_FACTOR, SecTime};
#[cfg(feature = "unstable-drafts")]
pub use host::Hover;
pub use host::{
    DEFAULT_COMMAND_CAPACITY, DEFAULT_FLUSH_CAPACITY, DEFAULT_LOG_CAPACITY,
    DEFAULT_MAX_COMMAND_BYTES, Host, HostEvent, LogSeverity, MAX_LOG_CAPACITY,
    MAX_LOG_MESSAGE_BYTES, Notices, PluginLog,
};
pub use id::Id;
#[cfg(feature = "unstable-drafts")]
pub use plugin::{Activating, Deactivating, Transition, Unfinished};
pub use plugin::{
    Active, Audio, AudioThread, Counts, Descriptor, Inactive, InstanceId, Main, Plugin,
    PluginClosed, Processing, Processor, ProcessorCounts, RawInterface, State,
};
pub use process::{OutEvents, OutEventsIter, Process, ProcessStatus};
pub use search::{CLAP_FILE_EXTENSION, Origin, Os, SearchEnv, SearchPath, search_paths};
pub use string_sizes::{CLAP_NAME_SIZE, CLAP_PATH_SIZE};
pub use timestamp::Timestamp;
pub use universal_plugin_id::UniversalPluginId;
pub use version::Version;

pub use raw_window_handle;
pub use rgb;
pub use tutti_buffers;
pub use tutti_events;
pub use tutti_midi1;
pub use tutti_param;
pub use tutti_rt_main_thread;
pub use tutti_ump;
pub use tutti_units;

pub use error::{Error, ErrorKind, Failed, IncompatibleVersion, UnknownValue};
pub use events::EventFlags;
pub use ext::audio_ports::{AudioPortFlags, AudioPortsRescan};
#[cfg(feature = "unstable-drafts")]
pub use ext::mini_curve_display::MiniCurveChanged;
pub use ext::note_ports::{NoteDialects, NotePortsRescan};
pub use ext::params::{ParamClear, ParamInfoFlags, ParamRescan};
#[cfg(unix)]
pub use ext::posix_fd_support::PosixFdFlags;
#[cfg(feature = "unstable-drafts")]
pub use ext::resource_directory::DirectoryAccesses;
pub use ext::surround::ChannelMask;
pub use ext::track_info::TrackFlags;
#[cfg(feature = "unstable-drafts")]
pub use ext::triggers::{TriggerClear, TriggerInfoFlags, TriggerRescan};
pub use ext::voice_info::VoiceInfoFlags;
pub use host::{Changed, HostExtensions, Requests};

/// Without the `unstable-drafts` feature none of the draft items exist: each block names one and
/// fails to compile for that reason (E0432 an unresolved import, E0599 a missing variant, constant
/// or method).
///
/// ```compile_fail,E0432
/// use tutti_clap::EVENT_SPACE_TRIGGERS;
/// ```
///
/// ```compile_fail,E0432
/// use tutti_clap::ScratchPool;
/// ```
///
/// ```compile_fail,E0599
/// let _ = tutti_clap::HostExtensions::UNDO;
/// ```
///
/// ```compile_fail,E0599
/// fn triggers(entry: &tutti_clap::Entry) {
///     let _ = entry.plugin_invalidation_factory();
/// }
/// ```
///
/// ```compile_fail,E0599
/// fn background(plugin: tutti_clap::Plugin<tutti_clap::Inactive>) {
///     let _ = plugin.save_in_background(Vec::<u8>::new(), todo!());
/// }
/// ```
#[cfg(not(feature = "unstable-drafts"))]
const _DRAFTS_ARE_ABSENT: () = ();

/// A plugin whose background activation is running is `Plugin<Activating>`: it has no `activate`
/// and no `params` of an inactive plugin, which would race the job.
///
/// ```compile_fail,E0599
/// use tutti_clap::{Activating, Plugin};
/// fn racing(plugin: Plugin<Activating>) {
///     let _ = plugin.activate::<f32>(todo!(), todo!(), todo!(), todo!());
/// }
/// ```
///
/// ```compile_fail,E0599
/// use tutti_clap::{Activating, Plugin};
/// fn racing(plugin: &mut Plugin<Activating>) {
///     let _ = plugin.params();
/// }
/// ```
#[cfg(feature = "unstable-drafts")]
const _TRANSITIONS_HAVE_NO_INACTIVE_CALLS: () = ();

/// Compiles the examples of `README.md`.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

/// Compiles the example of the repository's `README.md`, which uses this crate.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
struct RepositoryReadmeDoctests;

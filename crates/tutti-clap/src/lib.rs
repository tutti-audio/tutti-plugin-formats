#![cfg_attr(docsrs, feature(doc_cfg))]
//! A safe Rust host binding to [CLAP](https://github.com/free-audio/clap) 1.2.10, the CLever Audio Plugin API.
//!
//! This crate is for the author of a *host*: it loads a `.clap` library, lists its plugins, creates,
//! activates and processes them, and records what a plugin asks of its host. It is a plain mirror of CLAP's
//! own design: one module per CLAP header, CLAP's names (without the `clap_` prefix and the `get_` verb),
//! and CLAP's threading rules written as types, so a call that CLAP forbids on a thread or in a plugin state
//! does not compile.
//!
//! It is not
//!
//! - a plugin SDK: it binds the host side only (it never builds a `clap_plugin`);
//! - a host: it holds no policy. It starts no thread, runs no event loop, scans no directory for plugins,
//!   saves nothing to disk and opens no audio device. The app calls the plugin, and the app does what a
//!   plugin asks of its host ([The host side](#the-host-side-a-poll-loop));
//! - a binding of another format: a type of this crate is shared with no other plugin-format crate.
//!
//! # I want to...
//!
//! | I want to | Read |
//! |---|---|
//! | list the plugins of a `.clap` file | [Quick start](#quick-start) steps 1 and 2, [`examples/list_plugins.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/list_plugins.rs), [`PluginFactory::descriptors`](factory::plugin_factory::PluginFactory::descriptors) |
//! | know which folders to search for `.clap` files, and which file a bundle opens | [`search::search_paths`], [`search::SearchEnv`], [`entry::module_file`] |
//! | run a plugin on a block of audio | [Quick start](#quick-start), [`examples/offline_render.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/offline_render.rs), [`process`] |
//! | build the audio buffers from the plugin's ports | [`ext::audio_ports`] ("Building the buffers") |
//! | run a plugin in real time, on two threads | [A real-time host](#a-real-time-host), [Threads](#threads), [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/realtime_host.rs) |
//! | send a parameter change or a note to the audio thread without allocating | [`events`] ("Building a block's events without allocating"), [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/realtime_host.rs) |
//! | set, read and list parameters | [`ext::params`] |
//! | save and load a plugin's state | [`ext::state`] |
//! | open the plugin's window | [`ext::gui`] |
//! | handle what a plugin asks of its host (restart, callback, rescan, ...) | [The host side: a poll loop](#the-host-side-a-poll-loop), [Acting on notices](#acting-on-notices), [`host`] |
//! | restart a plugin (a sample-rate change, a `RESTART` notice) | [Acting on notices](#acting-on-notices) |
//! | handle an error, or keep the plugin a failed call consumed | [Errors](#errors), [`Error`] |
//! | know which thread may call what | [Threads](#threads), [`plugin`] |
//! | keep an app's value with a plugin, set before the plugin's first state-changing call | [`Plugin::set_bound_value`](plugin::Plugin::set_bound_value) (the bind point and the drop order), [`Plugin::raw_plugin`](plugin::Plugin::raw_plugin) |
//! | depend on this crate | the repository README ("Installing") |
//!
//! # Quick start
//!
//! Load an effect, activate it, run a block of a sine wave through it and shut it down. This is the offline
//! shape: one thread plays the part of the main thread and the audio thread. A real-time host does the same
//! with the [`Processor`](plugin::Processor) moved to its audio callback ([below](#a-real-time-host)).
//!
//! ```
//! use tutti_clap::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
//! use tutti_clap::entry::Entry;
//! use tutti_clap::events::EventCapacity;
//! use tutti_clap::host::{Host, Requests};
//! use tutti_clap::plugin_features::AUDIO_EFFECT;
//! use tutti_clap::process::Process;
//! use tutti_clap::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
//! use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
//! use tutti_clap::tutti_units::{Frame, SampleRate, Samples};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let path = tutti_clap_test_plugin::library_path();
//! // 1. Open the library (`path` is the path of any `.clap` file: a `&str` or a `PathBuf`) and find its
//! //    plugin factory. Loading runs the library's code: see "Trust" below.
//! let entry = Entry::open(path)?;
//! let factory = entry.plugin_factory().ok_or("the library has no plugins")?;
//!
//! // 2. Pick a plugin. A descriptor is an owned copy; one that cannot be read is an error to skip.
//! let descriptor = factory
//!     .descriptors()
//!     .filter_map(Result::ok)
//!     .find(|d| d.features.iter().any(|f| f == AUDIO_EFFECT))
//!     .ok_or("no audio effect")?;
//!
//! // 3. Make a host (on the main thread: the marker is the proof) and create the plugin with it.
//! let main = MainThreadMarker::new().ok_or("not on the main thread")?;
//! let host = Host::new(main, "my-host", "0.1")?;
//! let plugin = factory.create_plugin(&host, &descriptor.id, None)?;
//!
//! // 4. Activate it: this splits the main-thread handle from the audio-thread `Processor`. A refused
//! //    activation gives the inactive plugin back (`Failed::into_inner`).
//! const BLOCK: usize = 64;
//! let (mut plugin, mut processor) = plugin.activate(
//!     SampleRate::new(48_000.0).ok_or("rate")?,
//!     Samples::new(1),
//!     MaxBlock::new(Samples::new(BLOCK)).ok_or("block")?,
//!     EventCapacity::new(16, 256),
//! )?;
//!
//! // 5. Take the audio-thread role for the run, start processing, and process blocks. This thread is both
//! //    the main thread and the audio thread, so the role is taken with `enter_on_main_thread`: the `AudioThread`
//! //    keeps the plugin borrowed and gives it back beside it (as `split_at_mut` gives two halves). The
//! //    plugin declares one stereo input and one stereo output; a host reads `plugin.audio_ports()` before it activates and builds the buffers from what it finds.
//! let (mut audio, active) = plugin.enter_on_main_thread(&mut processor)?;
//! audio.start_processing()?;
//! let sine: Vec<f32> = (0..2 * BLOCK).map(|i| ((i % BLOCK) as f32 * 0.05).sin()).collect();
//! let mut out = vec![0.0f32; 2 * BLOCK];
//! for block in 0..4 {
//!     let input = [AudioInput::Buffer(AudioBuffer::from(Planes::new(&sine, ChannelCount::STEREO)?))];
//!     let mut output = [AudioBufferMut::from(PlanesMut::new(&mut out, ChannelCount::STEREO)?)];
//!     audio.process(
//!         Process::<f32>::new(Samples::new(BLOCK))
//!             .steady_time(Frame::new(block * BLOCK as u64))
//!             .audio_inputs(&input)
//!             .audio_outputs(&mut output),
//!     )?;
//!
//!     // 6. After a call into the plugin, read what it told the host: the main-thread calls go through
//!     //    the `&mut Plugin` that `enter_on_main_thread` returned.
//!     if active.take_notices().requests.contains(Requests::CALLBACK) {
//!         active.on_main_thread();
//!     }
//! }
//! let peak = out.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
//! println!("peak {peak}");
//! # let in_peak = sine.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
//! # assert!((peak - 2.0 * in_peak).abs() < 1e-4, "the test plugin doubles its input");
//!
//! // 7. Let go of the role, then deactivate (the borrow ends when `audio` drops). Dropping the
//! //    plugin deactivates and destroys it as well; `deactivate` and `close` say what went wrong. They
//! //    hand the plugin back in their error, which makes it `!Send`: `?` works here because `main`
//! //    returns `Box<dyn Error>`, and in a function that returns `tutti_clap::Error` (`From<Failed>`). Into
//! //    `anyhow` or a `Box<dyn Error + Send + Sync>`, write `.map_err(|failed| failed.into_parts().1)?`
//! //    (see "Errors" below).
//! audio.stop_processing()?;
//! drop(audio);
//! let plugin = plugin.deactivate()?;
//! plugin.close()?;
//! # Ok(())
//! # }
//! ```
//!
//! The block runs only because the test plugin of this repository is a plugin that doubles its input: the
//! doctest above loads it, so a plugin library must be built before the doctests run (see the repository
//! README). The test plugin's parameters answer fixed values (`params.value` is the same whatever a
//! parameter event set); it records what the host sent instead, so do not use it to check that an event
//! arrived. [`examples/list_plugins.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/list_plugins.rs)
//! and
//! [`examples/offline_render.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/offline_render.rs)
//! take the path of any `.clap` file.
//!
//! # The lifecycle
//!
//! A plugin goes through CLAP's states, and the state is a type parameter of [`Plugin`](plugin::Plugin):
//!
//! | Step | Call | Gives | Thread |
//! |---|---|---|---|
//! | open the library | [`Entry::open`](entry::Entry::open) | an [`Entry`](entry::Entry), `init` called once per library file | any |
//! | find the plugins | [`Entry::plugin_factory`](entry::Entry::plugin_factory), [`PluginFactory::descriptors`](factory::plugin_factory::PluginFactory::descriptors) | owned [`Descriptor`](plugin::Descriptor)s | any |
//! | describe the host | [`Host::new`](host::Host::new) and its `with_*`/`offer*` builders | a [`Host`](host::Host) | main |
//! | create | [`PluginFactory::create_plugin`](factory::plugin_factory::PluginFactory::create_plugin) | a [`Plugin<Inactive>`](plugin::Plugin) | main |
//! | inspect | `plugin.audio_ports()`, `params()`, `state()` and the other [extension accessors](ext) | views, valid while inactive | main |
//! | activate | [`Plugin::activate`](plugin::Plugin::activate) | a `Plugin<Active>` and a [`Processor`](plugin::Processor) | main |
//! | take the role | [`Processor::enter`](plugin::Processor::enter) | an [`AudioThread`](plugin::AudioThread), held for one block | audio |
//! | process | [`AudioThread::start_processing`](plugin::AudioThread::start_processing), [`process`](plugin::AudioThread::process) per block, [`stop_processing`](plugin::AudioThread::stop_processing) | a [`ProcessStatus`](process::ProcessStatus) | audio |
//! | deactivate | [`Plugin::deactivate`](plugin::Plugin::deactivate) | the `Plugin<Inactive>` again | main |
//! | destroy | [`Plugin::close`](plugin::Plugin::close), or drop | | main |
//!
//! The typestate removes the calls CLAP forbids in a state: an inactive plugin has no `process`, an active
//! one cannot be activated again, and the calls of the audio thread belong to [`AudioThread`](plugin::AudioThread), not
//! to the main-thread handle. The examples under ["The typestate's edges"](#the-typestates-edges) fail to
//! compile, each for that reason.
//!
//! **Closing.** [`Plugin::close`](plugin::Plugin::close) deactivates (if active) and destroys the plugin
//! without waiting, and gives the plugin back in a [`Failed`] (kind [`ErrorKind::Busy`]) while another
//! thread is in a block or a background job is in a call. Dropping a plugin does the same but *waits* for the
//! block in flight. In both, CLAP's order holds: the gui is destroyed first, then the plugin is deactivated
//! (stopping processing first if it was started), then destroyed; the library is unloaded after the last
//! plugin and the last [`Entry`](entry::Entry) are gone, and `deinit` runs then.
//!
//! **Panics.** Dropping a `Plugin` never panics: a thread that is both the plugin's main thread and its audio
//! thread takes the role with [`Plugin::enter_on_main_thread`](plugin::Plugin::enter_on_main_thread), whose
//! [`AudioThread`](plugin::AudioThread) keeps the plugin borrowed, so the borrow keeps the plugin from being
//! dropped or moved by name. A plugin swapped out of the returned `&mut Plugin` (`mem::replace`, `mem::swap`)
//! and dropped while the role is held is torn down when the role ends: the `AudioThread`'s drop, on that
//! thread, stops processing if it was started, deactivates and destroys it in the usual order. An
//! `AudioThread` forgotten with `mem::forget` never ends, so the plugin it was waiting to tear down is
//! leaked (a `tracing` error names it when the activation's last handle goes). A [`Processor`](plugin::Processor) panics when
//! dropped inside a real-time scope in a debug build (`tutti_rt_scope::RtScope`: the app's audio block); it
//! is not reachable from code that holds an [`AudioThread`](plugin::AudioThread) for one block only, which is
//! the rule below. A panic in a plugin callback of the host side is caught and counted
//! ([`Counts::panics`](plugin::Counts::panics)), never unwound into C.
//!
//! # A real-time host
//!
//! The [`Processor`](plugin::Processor) is `Send`: activate on the main thread, move it to the audio thread
//! and call [`enter`](plugin::Processor::enter) once per block. Hold the [`AudioThread`](plugin::AudioThread)
//! for **one block**, never across blocks: [`deactivate`](plugin::Plugin::deactivate) and the drop of the
//! plugin wait for the block in flight, and wait that long again if the guard is kept. `enter` itself never
//! waits: it answers [`ErrorKind::Gone`] after the activation ended and [`ErrorKind::Busy`] while the main
//! thread deactivates, and the callback outputs silence for that block.
//!
//! ```no_run
//! use tutti_clap::audio_buffer::AudioBufferMut;
//! use tutti_clap::plugin::Processor;
//! use tutti_clap::process::Process;
//! use tutti_clap::tutti_buffers::{ChannelCount, PlanesMut};
//! use tutti_clap::tutti_units::Samples;
//!
//! // The body of an audio callback that owns `processor` and fills one planar stereo block (the first half is the left channel).
//! fn callback(processor: &mut Processor, block: &mut [f32]) {
//!     let frames = block.len() / 2;
//!     let mut audio = match processor.enter() {
//!         Ok(audio) => audio,
//!         Err(error) => {
//!             // `Gone` or `Busy` is transient (the main thread is deactivating): silence for the block.
//!             // `MainThread` is a setup error that never clears: this callback runs on the plugin's own
//!             // thread, so the app must take the role there with `Plugin::enter_on_main_thread` or run the callback
//!             // on another thread. Report it, never swallow it.
//!             debug_assert!(error.kind() != tutti_clap::ErrorKind::MainThread, "{error}");
//!             block.fill(0.0);
//!             return;
//!         }
//!     };
//!     if !audio.is_processing() && audio.start_processing().is_err() {
//!         block.fill(0.0);
//!         return;
//!     }
//!     let Ok(planes) = PlanesMut::new(block, ChannelCount::STEREO) else { return };
//!     let mut out = [AudioBufferMut::from(planes)];
//!     let _ = audio.process(Process::<f32>::new(Samples::new(frames)).audio_outputs(&mut out));
//! }   // `audio` drops here: the role is released at the end of the block
//! ```
//!
//! Nothing in `enter`, `process`, `start_processing` or the other [`AudioThread`](plugin::AudioThread) calls
//! allocates, frees, locks or waits: the buffers the C event structs need are reserved at
//! [`activate`](plugin::Plugin::activate) from its [`EventCapacity`](events::EventCapacity), and a full
//! list is counted, never waited on. Drop the [`Processor`](plugin::Processor) on a control thread, after
//! the stream stopped: it releases the activation's scratch if the plugin is already gone.
//!
//! **The binding marks the audio thread.** Every audio-thread call it makes into the plugin
//! ([`start_processing`](plugin::AudioThread::start_processing), [`process`](plugin::AudioThread::process),
//! [`stop_processing`](plugin::AudioThread::stop_processing), [`reset`](plugin::AudioThread::reset), and the
//! `[audio-thread]` calls of the views [`AudioThread`](plugin::AudioThread) hands out: `params` and `flush_events`
//! `flush`, `tail` `get`, `audio_ports_activation` `set_active`, `gain_adjustment_metering` `get`) runs inside a
//! [`RealtimeScope`](tutti_rt_scope::RealtimeScope), for exactly the call and nested in the app's own if it
//! entered one. So `RealtimeScope::is_inside()` is true in the plugin's processing, and a blocking
//! `tutti_rt_lock` lock or a freed `ControlDrop` there panics in a debug build, with nothing for the app to
//! do. The main-thread calls enter none. A call made through a raw extension pointer
//! ([`raw_extension`](plugin::AudioThread::raw_extension)) is the caller's: it enters a scope itself.
//!
//! **Two threads.** The whole arrangement, which
//! [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/realtime_host.rs)
//! runs end to end against any `.clap` file:
//!
//! 1. The main thread makes the [`Host`](host::Host) with a [`with_notify`](host::Host::with_notify) wake
//!    (a bounded channel's `try_send`, an eventfd write: nothing that allocates, locks or waits, because the
//!    audio thread may raise it), creates the plugin, reads its ports and
//!    [`activate`](plugin::Plugin::activate)s it. It keeps the `Plugin<Active>`, which is `!Send`.
//! 2. It moves the [`Processor`](plugin::Processor) into the audio thread's closure. The closure calls
//!    [`enter`](plugin::Processor::enter) once per block, and on its end **returns the `Processor`** (through
//!    `JoinHandle::join`), so it is dropped on a control thread and can be handed to nothing else by accident.
//! 3. The main thread polls ([the loop below](#the-host-side-a-poll-loop)) on the wake or on a short timeout.
//!    Everything it does to the plugin meanwhile (parameters, state, gui, notices) is allowed while the audio
//!    thread runs blocks: [the table under "Threads"](#what-may-run-while-another-thread-holds-the-role) says
//!    which calls are.
//! 4. To stop, it tells the audio thread to end (an `AtomicBool`), joins it to get the `Processor` back,
//!    then [`deactivate`](plugin::Plugin::deactivate)s and [`close`](plugin::Plugin::close)s. `deactivate`
//!    stops processing itself: the audio thread need not call
//!    [`stop_processing`](plugin::AudioThread::stop_processing) first.
//!
//! A parameter change or a note reaches the audio thread through a queue the app allocated before the first
//! block, and becomes the block's input events in a list that was allocated with the thread: see
//! [Building a block's events without allocating](events#building-a-blocks-events-without-allocating).
//! # Threads
//!
//! CLAP annotates every call `[main-thread]`, `[audio-thread]` or `[thread-safe]`; this crate checks the
//! annotations with types.
//!
//! | Thread | Types | Rule |
//! |---|---|---|
//! | main | [`Host`](host::Host), [`Plugin<S>`](plugin::Plugin), every extension view, the errors that hand a plugin back | `!Send` and `!Sync`. [`Host::new`](host::Host::new) is the one call that takes a [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker); every other main-thread call goes through the `Host` or a `Plugin` made with it |
//! | audio | [`Processor`](plugin::Processor) (`Send + Sync`: it moves to the callback) and the [`AudioThread`](plugin::AudioThread) it hands out | one holder at a time; `AudioThread` is `!Send` and so are the views taken from it |
//! | any | [`Entry`](entry::Entry), the factories, [`Error`], the plain data records | `Send`, `Sync` where the item's rustdoc says so |
//!
//! A [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker) is the proof that the calling thread is the
//! main thread. Make it where the app's main-thread code starts, with
//! [`MainThreadMarker::new`](tutti_rt_main_thread::MainThreadMarker::new) (`None` on any other thread). A
//! plugin hosted inside another application, or a test harness whose tests run on threads it spawned, makes it
//! with the `unsafe` `new_unchecked`: that thread then acts as the main thread for as long as the marker
//! lives. A [`Host`](host::Host) records its thread, and a plugin made with it is the main thread's.
//!
//! ## What may run while another thread holds the role
//!
//! While the audio thread holds the role (inside a block), the main thread keeps working. The binding takes the
//! role's lock in the calls below only; it takes it in nothing else.
//!
//! | Main-thread call on a `Plugin<Active>` while another thread holds the role | Answer |
//! |---|---|
//! | the `[main-thread]` methods of the extension views (`params()` reads, `state()` save and load, `gui()`, `audio_ports()`, `latency()`, ...) | run at once: CLAP allows every `[main-thread]` call during `process`, and the binding adds no lock. What the plugin makes of a state save beside its own `process` is the plugin's rule |
//! | [`take_notices`](plugin::Plugin::take_notices), [`host_events`](plugin::Plugin::host_events), [`on_main_thread`](plugin::Plugin::on_main_thread), [`update_track_info`](plugin::Plugin::update_track_info), the counters | run at once: they read what the callbacks recorded |
//! | [`timers`](plugin::Plugin::timers), [`fds`](plugin::Plugin::fds) | run at once; while the guard lives, the plugin's own registration calls are refused and counted in [`busy_calls`](plugin::Counts::busy_calls) |
//! | [`deactivate`](plugin::Plugin::deactivate), and dropping the plugin | **wait** for the block in flight to end, then run. A thread that holds an [`AudioThread`](plugin::AudioThread) of [`enter_on_main_thread`](plugin::Plugin::enter_on_main_thread) cannot call them by name (the `AudioThread` keeps the plugin borrowed); a plugin swapped out of the returned borrow and dropped there is torn down when the `AudioThread` ends |
//! | [`close`](plugin::Plugin::close) | **never waits**: gives the plugin back in a [`Failed`] (`Busy`) while the role is held |
//! | the calls of an inactive plugin (`flush`, port configuration, `activate`) | do not exist on a `Plugin<Active>`: the types remove them |
//!
//! The audio thread's own [`enter`](plugin::Processor::enter) never waits either: it answers `Busy` while the
//! main thread is deactivating, and `Gone` after. On the plugin's own main thread it answers
//! [`MainThread`](ErrorKind::MainThread): a thread that is both main and audio thread (an offline bounce)
//! takes the role with [`Plugin::enter_on_main_thread`](plugin::Plugin::enter_on_main_thread), and calls the plugin's main-thread
//! methods through the `&mut Plugin` that `enter_on_main_thread` returns beside the `AudioThread`.
//!
//! The plugin is C code, and plugins commonly break CLAP's annotations. A plugin may call a host callback on
//! any thread; the binding **records** what it can from any thread (a notice raised is a wait-free atomic
//! write), and runs a `[main-thread]` callback only on the plugin's main thread, outside a block: a call from
//! another thread, or from inside `process` on the offline path where the main thread also holds the audio
//! role, is refused with CLAP's C fallback (`false`, or nothing) and counted in
//! [`Counts::wrong_thread_calls`](plugin::Counts::wrong_thread_calls). A plugin that makes such a call has a bug, and the
//! count is how an app sees it. A callback's panic is caught and counted in
//! [`Counts::panics`](plugin::Counts::panics).
//!
//! The auto traits are pinned:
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
//! is_send::<tutti_clap::Failed<tutti_clap::plugin::Inactive>>();
//! ```
//!
//!
//! # The host side: a poll loop
//!
//! A plugin tells its host things: "call me back on the main thread", "my latency changed", "rescan my
//! parameters", "clear what you hold for this parameter". CLAP delivers them as host callbacks, mostly from
//! inside a call the host itself made, or from the plugin's own threads. The binding never runs app code in
//! such a callback. It **records** the call, and the app **reads** the record after the call returns. There
//! are two carriers, by the kind of the call:
//!
//! - **Levels** ([`Notices`](host::Notices), read by [`Plugin::take_notices`](plugin::Plugin::take_notices)):
//!   a fact that something needs attention ([`Requests`](host::Requests): restart, process, callback,
//!   params flush; [`Changed`](host::Changed): latency, tail, state, timers, ...; and the flags of a rescan,
//!   ORed). Raising one twice before a take is one notice, and raising is wait-free from any thread, the audio
//!   thread included.
//! - **Commands** ([`HostEvent`](host::HostEvent), read one at a time by
//!   [`Plugin::host_events`](plugin::Plugin::host_events)): a main-thread call whose data and order
//!   matter (`params.clear`, preset load results, and with the drafts undo and transport requests). They go
//!   in a bounded queue of [`Host::with_command_capacity`](host::Host::with_command_capacity) slots; a command made
//!   while it is full is **lost**, counted in
//!   [`Counts::host_events_lost`](plugin::Counts::host_events_lost), never waited on.
//!
//! A [`Host::with_notify`](host::Host::with_notify) wake tells the app that a notice was raised off the main
//! thread (`request_process` and `request_callback` come from `process`, so the wake may run on the audio
//! thread and must not allocate, lock or wait: unpark a thread, write an eventfd). It fires at most once
//! between two takes. A notice raised on the main thread, which includes every call the app's own thread
//! makes into the plugin, has no wake: the app reads after the call returns.
//!
//! So the app's loop is, **after every call into the plugin on the main thread and after every block**
//! (and when the wake fires):
//!
//! 1. [`take_notices`](plugin::Plugin::take_notices), and act on what it names;
//! 2. on [`Requests::CALLBACK`](host::Requests::CALLBACK), call
//!    [`on_main_thread`](plugin::Plugin::on_main_thread);
//! 3. drain [`host_events`](plugin::Plugin::host_events) until it answers `None`.
//!
//! ```
//! use tutti_clap::host::{Changed, HostEvent, Notices, Requests};
//! use tutti_clap::plugin::{Plugin, State};
//!
//! /// What an app does when the plugin's wake fires, or after a call into the plugin.
//! fn poll<S: State>(plugin: &mut Plugin<S>) -> Notices {
//!     let notices = plugin.take_notices();
//!     if notices.requests.contains(Requests::CALLBACK) {
//!         plugin.on_main_thread();
//!     }
//!     if notices.changed.contains(Changed::STATE_DIRTY) {
//!         // `Host::offer(HostExtensions::STATE)` promised this: save the state again.
//!     }
//!     for event in plugin.host_events() {
//!         match event {
//!             HostEvent::ParamsClear { param_id, flags } => {
//!                 println!("clear {flags:?} of {param_id:?}")
//!             }
//!             // `HostEvent` is `#[non_exhaustive]`, and a variant exists only for a duty the app offered.
//!             _ => {}
//!         }
//!     }
//!     // What else a plugin lost is a count, not an event.
//!     let _lost = plugin.counts().host_events_lost;
//!     notices
//! }
//! # let _ = poll::<tutti_clap::plugin::Inactive>;
//! ```
//!
//! **Offering is a promise.** [`Host::with_extensions`](host::Host::with_extensions) (with a
//! [`HostExtensions`](host::HostExtensions) flag) and the `offer_*` builders tell a plugin which host
//! extensions exist; a plugin told that timers exist waits for `on_timer`. Each flag's rustdoc names the
//! notice, change or event the app then reads and what it does. An extension the app does not offer is
//! answered `null`, exactly as a host without it does. The host extensions the binding **always** offers,
//! because their duty is the binding's own, are:
//!
//! | Extension | What the plugin gets |
//! |---|---|
//! | `clap.log` | its messages go to `tracing` (see below) |
//! | `clap.thread-check` | `is_main_thread` is true on the plugin's main thread (also while that thread holds the role offline, where both answers are true); `is_audio_thread` is true on the thread that holds the plugin's [`AudioThread`](plugin::AudioThread), and on the main thread while it holds the role to deactivate |
//! | `clap.event-registry` | the id of an event space by name: `clap.core` is space 0, and with the drafts, the draft event spaces; any other name answers `false` and `UINT16_MAX` |
//! | `clap.background-progress` (drafts) | the progress and cancel of a background job |
//!
//! **Where a plugin's log goes.** A message logged off the audio thread becomes a `tracing` event with the
//! target `tutti_clap::plugin` and the fields `instance` (the plugin's [`InstanceId`](plugin::InstanceId))
//! and `severity` (CLAP's value), at `DEBUG`, `INFO` or `WARN` for those severities and `ERROR` for every
//! other. A message logged on a thread that holds the role through
//! [`enter`](plugin::Processor::enter) (the audio thread) never reaches `tracing`, whose subscriber may
//! allocate, lock or write a file: it goes into the thread's real-time log of
//! [`tutti_rt_log`](https://github.com/tutti-audio/tutti-rt), with the same target and fields and the text
//! cut at 1024 bytes. The app's audio thread sets that log's level
//! (`tutti_rt_log::set_max_level`; a thread starts at `OFF`, so without it nothing is kept), flushes it into a
//! ring (`Sender::flush`) after its call, and a control thread emits each record
//! (`tutti_rt_log::emit`). With only a `tracing` subscriber installed, the audio thread's messages are not
//! seen. A message that is null or not UTF-8 is dropped.
//!
//! **What the app must answer** is a host trait: [`HostGui`](ext::gui::HostGui),
//! [`HostContextMenu`](ext::context_menu::HostContextMenu) and
//! [`HostThreadPool`](ext::thread_pool::HostThreadPool) (and, with the drafts, the tuning traits), each
//! registered on the [`Host`](host::Host) with an `offer_*` builder. A plugin's call that needs an answer at
//! once (a gui request, a thread pool task) runs a method of the trait on the thread CLAP specifies; each
//! trait's rustdoc names it. A [`HostGui`](ext::gui::HostGui) call made while another of its calls is running is not
//! re-entered: it answers CLAP's fallback (`false`).
//!
//! # Acting on notices
//!
//! [`take_notices`](plugin::Plugin::take_notices) names what the plugin asks. What the app does for each
//! [`Requests`](host::Requests) flag:
//!
//! | Notice | What the app does |
//! |---|---|
//! | `CALLBACK` | call [`on_main_thread`](plugin::Plugin::on_main_thread) on the main thread, once |
//! | `RESTART` | deactivate and activate again: the recipe below |
//! | `PROCESS` | the plugin is asleep ([`ProcessStatus::Sleep`](process::ProcessStatus::Sleep)) and wants blocks again: a host that runs blocks on a schedule has nothing to do; one that stops calling a sleeping plugin starts calling it |
//! | `PARAMS_FLUSH` | the plugin has parameter changes to deliver and no block is coming: while active that means *run a block* (there is no main-thread flush on a `Plugin<Active>`), and while inactive call [`PluginParams::flush`](ext::params::PluginParams::flush) |
//!
//! **Restarting.** `deactivate` and `activate` consume the plugin, and the old [`Processor`](plugin::Processor)
//! lives on the audio thread. So the app stores the plugin by state, in an enum it can take apart, and the
//! transition is: end the audio thread's use of the `Processor` and get it back, `deactivate`, read the ports
//! again (a restart may have changed them), `activate`, give the new `Processor` to the audio thread. A failed
//! call hands the plugin back, so no arm loses it.
//!
//! ```no_run
//! use tutti_clap::Error;
//! use tutti_clap::events::EventCapacity;
//! use tutti_clap::host::Requests;
//! use tutti_clap::plugin::{Active, Inactive, Plugin, Processor};
//! use tutti_clap::tutti_buffers::MaxBlock;
//! use tutti_clap::tutti_units::{SampleRate, Samples};
//!
//! /// The plugin, in the state it is in. A transition takes it out by value and puts what comes back in.
//! enum Slot {
//!     Inactive(Plugin<Inactive>),
//!     Active(Plugin<Active>),
//!     /// Between two states, inside a transition.
//!     Moving,
//! }
//!
//! /// Restarts the plugin when it asked to.
//! ///
//! /// `end_audio` stops the audio thread's blocks and returns the `Processor` it held (a `join`);
//! /// `start_audio` hands the new one over.
//! fn restart_if_asked(
//!     slot: &mut Slot,
//!     rate: SampleRate,
//!     max_block: MaxBlock,
//!     end_audio: impl FnOnce() -> Processor,
//!     start_audio: impl FnOnce(Processor),
//! ) -> Result<(), Error> {
//!     let Slot::Active(plugin) = std::mem::replace(slot, Slot::Moving) else {
//!         return Ok(());
//!     };
//!     if !plugin.take_notices().requests.contains(Requests::RESTART) {
//!         *slot = Slot::Active(plugin);
//!         return Ok(());
//!     }
//!     let old = end_audio();
//!     let mut inactive = match plugin.deactivate() {
//!         Ok(inactive) => inactive,
//!         Err(failed) => {
//!             // Still active; the audio thread would need its `Processor` back to go on.
//!             let (plugin, error) = failed.into_parts();
//!             *slot = Slot::Active(plugin);
//!             return Err(error);
//!         }
//!     };
//!     drop(old); // on a control thread: the old activation is over
//!     // Here: read `inactive.audio_ports()` again and size the buffers.
//!     let _ = &mut inactive;
//!     match inactive.activate(rate, Samples::new(1), max_block, EventCapacity::new(64, 4096)) {
//!         Ok((plugin, processor)) => {
//!             *slot = Slot::Active(plugin);
//!             start_audio(processor);
//!             Ok(())
//!         }
//!         Err(failed) => {
//!             let (plugin, error) = failed.into_parts();
//!             *slot = Slot::Inactive(plugin); // retry later, or drop it
//!             Err(error)
//!         }
//!     }
//! }
//! ```
//!
//! [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/realtime_host.rs)
//! does the same with a real audio thread (run it with `restart` as its last argument to see one).
//!
//! # Errors
//!
//! Every fallible call returns [`Error`]: an [`ErrorKind`] (what sort of failure), a reason (a sentence that
//! names the call) and, when there is one, a [source](std::error::Error::source). `Display` is the reason
//! and does **not** include the source, so walk
//! [`source()`](std::error::Error::source) to print the cause. The kind is what a host acts on; the reason
//! is text for people.
//!
//! | Kind | Whose fault | A host's policy | Returned by |
//! |---|---|---|---|
//! | [`InvalidInput`](ErrorKind::InvalidInput) | the caller's argument: out of range, a NUL, buffers that do not match the declared ports, an event outside CLAP's range, a call off the main thread, a `Processor` of another plugin | fix the call | `activate`, `process`, `Plugin::enter_on_main_thread`, `create_plugin`, `Host::new`, `Entry::open` (a path that is not UTF-8), `update_track_info`, the extension setters that check ranges |
//! | [`Refused`](ErrorKind::Refused) | the plugin or library answered `false` (or null) to a well-formed request, including a header's normal "none" | retry, or tell the user | `Entry::open` (`init` false), `create_plugin` (unknown id, `init` false), `activate`, `start_processing`, `process` (`CLAP_PROCESS_ERROR`), the extension calls that answer `false`, `gui.resize_hints` and `params_origin.get` (the plugin gives none) |
//! | [`Malformed`](ErrorKind::Malformed) | the plugin broke a rule of CLAP's ABI or a header: a null function in an extension the plugin offers, a string that is not UTF-8, a mandatory field that is null or blank, an answer that cannot be | quarantine the plugin | descriptors, port and parameter scans and reads, the extension calls on a plugin whose extension lacks a function, `Entry::open` (a `clap_entry` that lacks `init`, `deinit` or `get_factory`), `start_processing` |
//! | [`Incompatible`](ErrorKind::Incompatible) | the library's or descriptor's `clap_version` is not compatible ([`Error::plugin_version`] has it) | skip the plugin | `Entry::open`, descriptors |
//! | [`NotFound`](ErrorKind::NotFound) | the call names an id or index that does not exist: a port index the plugin lacks, or no `clap_entry` symbol (not a CLAP library) | skip the file, or stop at the last index | `Entry::open`, `port` of the audio, note and audio-ports-config extensions |
//! | [`Io`](ErrorKind::Io) | the library path cannot be resolved, the library cannot be loaded (the source is the loader's error), or a state stream's `Write` or `Read` failed (an `io::Error`) | report | `Entry::open`, the state calls |
//! | [`Panicked`](ErrorKind::Panicked) | a panic was caught in app code the call runs: the `Write` or `Read` of a state stream, or a preset-discovery receiver | fix the app code | the state calls, preset discovery |
//! | [`Busy`](ErrorKind::Busy) | the audio-thread role is held: by another thread (transient: retry later), or by an `AudioThread` that was forgotten (permanent: it never ends), or a background job holds the slot | retry later; for a forgotten `AudioThread`, fix the code that forgot it | `deactivate`, `close`, `Processor::enter`, `Plugin::enter_on_main_thread`, the state calls (only with drafts, while a background job holds the slot) |
//! | [`MainThread`](ErrorKind::MainThread) | `Processor::enter` on the plugin's own main thread: a setup error, never transient | take the role there with `Plugin::enter_on_main_thread(&mut processor)`, or run the audio callback on another thread | `Processor::enter` |
//! | [`Gone`](ErrorKind::Gone) | the activation this [`Processor`](plugin::Processor) belongs to has ended | stop calling it | `Processor::enter` |
//! | [`NotProcessing`](ErrorKind::NotProcessing), [`AlreadyProcessing`](ErrorKind::AlreadyProcessing) | the call is out of order | fix the call | `stop_processing`, `process`; `start_processing` |
//! | [`Unsupported`](ErrorKind::Unsupported) | the plugin does not offer the extension a call builds on (an accessor itself answers `None`) | do without | `ext::surround`, the draft background jobs |
//!
//! **Malformed against Refused.** A `Refused` plugin is working and said no; a `Malformed` one answered
//! something CLAP's header says it must never answer. A host retries or reports the first and may stop
//! using a plugin after the second.
//!
//! A call that consumes a plugin and fails gives it back in [`Failed`]: `Failed<Inactive>` from `activate`,
//! `Failed<Active>` from `deactivate`, `Failed<S>` from `close`. It holds the plugin and the cause, so it is
//! `!Send`. `into_inner` returns the plugin and `into_parts` the plugin and the [`Error`] (which is
//! `Send + Sync`, so it goes into an `anyhow::Error`). Its `Display` says what did not happen and the cause
//! is the `source`, so a chain printer shows each once, as [`std::io::IntoInnerError`] does.
//!
//! **`?` and the handback error.** `Failed` converts into [`Error`] (`From`, dropping the plugin, as
//! `io::IntoInnerError` converts into `io::Error`):
//!
//! - in a function that returns [`Error`] or `Box<dyn std::error::Error>`, `?` works on the handback error
//!   itself;
//! - in one that returns `anyhow::Result` or `Box<dyn Error + Send + Sync>`, `?` cannot convert a `!Send`
//!   error: write `.map_err(Error::from)?` (or `.map_err(|failed| failed.into_parts().1)?`).
//!
//! To keep the plugin (to retry a refused activation, say), take it with `into_inner` or `into_parts` first.
//!
//! An error that passes through `?` still names the call that failed, because every reason is
//! "call: what happened":
//!
//! ```
//! use tutti_clap::entry::Entry;
//! use tutti_clap::events::EventCapacity;
//! use tutti_clap::plugin::{Active, Inactive, Plugin, Processor};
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
//!     Ok(plugin.activate(SampleRate::new(48_000.0).unwrap(), Samples::new(1), max, EventCapacity::new(16, 0))?)
//! }
//! # let _ = start;
//!
//! let error = open("/no/such/library.clap").unwrap_err();
//! assert!(error.reason().starts_with("open the library: "));
//! ```
//!
//! ```
//! # use tutti_clap::ErrorKind;
//! # use tutti_clap::plugin::{Active, Inactive, Plugin, Processor};
//! # use tutti_clap::events::EventCapacity;
//! # use tutti_clap::tutti_buffers::MaxBlock;
//! # use tutti_clap::tutti_units::{SampleRate, Samples};
//! /// Retries an activation that the plugin refused, with a smaller block.
//! fn activate(mut plugin: Plugin<Inactive>) -> Option<(Plugin<Active>, Processor)> {
//!     for block in [4096, 1024, 256] {
//!         match plugin.activate(
//!             SampleRate::new(48_000.0)?,
//!             Samples::new(1),
//!             MaxBlock::new(Samples::new(block))?,
//!             EventCapacity::new(64, 4096),
//!         ) {
//!             Ok(active) => return Some(active),
//!             Err(error) if error.error().kind() == ErrorKind::Refused => plugin = error.into_inner(),
//!             Err(_) => return None,
//!         }
//!     }
//!     None
//! }
//! # let _: fn(Plugin<Inactive>) -> Option<(Plugin<Active>, Processor)> = activate;
//! ```
//!
//! # Trust and what is checked
//!
//! A plugin library is native code. [`Entry::open`](entry::Entry::open) loads it, which runs its
//! initializers, and every call into it runs its code. Opening a library trusts it to follow CLAP, as
//! running any program does, and `Entry::open` is a safe function on that understanding (clack makes its
//! `PluginEntry::load` `unsafe`; here a library is a program the app chose to run).
//!
//! What the binding makes checkable from safe Rust, so a plugin that *mishandles* the API is an error and
//! not undefined behaviour:
//!
//! - every argument of `activate` and `process` against what the plugin declared (frame range, port and
//!   channel counts, buffer lengths, `f64` support, in-place pairs, event ranges and order, a steady time
//!   that never goes backward), **before** the plugin is called;
//! - every string, count and pointer a plugin hands back: strings are never repaired (a descriptor that is not
//!   UTF-8 is an error), a C string read from a fixed array is bounded by the array, a missing function an
//!   extension needs is [`ErrorKind::Malformed`], and a plugin's events outside CLAP's ranges are refused
//!   and counted;
//! - the thread of every host callback, with a panic guard around each (a panic never unwinds into C).
//!
//! What it cannot do:
//!
//! - make the plugin's own code safe. A plugin that crashes, corrupts memory, writes a byte other than 0 or
//!   1 where it returns a `bool` (the binding reads `bool`s as `clap-sys` types them, so that is undefined
//!   behaviour before the binding can look), or never returns from a call, takes the host down or hangs it.
//!   Hosting a plugin in another process is the app's remedy, and this crate has no part in it;
//! - make the pointer of a [`raw_extension`](plugin::Plugin::raw_extension) or
//!   [`raw_factory`](entry::Entry::raw_factory) safe: using it is the caller's `unsafe`, and
//!   [`raw_plugin`](plugin::Plugin::raw_plugin), the plugin's own `clap_plugin`, is an `unsafe fn`
//!   because a call through it can change the plugin's state behind the binding's back;
//! - guarantee that the *app* follows the poll loop: a command that is not read is lost when the queue
//!   fills, and an offered extension that the app does not serve is a broken promise to the plugin.
//!
//! # Dependencies in the public API
//!
//! Every dependency crate whose types the API names is re-exported at the root, so an app writes
//! `tutti_clap::tutti_units::Samples` and gets the revision this crate was built against, never "expected
//! `Samples`, found `Samples`": [`tutti_units`] (quantities and ids), [`tutti_buffers`] (audio views and
//! `Float`), [`tutti_events`] (`Events`, `Timed`), [`tutti_midi1`] and [`tutti_ump`] (MIDI messages),
//! [`tutti_rt_main_thread`] (`MainThreadMarker`), [`color`] (the colors of [`clap_color`]) and
//! [`raw_window_handle`] (the parent window of the [`gui`](ext::gui)). `bitflags` is not re-exported: the
//! flag types it generates are used through their own inherent methods and the standard traits, and no
//! signature names a `bitflags` item.
//!
//! The types an app makes to call the API:
//!
//! | Type | Crate | Made with |
//! |---|---|---|
//! | `SampleRate`, `Samples`, `Frame`, `ParamId`, `Seconds` | [`tutti_units`] | `SampleRate::new(48_000.0)` (an `Option`), `Samples::new(64)` |
//! | `MaxBlock`, `ChannelCount`, `Planes`, `PlanesMut` | [`tutti_buffers`] | `MaxBlock::new(Samples::new(512))`; `ChannelCount::try_from(port.channel_count)` from a port scan (it has no `new`; `STEREO`, `from_count(u16)` and `clamped(usize)` exist too); `PlanesMut::new(&mut data, channels)` (planar: one plane per channel, back to back) |
//! | `Events`, `Timed` | [`tutti_events`] | an event stream over a block's length ([`Process::in_events`](process::Process::in_events)) |
//! | `MainThreadMarker` | [`tutti_rt_main_thread`] | `MainThreadMarker::new()` on the main thread |
//!
//! These crates are **pre-1.0**: `color` 0.3, `raw-window-handle` 0.6 and the `tutti_*` crates (which this
//! crate pins by git revision) may break in a minor release, and so may this crate's API where it exposes
//! them. A semver-breaking change of one of them is a breaking release of `tutti-clap`.
//!
//! # Conventions
//!
//! - **Typed values.** A quantity that has a `tutti_units` unit uses it (`Samples`, `Beat`, `Seconds`,
//!   `ParamId`, ...). A [`Transport`](events::Transport) is made of them (`Bpm`, `Beat`, `Seconds`) and
//!   converts CLAP's fixed-point times and its flags. A field with no unit stays a bare number: a channel
//!   count (`ChannelCount::try_from` turns the `u32` of an
//!   [`AudioPortInfo`](ext::audio_ports::AudioPortInfo) into the buffer types' count).
//! - **Ids.** Only a parameter's id has its own type (`tutti_param::ParamId`); every other CLAP id (ports,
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
//! - **Iterators.** A list a plugin reports (descriptors, ports, parameters) is a named iterator that is
//!   `ExactSizeIterator + FusedIterator`; each item is a round trip to the plugin, and an item may be an
//!   `Err`: the walk continues after it, so `filter_map(Result::ok)` keeps the readable items where `?` in
//!   a loop stops at the first.
//!
//! # Feature flags
//!
//! Neither flag is on by default.
//!
//! - **`unstable-drafts`**: CLAP's draft extensions and factories (`ext/draft`, `factory/draft` of CLAP 1.2.10):
//!   the plugin side of each draft extension, the host side the app serves, the two draft factories, the
//!   `Activating` and `Deactivating` states and the background
//!   state jobs (which the app runs on a thread of its own; the binding starts none). A draft header can change
//!   before it is final, so a draft item is **outside this crate's semver promise**. Items it adds are marked
//!   "Available on crate feature `unstable-drafts` only" on docs.rs.
//! - **`serde`**: `Serialize` and `Deserialize` for the plain data types: ids, units, versions, timestamps,
//!   flags, closed enums, the records a plugin describes itself with ([`Descriptor`](plugin::Descriptor),
//!   `AudioPortInfo`, `VoiceInfo`, ...) and the ones an app declares (`TrackInfo`, `Transport`, the
//!   preset-discovery declarations). A range-checked value deserializes through its `new`, so a document
//!   cannot carry one the type refuses. A parameter's or trigger's cookie is a pointer the plugin issued for
//!   one activation: `ParamInfo` and `TriggerInfo` do not write it and read it back as `None`, and no type
//!   that otherwise holds a cookie (`ParamValue`, `ParamMod`, `TriggerEvent`, [`HostEvent`](host::HostEvent))
//!   is serializable. A `PortType` or `WindowApi` is written as its name. A path serializes only when it is
//!   UTF-8.
//!
//! # Modules
//!
//! The modules are CLAP's header tree; every item has one path, its header's module. The crate root holds
//! the errors ([`Error`], [`ErrorKind`], and [`Failed`], which hands a plugin back) and the re-exports named above.
//!
//! | Module | CLAP header | Holds |
//! |---|---|---|
//! | [`entry`] | `entry.h` | [`Entry`](entry::Entry): load and initialize a library |
//! | [`factory`] | `factory/` | [`plugin_factory`](factory::plugin_factory), [`preset_discovery`](factory::preset_discovery) and, with `unstable-drafts`, `plugin_invalidation` and `plugin_state_converter` |
//! | [`host`] | `host.h` | [`Host`](host::Host), [`Notices`](host::Notices), [`HostEvent`](host::HostEvent) and the host extension flags |
//! | [`plugin`] | `plugin.h` | [`Plugin`](plugin::Plugin), [`Processor`](plugin::Processor), [`AudioThread`](plugin::AudioThread), [`Descriptor`](plugin::Descriptor) |
//! | [`process`] | `process.h` | [`Process`](process::Process), [`OutEvents`](process::OutEvents), [`ProcessStatus`](process::ProcessStatus) |
//! | [`audio_buffer`] | `audio-buffer.h` | one port's planar buffer for one block |
//! | [`events`] | `events.h` | the events of a block and the [`Transport`](events::Transport) |
//! | [`ext`] | `ext/*.h` | one module per extension: params, state, gui, audio and note ports, latency, tail, ... |
//! | [`plugin_features`] | `plugin-features.h` | the 39 feature strings of a [`Descriptor`](plugin::Descriptor) |
//! | [`fixedpoint`], [`id`], [`version`], [`string_sizes`], [`timestamp`], [`universal_plugin_id`], [`color`] | the small headers | the value types the rest names |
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
//! use tutti_param::ParamId;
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

#[cfg(feature = "unstable-drafts")]
mod busy;
#[cfg(feature = "unstable-drafts")]
mod call_scope;
mod callbacks;
mod codec;
mod completion;
mod cookie_epoch;
mod error;
mod notifier;
mod parked;
mod role_token;
mod shared;
mod stream;
mod thread_id;

pub mod audio_buffer;
pub mod clap_color;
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
pub mod search;
pub mod string_sizes;
pub mod timestamp;
pub mod universal_plugin_id;
pub mod version;

pub use color;
pub use raw_window_handle;
pub use tutti_buffers;
pub use tutti_events;
pub use tutti_midi1;
pub use tutti_param;
pub use tutti_rt_main_thread;
pub use tutti_ump;
pub use tutti_units;

pub use error::{Error, ErrorKind, Failed, IncompatibleVersion};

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

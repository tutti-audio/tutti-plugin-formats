#![cfg_attr(docsrs, feature(doc_cfg))]
//! A safe Rust host binding to VST® 3 (SDK 3.8.0) audio plugins.
//!
//! VST is a registered trademark of Steinberg Media Technologies GmbH.
//!
//! This crate is for the author of a *host*: it loads a `.vst3` module, lists its classes, creates a plugin,
//! sets it up, activates it and processes blocks of audio, events and parameter changes, and it records what
//! a plugin asks of its host. It follows the shape of `tutti-clap`: the plugin's lifecycle is a typestate
//! ([`Inactive`](plugin::Inactive), [`SetUp`](plugin::SetUp), [`Active`](plugin::Active)), activation splits
//! the plugin into a main-thread [`Plugin`](plugin::Plugin) and a real-time
//! [`Processor`](plugin::Processor), a call a state or a thread forbids does not compile or is refused with a
//! named error, and what a plugin asks of its host is recorded for the app to read. Raw COM stays in the
//! private `tutti-vst3-sys` layer.
//!
//! It is not
//!
//! - a plugin SDK: it binds the host side only (it never builds a plugin);
//! - a host: it holds no policy. It starts no thread, runs no event loop of its own, scans no directory for
//!   plugins ([`search::search_paths`] only *names* the folders), saves nothing to disk and opens no audio
//!   device. The app calls the plugin, and the app does what a plugin asks of its host
//!   ([The host side](#the-host-side-a-poll-loop));
//! - a binding of another format: a type of this crate is shared with no other plugin-format crate.
//!
//! # I want to...
//!
//! | I want to | Read |
//! |---|---|
//! | list the classes of a `.vst3` module | [Quick start](#quick-start) steps 1 and 2, [`examples/list_plugins.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/list_plugins.rs), [`Factory::class_infos`](factory::Factory::class_infos) |
//! | know which folders to search for `.vst3` bundles, and which file a bundle opens | [`search::search_paths`], [`search::SearchEnv`], [`module::bundle::module_binary`] |
//! | read a bundle's classes without loading it | `moduleinfo` (feature `moduleinfo`) |
//! | run a plugin on a block of audio | [Quick start](#quick-start), [`examples/offline_render.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/offline_render.rs), [`process`] |
//! | build the audio buffers from the plugin's buses | [`bus`], [`Plugin::bus_layout`](plugin::Plugin::bus_layout), [`audio_buffer`], [`process`] ("Buses are positional") |
//! | run a plugin in real time, on two threads | [A real-time host](#a-real-time-host), [Threads](#threads), [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/realtime_host.rs) |
//! | send a note or a parameter change to the audio thread without allocating | [Sending a block its events and changes](#sending-a-block-its-events-and-changes), [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/realtime_host.rs), [`events`], [`param_changes`] |
//! | set, read and list parameters | [`ext::controller`] |
//! | follow what the plugin's own editor edits | [Acting on notices](#acting-on-notices) ("Parameter edits"), [`Plugin::take_edits`](plugin::Plugin::take_edits) |
//! | save and load a plugin's state | [`ext::state`] |
//! | open the plugin's window | [`ext::gui`] |
//! | answer a plugin's request for a context menu | [`ext::context_menu`] |
//! | run a plugin's timers and descriptors (Linux) | [`ext::run_loop`] |
//! | list units, programs, note expressions or MIDI mappings | [`ext::unit`], [`ext::note_expression`], [`ext::midi_mapping`] |
//! | receive the blocks a plugin's processor sends its controller | [`ext::data_exchange`] |
//! | handle what a plugin asks of its host (restart, dirty state, edits, ...) | [The host side: a poll loop](#the-host-side-a-poll-loop), [Acting on notices](#acting-on-notices), [`host`] |
//! | restart a plugin (a sample-rate change, a `RELOAD_COMPONENT` or `IO_CHANGED` notice) | [Acting on notices](#acting-on-notices) ("Restarting") |
//! | host a plugin whose controller is a class of its own | [A plugin with a separate controller](#a-plugin-with-a-separate-controller) |
//! | read what the binding refused or lost | [The counters](#the-counters) |
//! | handle an error, or keep the plugin a failed call consumed | [Errors](#errors), [`Error`] |
//! | know which thread may call what | [Threads](#threads), [`plugin`] |
//! | keep an app's value with a plugin, set before the plugin's first state-changing call | [`Plugin::set_bound_value`](plugin::Plugin::set_bound_value) (the bind point and the drop order), [`Plugin::raw_plugin`](plugin::Plugin::raw_plugin), [`Plugin::raw_component_interface`](plugin::Plugin::raw_component_interface), [`Factory::raw_create_instance`](factory::Factory::raw_create_instance) |
//! | know what a hostile plugin can do | [Trust and what is checked](#trust-and-what-is-checked), [The lent-object rule](#the-lent-object-rule) |
//! | depend on this crate | the repository README ("Installing") |
//!
//! # Quick start
//!
//! Load an effect, activate it, run two blocks of a sine wave through it and shut it down. This is the
//! offline shape: one thread plays the part of the main thread and the audio thread. A real-time host does the
//! same with the [`Processor`](plugin::Processor) moved to its audio callback ([below](#a-real-time-host)).
//!
//! ```
//! use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
//! use tutti_vst3::bus::Direction;
//! use tutti_vst3::events::EventCapacity;
//! use tutti_vst3::factory::plug_type;
//! use tutti_vst3::host::Host;
//! use tutti_vst3::module::Module;
//! use tutti_vst3::param_changes::{ChangeCapacity, ParamPoint, ParamQueue};
//! use tutti_vst3::process::{Process, ProcessSetup};
//! use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
//! use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
//! use tutti_vst3::tutti_units::{Normalized, SampleRate, Samples};
//! use tutti_vst3::tutti_param::ParamId;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let path = tutti_vst3_test_plugin::library_path();
//! // 1. Open the module (`path` is a `.vst3` bundle or a plain library file: a `&str` or a `PathBuf`) and
//! //    take its factory. Opening runs the library's code: see "Trust" below.
//! let main = MainThreadMarker::new().ok_or("not on the main thread")?;
//! let module = Module::open(main, path)?;
//! let factory = module.factory(main);
//!
//! // 2. Pick a class. A class record is an owned copy; one that cannot be read is an error to skip.
//! let class = factory
//!     .class_infos()?
//!     .filter_map(Result::ok)
//!     .find(|class| class.sub_categories().any(|sub| sub == plug_type::FX))
//!     .ok_or("no effect")?;
//!
//! // 3. Make a host and create the plugin with it: the plugin comes back initialized and connected.
//! let host = Host::new(main, "my host")?;
//! let plugin = factory.create_plugin(&class.id, &host, None)?;
//!
//! // 4. Set it up (`setupProcessing`), then activate it: this splits the main-thread handle from the
//! //    audio-thread `Processor`. A refused call gives the plugin back in its error (`into_inner`).
//! const BLOCK: usize = 64;
//! let setup = ProcessSetup::new(
//!     MaxBlock::new(Samples::new(BLOCK)).ok_or("block")?,
//!     SampleRate::new(48_000.0).ok_or("rate")?,
//! );
//! let mut plugin = plugin.configure::<f32>(setup)?;
//! plugin.activate_default_buses()?; // policy the app opts into: the buses the plugin flags default-active
//! let (mut plugin, mut processor) =
//!     plugin.activate(EventCapacity::default(), ChangeCapacity::default())?;
//!
//! // 5. A block carries one buffer for each *active* audio bus. The effect declares a stereo main input,
//! //    a mono aux input (not default-active) and a stereo main output; a host reads the layout and builds
//! //    the buffers from what it finds (`examples/offline_render.rs` does).
//! let layout = plugin.bus_layout();
//! assert_eq!(layout.active_audio(Direction::Input).collect::<Vec<_>>(), [ChannelCount::STEREO]);
//! assert_eq!(layout.active_audio(Direction::Output).collect::<Vec<_>>(), [ChannelCount::STEREO]);
//!
//! // 6. Take the audio-thread role for the run, start processing, and process blocks. This thread is both
//! //    the main thread and the audio thread, so the role is taken with `enter_on_main_thread`: the `AudioThread`
//! //    keeps the plugin borrowed and gives it back beside it (as `split_at_mut` gives two halves).
//! let (mut audio, active) = plugin.enter_on_main_thread(&mut processor)?;
//! audio.start_processing()?;
//! let sine: Vec<f32> = (0..2 * BLOCK).map(|i| ((i % BLOCK) as f32 * 0.05).sin()).collect();
//! let mut out = vec![0.0f32; 2 * BLOCK];
//! let peak_of = |data: &[f32]| data.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
//! for block in 0..2 {
//!     // A parameter change is a queue of points for the block: the second block sets the gain
//!     // parameter (the test plugin's id 7, plain value = normalized * 2) to 0.25, which is a gain of 0.5.
//!     let points = [ParamPoint::new(0, Normalized::new(0.25).ok_or("value")?)];
//!     let queues = [ParamQueue::new(ParamId::new(7), &points)];
//!     let changes = if block == 1 { &queues[..] } else { &[] };
//!
//!     let input = [AudioInput::Buffer(AudioBuffer::from(Planes::new(&sine, ChannelCount::STEREO)?))];
//!     let mut output = [AudioBufferMut::from(PlanesMut::new(&mut out, ChannelCount::STEREO)?)];
//!     audio.process(
//!         Process::<f32>::new(Samples::new(BLOCK))
//!             .audio_inputs(&input)
//!             .audio_outputs(&mut output)
//!             .in_changes(changes),
//!     )?;
//!
//!     // 7. After a call into the plugin, read what it told the host: the main-thread calls go through
//!     //    the `&mut Plugin` that `enter_on_main_thread` returned.
//!     let _notices = active.take_notices();
//!     active.host_events().for_each(drop);
//!
//!     let expected = peak_of(&sine) * if block == 1 { 0.5 } else { 1.0 };
//!     println!("block {block}: peak {}", peak_of(&out));
//!     # assert!((peak_of(&out) - expected).abs() < 1e-4, "the test plugin's gain is 1.0, then 0.5");
//! }
//!
//! // 8. Let go of the role, then deactivate (the borrow ends when `audio` drops). Dropping the plugin
//! //    deactivates and destroys it as well; `deactivate` and `close` say what went wrong, and hand the
//! //    plugin back in their error, which makes it `!Send`: `?` works here because `main` returns
//! //    `Box<dyn Error>`. Into `anyhow` or a `Box<dyn Error + Send + Sync>`, write
//! //    `.map_err(tutti_vst3::Error::from)?` (see "Errors" below).
//! audio.stop_processing()?;
//! drop(audio);
//! let plugin = plugin.deactivate()?;
//! assert_eq!(plugin.counts().deactivate_refusals, 0, "the plugin accepted setActive(false)");
//! plugin.close()?;
//! # Ok(())
//! # }
//! ```
//!
//! The blocks run only because the test plugin of this repository is a plugin with a known gain: the doctest
//! above loads it, so its library must be built before the doctests run (see the repository README). The test
//! plugin's parameters answer fixed values (`params.value` is the same whatever was set); it records what the
//! host sent instead, so do not use it to check that a setter took effect.
//! [`examples/list_plugins.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/list_plugins.rs)
//! and
//! [`examples/offline_render.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/offline_render.rs)
//! take the path of any `.vst3` module.
//!
//! # The lifecycle
//!
//! A plugin goes through VST 3's states, and the state is a type parameter of [`Plugin`](plugin::Plugin):
//!
//! ```text
//! create_plugin ─► Plugin<Inactive> ──configure──► Plugin<SetUp> ──activate──► (Plugin<Active>, Processor)
//!                                                    ▲  │ configure                    │
//!                                                    │  ▼                              │ deactivate
//!                                                    └── Plugin<SetUp> ◄───────────────┘
//! ```
//!
//! | Step | Call | Gives | Thread |
//! |---|---|---|---|
//! | open the module | [`Module::open`](module::Module::open) | a [`Module`](module::Module): the entry hook ran once per library file | main (marker) |
//! | find the classes | [`Module::factory`](module::Module::factory), [`Factory::class_infos`](factory::Factory::class_infos) | owned [`ClassInfo`](factory::ClassInfo)s | main (marker) |
//! | describe the host | [`Host::new`](host::Host::new) and its `with_*`/`offer*` builders | a [`Host`](host::Host) | main (marker) |
//! | create | [`Factory::create_plugin`](factory::Factory::create_plugin) | a [`Plugin<Inactive>`](plugin::Plugin): initialized and connected | main |
//! | inspect | [`buses`](plugin::Plugin::buses), [`params`](plugin::Plugin::params), [`state`](plugin::Plugin::state) and the other [extension accessors](ext) | views | main |
//! | set up | [`Plugin<Inactive>::configure`](plugin::Plugin::configure) (and again on a `Plugin<SetUp>`) | a `Plugin<SetUp>` | main |
//! | choose the buses | [`activate_bus`](plugin::Plugin::activate_bus), [`activate_default_buses`](plugin::Plugin::activate_default_buses), [`set_bus_arrangements`](plugin::Plugin::set_bus_arrangements) | the layout the next activation reads | main |
//! | activate | [`Plugin<SetUp>::activate`](plugin::Plugin::activate) | a `Plugin<Active>` and a [`Processor`](plugin::Processor) | main |
//! | take the role | [`Processor::enter`](plugin::Processor::enter) | an [`AudioThread`](plugin::AudioThread), held for one block | audio |
//! | process | [`start_processing`](plugin::AudioThread::start_processing), [`process`](plugin::AudioThread::process) per block, [`stop_processing`](plugin::AudioThread::stop_processing) | `()` | audio |
//! | deactivate | [`Plugin<Active>::deactivate`](plugin::Plugin::deactivate) | the `Plugin<SetUp>` again (a refused `setActive(false)` is counted in [`Counts::deactivate_refusals`](plugin::Counts::deactivate_refusals)) | main |
//! | destroy | [`Plugin::close`](plugin::Plugin::close), or drop | | main |
//!
//! `Inactive` is the state after creation, `SetUp` is VST 3's "Setup Done" (after `setupProcessing`) and
//! `Active` is "Activated". **Processing is not a typestate**: `setProcessing` is the audio role's flag
//! ([`AudioThread::is_processing`](plugin::AudioThread::is_processing)), because the audio thread flips it
//! while the main thread holds the `Plugin<Active>`. The typestate removes the calls VST 3 forbids in a state: an
//! inactive plugin has no `activate` and no `deactivate`, an active one can be neither configured nor
//! activated again, bus activation belongs to the states before activation, and the calls of the audio thread
//! belong to [`AudioThread`](plugin::AudioThread), not to the main-thread handle. The examples under
//! ["The typestate's edges"](#the-typestates-edges) fail to compile, each for that reason.
//!
//! **Deactivating** takes the audio role itself, so no block is running when `setActive(false)` is called
//! (it waits for a block in flight), stops processing if it is on, and returns the plugin as `SetUp`. A
//! plugin that refuses `setActive(false)` is still deactivated as far as the binding is concerned: it comes
//! back as `SetUp`, the refusal is counted in [`Counts::deactivate_refusals`](plugin::Counts::deactivate_refusals)
//! and the plugin's answer is kept as [`Notices::deactivate_refused`](host::Notices::deactivate_refused), so no arm
//! loses the plugin and the app can tell which deactivation was refused. It fails (and gives the `Active` plugin back) only with [`ErrorKind::Busy`], when the calling
//! thread forgot (`mem::forget`) an [`AudioThread`](plugin::AudioThread) (the wait could never end); one
//! of [`enter_on_main_thread`](plugin::Plugin::enter_on_main_thread) keeps the plugin borrowed, so the call does not compile while it lives.
//!
//! **Closing.** [`Plugin::close`](plugin::Plugin::close) deactivates (if active) and destroys the plugin
//! *without waiting*, and gives the plugin back in a [`Failed`] (kind [`ErrorKind::Busy`]) while another
//! thread is in a block, this thread forgot an `AudioThread`, or a host callback of this plugin is on the stack
//! (the app closed it from the `with_notify` wake of its own callback). Dropping a plugin does the same but
//! *waits* for the block in flight. In both, the order is: processing stops (if it was started), `setActive(false)`
//! runs, the editor and its context menus end, a data-exchange queue the plugin left open is closed, the
//! component handler is cleared and the connection proxies are disconnected, `terminate` runs on the
//! component and on a separate controller, and both are released. The library's exit hook runs when the last
//! holder of the [`Module`](module::Module) is gone: every plugin made from it and every clone of it.
//!
//! **Panics.** Dropping a `Plugin` never panics for its own thread's role: a thread that is both the plugin's
//! main thread and its audio thread takes the role with [`Plugin::enter_on_main_thread`](plugin::Plugin::enter_on_main_thread),
//! whose [`AudioThread`](plugin::AudioThread) keeps the plugin borrowed, so the borrow keeps the plugin from being
//! dropped or moved by name. A plugin swapped out of the returned `&mut Plugin` (`mem::replace`, `mem::swap`)
//! and dropped while the role is held is torn down when the role ends: the `AudioThread`'s drop, on that
//! thread, stops processing if it was started, deactivates and destroys it in the usual order. An
//! `AudioThread` forgotten with `mem::forget` never ends, so the plugin it was waiting to tear down is leaked
//! (a `tracing` error names it when the activation's last handle goes). A `Plugin` dropped from inside one of its own
//! host callbacks panics, unless the thread is already panicking, and the instance is **leaked** instead of
//! destroyed under a live call. A [`Processor`](plugin::Processor) is dropped on a control thread (see the next
//! section). A panic in a host callback is caught and counted
//! ([`Counts::panics`](crate::plugin::Counts::panics)), never unwound into C.
//!
//! # A real-time host
//!
//! The [`Processor`](plugin::Processor) is `Send`: activate on the main thread, move it to the audio thread
//! and call [`enter`](plugin::Processor::enter) once per block. Hold the
//! [`AudioThread`](plugin::AudioThread) for **one block**, never across blocks:
//! [`deactivate`](plugin::Plugin::deactivate) and the drop of the plugin wait for the block in flight, and wait
//! that long again if the guard is kept. `enter` itself never waits: it answers [`ErrorKind::Gone`] after the
//! activation ended and [`ErrorKind::Busy`] while the main thread deactivates, and the callback outputs silence
//! for that block.
//!
//! ```no_run
//! use tutti_vst3::audio_buffer::AudioBufferMut;
//! use tutti_vst3::plugin::Processor;
//! use tutti_vst3::process::Process;
//! use tutti_vst3::tutti_buffers::{ChannelCount, PlanesMut};
//! use tutti_vst3::tutti_units::Samples;
//!
//! // The body of an audio callback that owns `processor` and fills one planar stereo block (the first half
//! // is the left channel) of a plugin with one active stereo output bus and no input.
//! fn callback(processor: &mut Processor, block: &mut [f32]) {
//!     let frames = block.len() / 2;
//!     let mut audio = match processor.enter() {
//!         Ok(audio) => audio,
//!         Err(error) => {
//!             // `Gone` or `Busy` is transient (the main thread is deactivating): silence for the block.
//!             // `MainThread` is a setup error that never clears: this callback runs on the plugin's own
//!             // thread, so the app must take the role there with `Plugin::enter_on_main_thread` or run the callback
//!             // on another thread. Report it, never swallow it.
//!             debug_assert!(error.kind() != tutti_vst3::ErrorKind::MainThread, "{error}");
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
//! allocates, frees, locks or waits: the lists the C structs need are reserved at
//! [`activate`](plugin::Plugin::activate) from its [`EventCapacity`](events::EventCapacity) and
//! [`ChangeCapacity`](param_changes::ChangeCapacity), and a full list is counted, never waited on (see
//! [the counters](#the-counters)). Drop the [`Processor`](plugin::Processor) on a control thread, after the
//! stream stopped: when the `Plugin` is already gone it is the last holder and frees the activation and the
//! app's `notify` closure on the dropping thread.
//!
//! **Two threads.** The whole arrangement, which
//! [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/realtime_host.rs)
//! runs end to end against any `.vst3` module:
//!
//! 1. The main thread makes the [`Host`](host::Host) with a [`with_notify`](host::Host::with_notify) wake
//!    (a bounded channel's `try_send`, an eventfd write: nothing that allocates, locks or waits, because a
//!    data-exchange wake may run on the audio thread), creates the plugin, sets it up, chooses its buses and
//!    [`activate`](plugin::Plugin::activate)s it. It keeps the `Plugin<Active>`, which is `!Send`.
//! 2. It moves the [`Processor`](plugin::Processor) into the audio thread's closure. The closure calls
//!    [`enter`](plugin::Processor::enter) once per block, and on its end **returns the `Processor`** (through
//!    `JoinHandle::join`), so it is dropped on a control thread and can be handed to nothing else by accident.
//! 3. The main thread polls ([the loop below](#the-host-side-a-poll-loop)) on the wake or on a short timeout.
//!    Everything it does to the plugin meanwhile (parameters, state, editor, notices) is allowed while the
//!    audio thread runs blocks: [the table under "Threads"](#what-may-run-while-another-thread-holds-the-role)
//!    says which calls are.
//! 4. To stop, it tells the audio thread to end (an `AtomicBool`), joins it to get the `Processor` back, then
//!    [`deactivate`](plugin::Plugin::deactivate)s and [`close`](plugin::Plugin::close)s. `deactivate` stops
//!    processing itself: the audio thread need not call
//!    [`stop_processing`](plugin::AudioThread::stop_processing) first.
//!
//! ## Sending a block its events and changes
//!
//! A note or a parameter change reaches the audio thread through a queue the app allocated before the first
//! block, and becomes the block's input in lists that were allocated with the thread. The input
//! [`Events`](tutti_events::Events) of a block borrow a slice of
//! [`Timed<Event>`](tutti_events::Timed) and the input parameter changes are a slice of
//! [`ParamQueue`](param_changes::ParamQueue)s over a slice of [`ParamPoint`](param_changes::ParamPoint)s: the
//! audio thread keeps one `Vec` of each, sized at its start to the activation's
//! [`EventCapacity`](events::EventCapacity) and [`ChangeCapacity`](param_changes::ChangeCapacity), clears
//! them at the start of a block and pushes below the capacity, which never allocates. A block that carries more
//! than the activation reserved is refused before the plugin is called (`InvalidInput`, counted in
//! [`ProcessorCounts::blocks_lost`](crate::plugin::ProcessorCounts::blocks_lost)). A change made on the main thread (the
//! app's own, or an edit the plugin's editor made: [`Plugin::take_edits`](plugin::Plugin::take_edits)) travels in a
//! bounded queue whose `try_send` refuses when full. The example does exactly this; its audio thread merges
//! what the queue holds into one point per parameter.
//!
//! # Threads
//!
//! VST 3 annotates every call `[UI-thread]`, `[processing-thread]` or `[thread-safe]`; this crate checks the
//! annotations with types.
//!
//! | Thread | Types | Rule |
//! |---|---|---|
//! | main | [`Host`](host::Host), [`Plugin<S>`](plugin::Plugin), every extension view, the errors that hand a plugin back | `!Send` and `!Sync`. [`Module::open`](module::Module::open), [`Module::factory`](module::Module::factory) and [`Host::new`](host::Host::new) take a [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker); every other main-thread call goes through a `Plugin` made with them |
//! | audio | [`Processor`](plugin::Processor) (`Send + Sync`: it moves to the callback, and its counters read from any thread) and the [`AudioThread`](plugin::AudioThread) it hands out | one holder at a time; `AudioThread` is `!Send` and `!Sync`. A block's [`Process`](process::Process), an [`OutEvents`](process::OutEvents) and a [`DataJob`](ext::data_exchange::DataJob) are `Send` and `!Sync`: they move to the thread that uses them |
//! | any | [`Module`](module::Module), [`Error`], [`Edits`](plugin::Edits), the plain data records (events, buffers, infos, ids) | `Send + Sync` |
//!
//! `tests/host/auto_traits.rs` pins the table type by type: a change of any row fails there. [`Factory`](factory::Factory)
//! and its [`ClassInfos`](factory::ClassInfos) walk are `!Send` and `!Sync` with the module's main thread.
//!
//! A [`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker) is the proof that the calling thread is the
//! main thread. Make it where the app's main-thread code starts, with
//! [`MainThreadMarker::new`](tutti_rt_main_thread::MainThreadMarker::new) (`None` on any other thread). A
//! plugin hosted inside another application, or a test harness whose tests run on threads it spawned, makes it
//! with the `unsafe` `new_unchecked`: that thread then acts as the main thread for as long as the marker lives.
//! The binding's main-thread checks compare the calling thread with the one that made the marker.
//!
//! ## What may run while another thread holds the role
//!
//! **The binding marks the audio thread.** Every audio-thread call it makes into the plugin
//! ([`start_processing`](plugin::AudioThread::start_processing), [`process`](plugin::AudioThread::process),
//! [`flush`](plugin::AudioThread::flush), [`stop_processing`](plugin::AudioThread::stop_processing) and
//! [`tail`](plugin::AudioThread::tail)) runs inside a [`RealtimeScope`](tutti_rt_scope::RealtimeScope), for exactly
//! the call and nested in the app's own if it entered one. So `RealtimeScope::is_inside()` is true in the
//! plugin's processing, and a blocking `tutti_rt_lock` lock or a freed `ControlDrop` there panics in a debug
//! build, with nothing for the app to do. The main-thread calls enter none.
//!
//! While the audio thread holds the role (inside a block), the main thread keeps working. The binding takes the
//! role's lock in the calls below only; it takes it in nothing else.
//!
//! | Main-thread call on a `Plugin<Active>` while another thread holds the role | Answer |
//! |---|---|
//! | the methods of the extension views (`params()` reads and writes, `state()` save and load, `gui()`, `messaging()`, ...) and [`bus_layout`](plugin::Plugin::bus_layout), [`latency`](plugin::Plugin::latency), [`tail`](plugin::Plugin::tail) | run at once: VST 3 allows every `[UI-thread]` call during `process`, and the binding adds no lock. What the plugin makes of a state save beside its own `process` is the plugin's rule |
//! | [`take_notices`](plugin::Plugin::take_notices), [`host_events`](plugin::Plugin::host_events), [`take_edits`](plugin::Plugin::take_edits), [`dispatch_data`](plugin::Plugin::dispatch_data), the counters | run at once: they read what the callbacks recorded |
//! | [`deactivate`](plugin::Plugin::deactivate), and dropping the plugin | **wait** for the block in flight to end, then run. A thread that holds an [`AudioThread`](plugin::AudioThread) of [`enter_on_main_thread`](plugin::Plugin::enter_on_main_thread) cannot call them by name (the `AudioThread` keeps the plugin borrowed); a plugin swapped out of the returned borrow and dropped there is torn down when the `AudioThread` ends |
//! | [`close`](plugin::Plugin::close) | **never waits**: gives the plugin back in a [`Failed`] (`Busy`) while the role is held |
//! | the calls of an inactive plugin (`configure`, bus activation, `activate`) | do not exist on a `Plugin<Active>`: the types remove them |
//!
//! The audio thread's own [`enter`](plugin::Processor::enter) never waits either: it answers `Busy` while the
//! main thread is deactivating, and `Gone` after. On the plugin's own main thread it answers
//! [`MainThread`](ErrorKind::MainThread): a thread that is both main and audio thread (an offline bounce)
//! takes the role with [`Plugin::enter_on_main_thread`](plugin::Plugin::enter_on_main_thread), and calls the plugin's main-thread
//! methods through the `&mut Plugin` that `enter_on_main_thread` returns beside the `AudioThread`.
//!
//! The plugin is C++ code, and plugins commonly break VST 3's annotations. A plugin may call a host callback on
//! any thread; the binding **records** what it can from any thread (a notice raised is a wait-free atomic
//! write), and runs the component handler, the host context's `createInstance`, the view frame and the other
//! `[UI-thread]` callbacks only on the plugin's main thread, outside a block: a call from another thread, or
//! from inside `process` on the offline path where the main thread also holds the audio role, is refused with
//! the interface's own refusal (`kResultFalse`, or a null object) and counted in
//! [`Counts::wrong_thread_calls`](crate::plugin::Counts::wrong_thread_calls). A plugin that makes such a call has a bug (the header
//! puts these on the UI thread), and the count is how an app sees it. The app's own calls
//! ([`host_events`](plugin::Plugin::host_events), [`take_edits`](plugin::Plugin::take_edits)) are main-thread
//! calls whatever role their thread also holds, and are never counted. The exceptions are the calls VST 3 puts on the audio thread (the data-exchange
//! `lockBlock` and `freeBlock`, answered on the thread that holds the role) and a view's `resizeView`, which
//! is refused (`kResultFalse`) and counted when it comes off the main thread. A callback's panic is
//! caught and counted in [`Counts::panics`](crate::plugin::Counts::panics).
//!
//! The auto traits are pinned:
//!
//! ```
//! fn is_send<T: Send>() {}
//! fn is_sync<T: Sync>() {}
//! is_send::<tutti_vst3::plugin::Processor>();
//! is_send::<tutti_vst3::module::Module>();
//! is_sync::<tutti_vst3::module::Module>();
//! is_send::<tutti_vst3::Error>();
//! is_sync::<tutti_vst3::Error>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_vst3::plugin::Plugin<tutti_vst3::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_vst3::plugin::Plugin<tutti_vst3::plugin::Active>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_vst3::host::Host>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_vst3::ext::state::PluginState<'static, tutti_vst3::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_vst3::ext::controller::PluginParams<'static, tutti_vst3::plugin::Inactive>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_vst3::plugin::AudioThread<'static>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_sync<T: Sync>() {}
//! is_sync::<tutti_vst3::plugin::AudioThread<'static>>();
//! ```
//!
//! ```compile_fail,E0277
//! fn is_send<T: Send>() {}
//! is_send::<tutti_vst3::Failed<tutti_vst3::plugin::SetUp>>();
//! ```
//!
//! # The lent-object rule
//!
//! A plugin is native code, and VST 3's COM objects are reference counted by the plugin as well as by the host.
//! A plugin may keep a pointer to an object it was lent without a count, `addRef` it and keep it, release it
//! once too often, or call it from any thread long after the call it was lent in. The binding therefore never
//! frees an object it lent a plugin while the plugin's module lives. The objects are:
//!
//! - a state stream and its attribute list ([`ext::state`], [`ext::unit`]);
//! - a message and an attribute list ([`ext::messaging`]);
//! - the event and parameter-change lists of a block ([`process`]);
//! - the editor's frame ([`ext::gui`]) and a context menu ([`ext::context_menu`]).
//!
//! At the end of its life such an object is **parked**: inert (every call answers a refusal and does nothing),
//! and kept. If its reference count is the host's own (the plugin never touched it, or its references look
//! balanced), the next request of its kind takes it back and arms it again, so such objects count once per
//! kind (the process lists once per distinct capacity). If the count is above it (the plugin still holds a
//! reference) the object is never reused: one is parked per object the plugin keeps, so what this adds up to
//! is bounded by what the plugin itself keeps. The parked objects are freed when the plugin's
//! [`Module`](module::Module) has no holder left, after its exit hook has run and the library is unloaded.
//!
//! What an app sees of the rule: [`Counts::parked`](crate::plugin::Counts::parked) says how many are
//! parked now, and a plugin that keeps objects or calls them late makes the number grow, which is a plugin
//! worth quarantining. What it does not see: a use after the plugin's end reaches a live, inert object, never
//! freed memory. The count is evidence, not proof: a stray `release` that cancelled a real reference makes a
//! held object look balanced, and that stays memory-safe because the object is only armed again, never freed.
//! The objects that live as long as the plugin itself (the host context, the component handler, the connection
//! proxies) are ordinary reference-counted objects: a plugin that releases one more than it took frees the
//! host's own reference, which is an accepted risk of VST 3's COM model.
//!
//! # The host side: a poll loop
//!
//! A plugin tells its host things: "restart me", "my state changed", "I am editing this parameter", "give me
//! a context menu", "I sent you a block of data". VST 3 delivers them as calls on the **component handler**
//! (and the other host interfaces the plugin is given), mostly from inside a call the host itself made, or
//! from the plugin's editor. The binding never runs app code in such a callback. It **records** the call, and
//! the app **reads** the record after the call returns. There are three carriers, by the kind of the call:
//!
//! - **Levels** ([`Notices`](host::Notices), read by [`Plugin::take_notices`](plugin::Plugin::take_notices)):
//!   a fact that something needs attention ([`RestartFlags`](host::RestartFlags), ORed;
//!   [`Changed`](host::Changed): state dirty, unit assignment, program list, timers, descriptors, data
//!   blocks; the latest unit selection; a resize the editor asked for off the main thread). Raising one
//!   twice before a take is one notice.
//! - **Commands** ([`HostEvent`](host::HostEvent), read one at a time by
//!   [`Plugin::host_events`](plugin::Plugin::host_events)): a call whose data and order matter (a
//!   parameter gesture's `BeginEdit` and `EndEdit`, a request to open the editor, a bus activation, a
//!   progress, a program list change). They go in a bounded queue of
//!   [`Host::command_capacity`](host::Host::command_capacity) slots; a command made while it is full is
//!   **lost**, counted in [`Counts::host_events_lost`](crate::plugin::Counts::host_events_lost), never waited on.
//! - **Edits** ([`Plugin::take_edits`](plugin::Plugin::take_edits)): the latest value of each parameter the plugin's
//!   editor changed (`performEdit`), one per parameter id, so many intermediate values are one. They go in a
//!   carrier with a slot per parameter of the plugin plus [`Host::edit_capacity`](host::Host::edit_capacity)
//!   spare ones; an edit that finds no slot is counted in [`Counts::edits_lost`](crate::plugin::Counts::edits_lost).
//!
//! A [`Host::with_notify`](host::Host::with_notify) wake tells the app that something was raised: it fires at
//! most once between two drains ([`take_notices`](plugin::Plugin::take_notices),
//! [`host_events`](plugin::Plugin::host_events) or [`take_edits`](plugin::Plugin::take_edits)), whatever thread
//! raised it. The component handler is `[UI-thread]`, so nearly every raise is on the main thread, from the
//! plugin's editor or inside a call the app made; the wake may also run on the audio thread (a data-exchange
//! block sent from `process`), so it must not allocate, lock or wait: unpark a thread, write an eventfd. A notice
//! raised inside a call the app made on the main thread has the wake too, and the app reads after the call
//! returns anyway.
//!
//! So the app's loop is, **after every call into the plugin on the main thread and after every block**
//! (and when the wake fires):
//!
//! 1. [`take_notices`](plugin::Plugin::take_notices), and act on what it names;
//! 2. read [`host_events`](plugin::Plugin::host_events), which drains what is queued now;
//! 3. read [`take_edits`](plugin::Plugin::take_edits) (after the commands: a gesture's `BeginEdit` precedes its edits
//!    and its `EndEdit`);
//! 4. when [`Changed::DATA_BLOCKS`](host::Changed::DATA_BLOCKS) was raised, call
//!    [`dispatch_data`](plugin::Plugin::dispatch_data) (and run the [`data_job`](plugin::Plugin::data_job), if any);
//! 5. on Linux, when [`Changed::TIMERS`](host::Changed::TIMERS) or [`Changed::FDS`](host::Changed::FDS) was
//!    raised, or the plugin's deadline arrived, drive [`run_loop`](plugin::Plugin::run_loop).
//!
//! ```
//! use tutti_vst3::host::{Changed, HostEvent, Notices};
//! use tutti_vst3::plugin::{Plugin, State};
//!
//! /// What an app does when the plugin's wake fires, or after a call into the plugin.
//! fn poll<S: State>(plugin: &mut Plugin<S>) -> Notices {
//!     let notices = plugin.take_notices();
//!     if notices.changed.contains(Changed::STATE_DIRTY) {
//!         // `HostExtensions::COMPONENT_HANDLER_2` promised this: the project is modified.
//!     }
//!     for event in plugin.host_events() {
//!         match event {
//!             HostEvent::BeginEdit(id) => println!("gesture on {id} starts"),
//!             HostEvent::EndEdit { id, last } => println!("gesture on {id} ends at {last:?}"),
//!             // `HostEvent` is `#[non_exhaustive]`, and a variant exists only for a duty the app offered.
//!             _ => {}
//!         }
//!     }
//!     for (id, value) in plugin.take_edits() {
//!         println!("the plugin set {id} to {value}"); // forward it to the audio thread as a change
//!     }
//!     // What else a plugin lost is a count, not an event.
//!     let _lost = plugin.counts();
//!     notices
//! }
//! # let _ = poll::<tutti_vst3::plugin::Inactive>;
//! ```
//!
//! **Offering is a promise.** [`Host::with_extensions`](host::Host::with_extensions) (with a [`HostExtensions`](host::HostExtensions)
//! flag) and the `offer_*` builders ([`with_gui`](host::Host::with_gui),
//! [`with_context_menu`](host::Host::with_context_menu)) tell a plugin which host interfaces exist; a plugin
//! told that a run loop exists registers timers and waits for them to fire. Each flag's rustdoc names the
//! notice, change or event the app then reads and what it does. A face the app does not offer answers every call
//! as VST 3's header allows (`kNotImplemented`) and records nothing. The component handler's own calls
//! (`beginEdit`, `performEdit`, `endEdit`, `restartComponent`) and the host context (`IHostApplication`,
//! `IPlugInterfaceSupport`) are always answered, because their duty is the binding's own.
//!
//! **What the app must answer** is a host trait: [`HostGui`](ext::gui::HostGui) (a plugin's
//! `resizeView`) and [`HostContextMenu`](ext::context_menu::HostContextMenu) (`createContextMenu`), each
//! registered on the [`Host`](host::Host) with an `offer_*` builder. A plugin's call that needs an answer at once
//! runs a method of the trait on the main thread inside the plugin's call; each trait's rustdoc names the
//! rule. A call made while another of that trait's calls is running is not re-entered: it answers the
//! interface's refusal and is counted in [`Counts::busy_calls`](crate::plugin::Counts::busy_calls).
//!
//! # Acting on notices
//!
//! [`take_notices`](plugin::Plugin::take_notices) names what the plugin asks. What the app does for each.
//!
//! **A restart** ([`Notices::restart`](host::Notices::restart), the flags of `restartComponent`):
//! [`Notices::needs_reactivation`](host::Notices::needs_reactivation) is true for the flags in
//! [`RestartFlags::REACTIVATE`](host::RestartFlags::REACTIVATE); the rest ask only for a re-read.
//!
//! | Flag | What the app does |
//! |---|---|
//! | [`RELOAD_COMPONENT`](host::RestartFlags::RELOAD_COMPONENT) | restart (the recipe below), then re-read everything the app caches: parameters, buses, latency, the extension views |
//! | [`IO_CHANGED`](host::RestartFlags::IO_CHANGED) | restart; between `deactivate` and `activate` read the buses again ([`buses`](plugin::Plugin::buses)), choose which to activate and size the audio buffers |
//! | [`LATENCY_CHANGED`](host::RestartFlags::LATENCY_CHANGED) | restart, then read [`latency`](plugin::Plugin::latency) again |
//! | [`PREFETCHABLE_SUPPORT_CHANGED`](host::RestartFlags::PREFETCHABLE_SUPPORT_CHANGED) | restart, then read [`prefetchable`](plugin::Plugin::prefetchable) again |
//! | [`PARAM_VALUES_CHANGED`](host::RestartFlags::PARAM_VALUES_CHANGED) | read every value again (`params().iter()`, [`value`](ext::controller::PluginParams::value)); no restart |
//! | [`PARAM_TITLES_CHANGED`](host::RestartFlags::PARAM_TITLES_CHANGED) | read the parameter records again ([`iter`](ext::controller::PluginParams::iter)); no restart |
//! | [`MIDI_CC_ASSIGNMENT_CHANGED`](host::RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED) | read [`midi_mapping`](plugin::Plugin::midi_mapping) again |
//! | [`NOTE_EXPRESSION_CHANGED`](host::RestartFlags::NOTE_EXPRESSION_CHANGED) | read [`note_expressions`](plugin::Plugin::note_expressions) again |
//! | [`IO_TITLES_CHANGED`](host::RestartFlags::IO_TITLES_CHANGED) | read the bus names again ([`buses`](plugin::Plugin::buses)); no restart |
//! | [`ROUTING_INFO_CHANGED`](host::RestartFlags::ROUTING_INFO_CHANGED) | read [`routing_info`](plugin::Plugin::routing_info) again |
//! | [`KEYSWITCH_CHANGED`](host::RestartFlags::KEYSWITCH_CHANGED) | read [`keyswitches`](plugin::Plugin::keyswitches) again |
//! | [`PARAM_ID_MAPPING_CHANGED`](host::RestartFlags::PARAM_ID_MAPPING_CHANGED) | read [`remap_param`](plugin::Plugin::remap_param) again, and the parameters |
//!
//! **A change** ([`Notices::changed`](host::Notices::changed)):
//!
//! | Flag | Offered by | What the app does |
//! |---|---|---|
//! | [`STATE_DIRTY`](host::Changed::STATE_DIRTY) | [`COMPONENT_HANDLER_2`](host::HostExtensions::COMPONENT_HANDLER_2) | the plugin's state differs from what was saved: mark the project modified, or save the state again ([`ext::state`]) |
//! | [`UNIT_BY_BUS`](host::Changed::UNIT_BY_BUS) | [`UNIT_HANDLER`](host::HostExtensions::UNIT_HANDLER) | read [`units().by_bus(..)`](ext::unit::PluginUnits::by_bus) again |
//! | [`PROGRAM_LIST`](host::Changed::PROGRAM_LIST) | [`UNIT_HANDLER`](host::HostExtensions::UNIT_HANDLER) | a program list changed: the [`HostEvent::ProgramListChange`](host::HostEvent::ProgramListChange) commands say which |
//! | [`TIMERS`](host::Changed::TIMERS), [`FDS`](host::Changed::FDS) | [`RUN_LOOP`](host::HostExtensions::RUN_LOOP) (Linux) | read the run loop's [`deadline`](ext::run_loop::RunLoop::deadline) and [`fds`](ext::run_loop::RunLoop::fds) again, and call [`poll`](ext::run_loop::RunLoop::poll) and [`fd_ready`](ext::run_loop::RunLoop::fd_ready) when they are due |
//! | [`DATA_BLOCKS`](host::Changed::DATA_BLOCKS) | [`DATA_EXCHANGE`](host::HostExtensions::DATA_EXCHANGE) | call [`dispatch_data`](plugin::Plugin::dispatch_data), and run the [`data_job`](plugin::Plugin::data_job) if there is one |
//!
//! **The other notices.** [`Notices::unit`](host::Notices::unit) is the latest `notifyUnitSelection`
//! ([`UNIT_HANDLER`](host::HostExtensions::UNIT_HANDLER)): show that unit as the selected one.
//! A `resizeView` **off the main thread** is answered `kResultFalse` and counted in
//! [`wrong_thread_calls`](plugin::Counts::wrong_thread_calls), and the size it asked for is kept:
//! [`Notices::view_resize`](host::Notices::view_resize) holds the latest one, and the app applies it with
//! [`PluginGui::set_size`](ext::gui::PluginGui::set_size) on the main thread. (`PluginGui::size` is not
//! the request: until `onSize` it still answers the old size.) The carrier never waits: a request that finds it
//! held is dropped and counted in [`Counts::view_resizes_lost`](plugin::Counts::view_resizes_lost).
//!
//! **Commands** ([`HostEvent`](host::HostEvent)):
//!
//! | Event | Offered by | What the app does |
//! |---|---|---|
//! | [`BeginEdit`](host::HostEvent::BeginEdit), [`EndEdit`](host::HostEvent::EndEdit) | always | a gesture on a parameter starts and ends: begin and end an automation touch; `last` is the value at the end |
//! | [`StartGroupEdit`](host::HostEvent::StartGroupEdit), [`FinishGroupEdit`](host::HostEvent::FinishGroupEdit) | [`COMPONENT_HANDLER_2`](host::HostExtensions::COMPONENT_HANDLER_2) | the gestures between them are one undo step |
//! | [`OpenEditor`](host::HostEvent::OpenEditor) | [`COMPONENT_HANDLER_2`](host::HostExtensions::COMPONENT_HANDLER_2) | open the plugin's editor of that view type ([`ext::gui`]) |
//! | [`RequestBusActivation`](host::HostEvent::RequestBusActivation) | [`BUS_ACTIVATION`](host::HostExtensions::BUS_ACTIVATION) | activate or deactivate the bus: the plugin must be deactivated first ([`activate_bus`](plugin::Plugin::activate_bus) belongs to the states before activation), then activated again: the restart recipe |
//! | [`ProgressStart`](host::HostEvent::ProgressStart), `ProgressUpdate`, `ProgressFinish` | [`PROGRESS`](host::HostExtensions::PROGRESS) | show, advance and remove a progress indicator, keyed by the plugin's `id` |
//! | [`ProgramListChange`](host::HostEvent::ProgramListChange) | [`UNIT_HANDLER`](host::HostExtensions::UNIT_HANDLER) | read the program list again ([`ext::unit`]) |
//!
//! **Parameter edits** ([`Plugin::take_edits`](plugin::Plugin::take_edits)): when the plugin's editor moves a
//! parameter, the plugin calls `performEdit`, and the host is to carry the value to the plugin's *processor*
//! as a parameter change of the next block (VST 3's own flow: the controller does not talk to the
//! processor on its own in a host). The recipe: take the edits after the commands, send each
//! `(id, value)` to the audio thread through the bounded queue
//! ([above](#sending-a-block-its-events-and-changes)), and let the audio thread put it in the next block's
//! [`in_changes`](process::Process::in_changes). An edit the app's own
//! [`set_value`](ext::controller::PluginParams::set_value) provoked (the controller echoing it) is not an edit:
//! it is dropped and counted in [`Counts::edits_lost`](crate::plugin::Counts::edits_lost).
//!
//! **Restarting.** `deactivate` and `activate` consume the plugin, and the old
//! [`Processor`](plugin::Processor) lives on the audio thread. So the app stores the plugin by state, in an
//! enum it can take apart, and the transition is: end the audio thread's use of the `Processor` and get it
//! back, `deactivate`, read the buses again (a restart may have changed them) and choose the active ones,
//! `configure` again when the rate or the largest block changed, `activate`, give the new `Processor` to
//! the audio thread. A failed call hands the plugin back, so no arm loses it.
//!
//! ```no_run
//! use tutti_vst3::Error;
//! use tutti_vst3::events::EventCapacity;
//! use tutti_vst3::param_changes::ChangeCapacity;
//! use tutti_vst3::plugin::{Active, Plugin, Processor, SetUp};
//!
//! /// The plugin, in the state it is in. A transition takes it out by value and puts what comes back in.
//! enum Slot {
//!     SetUp(Plugin<SetUp>),
//!     Active(Plugin<Active>),
//!     /// Between two states, inside a transition.
//!     Moving,
//! }
//!
//! /// Restarts the plugin: call it when `take_notices().needs_reactivation()` was true.
//! ///
//! /// `end_audio` stops the audio thread's blocks and returns the `Processor` it held (a `join`);
//! /// `start_audio` hands the new one over.
//! fn restart(
//!     slot: &mut Slot,
//!     end_audio: impl FnOnce() -> Processor,
//!     start_audio: impl FnOnce(Processor),
//! ) -> Result<(), Error> {
//!     let Slot::Active(plugin) = std::mem::replace(slot, Slot::Moving) else {
//!         return Ok(());
//!     };
//!     let old = end_audio();
//!     let mut set_up = match plugin.deactivate() {
//!         Ok(set_up) => set_up,
//!         Err(failed) => {
//!             // Still active; the audio thread would need its `Processor` back to go on.
//!             let (plugin, error) = failed.into_parts();
//!             *slot = Slot::Active(plugin);
//!             return Err(error);
//!         }
//!     };
//!     drop(old); // on a control thread: the old activation is over
//!     if set_up.counts().deactivate_refusals > 0 {
//!         // The plugin refused `setActive(false)` but is `SetUp`: report it, and go on.
//!         eprintln!("the plugin refused setActive(false)");
//!     }
//!     // Here: read the buses again, `configure` again for a new rate, and choose the active buses.
//!     if let Err(error) = set_up.activate_default_buses() {
//!         *slot = Slot::SetUp(set_up);
//!         return Err(error);
//!     }
//!     match set_up.activate(EventCapacity::default(), ChangeCapacity::default()) {
//!         Ok((plugin, processor)) => {
//!             *slot = Slot::Active(plugin);
//!             start_audio(processor);
//!             Ok(())
//!         }
//!         Err(failed) => {
//!             let (plugin, error) = failed.into_parts();
//!             *slot = Slot::SetUp(plugin); // retry later, or drop it
//!             Err(error)
//!         }
//!     }
//! }
//! ```
//!
//! [`examples/realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-vst3/examples/realtime_host.rs)
//! does the same with a real audio thread (run it with `restart` as its last argument to see one).
//!
//! # The counters
//!
//! Everything the binding refuses, drops or survives is a count, never a silent loss and never a panic. A
//! count is **cumulative** and is never reset by a read; read it between blocks, off the audio thread. The
//! types are `u64` for a count of calls and [`tutti_units::Losses`] for a count of things lost (its `lost`
//! field is what a full queue dropped, `refused` what the binding declined).
//!
//! | Counter | Counts | Means |
//! |---|---|---|
//! | [`Counts::wrong_thread_calls`](crate::plugin::Counts::wrong_thread_calls) | host callbacks refused for the thread they came from, made off the realtime threads | the plugin broke a thread annotation; nothing was acted on |
//! | [`Counts::busy_calls`](crate::plugin::Counts::busy_calls) | calls refused because the app held the state they need | a plugin called back from inside an app call, or an app trait was running: the call answered the refusal |
//! | [`Counts::panics`](crate::plugin::Counts::panics) | host callbacks that panicked (in app code the callback ran), off the realtime threads | a bug in the app's `notify`, `HostGui` or `HostContextMenu`; the panic never reached C |
//! | [`Counts::host_events_lost`](crate::plugin::Counts::host_events_lost) | commands the queue could not take (`lost`) | the app polls too rarely, or too small a [`command_capacity`](host::Host::command_capacity) |
//! | [`Counts::edits_lost`](crate::plugin::Counts::edits_lost) | edits the carrier could not take, that were out of range, or that echoed the app's own `set_value` (`refused`) | an unknown parameter id past the slack ([`edit_capacity`](host::Host::edit_capacity)), or a plugin sending a bad value |
//! | [`Counts::menus_lost`](crate::plugin::Counts::menus_lost) | context menus and menu items refused at the caps (`lost`) | a plugin building more than [`MAX_MENUS`](ext::context_menu::MAX_MENUS) menus or [`MAX_ITEMS`](ext::context_menu::MAX_ITEMS) items |
//! | [`Counts::data_requests_lost`](crate::plugin::Counts::data_requests_lost) | well-formed data-exchange calls the binding declined | a queue opened while active, over the [limit](ext::data_exchange::DataExchangeLimit), or to a controller that cannot receive |
//! | [`Counts::malformed_data_calls`](crate::plugin::Counts::malformed_data_calls) | data-exchange calls that broke the header | a size of 0, a block freed twice, a null argument: the plugin has a bug |
//! | [`Counts::data_blocks_lost`](crate::plugin::Counts::data_blocks_lost) | `lockBlock` calls that found every block taken (`lost`) | the controller's receiver is slower than the processor: more blocks in the queue |
//! | [`Counts::deactivate_refusals`](crate::plugin::Counts::deactivate_refusals) | `setActive(false)` calls the plugin refused (the plugin is deactivated anyway) | a plugin bug; the plugin came back as `SetUp` |
//! | [`Counts::parked`](crate::plugin::Counts::parked) | **not cumulative**: the objects parked now | what the plugin keeps ([the lent-object rule](#the-lent-object-rule)) |
//! | [`ProcessorCounts::wrong_thread_calls`](crate::plugin::ProcessorCounts::wrong_thread_calls), [`ProcessorCounts::panics`](crate::plugin::ProcessorCounts::panics) | the same two, for what happened on a realtime thread (a plugin's call from `process`) | the plugin called the host from `process`; read them from the processor side. Each event is counted once, where it happens, so the two readings never add a call twice |
//! | [`ProcessorCounts::blocks_lost`](crate::plugin::ProcessorCounts::blocks_lost) | `process` and `flush` calls that returned an error while processing (`refused`) | the app built a block that does not match the plugin, or the plugin refused it: read the `process` error |
//! | [`ProcessorCounts::events_lost`](crate::plugin::ProcessorCounts::events_lost), [`ProcessorCounts::changes_lost`](crate::plugin::ProcessorCounts::changes_lost) | events and parameter points the plugin wrote that the process lists refused (`refused`) | the plugin wrote more than the activation's capacity, or something VST 3 does not allow |
//! | [`OutEvents::lost`](process::OutEvents::lost), [`OutChanges::lost`](process::OutChanges::lost) | the same, per list | read after a block, with the lists the app owns |
//!
//! # A plugin with a separate controller
//!
//! A VST 3 plugin is a *component* (`IComponent` and `IAudioProcessor`: the audio) and an *edit controller*
//! (`IEditController`: the parameters and the editor). They are either one object (a single-component
//! plugin, whose component is its own controller) or two classes of the factory: the component's
//! `getControllerClassId` names the controller class, and the factory lists it with the category
//! [`Category::ComponentController`](factory::Category::ComponentController). The app passes the
//! **component's** class id to [`create_plugin`](factory::Factory::create_plugin); the binding creates the
//! controller class itself, initializes both with the host context, connects the two halves
//! (`IConnectionPoint`, through proxies that deliver on the main thread) and gives the controller the component
//! handler. A two-component plugin whose halves lack `IConnectionPoint` is [`ErrorKind::Malformed`]
//! and nothing is left behind. What this means for the app:
//!
//! - [`Plugin::has_controller`](plugin::Plugin::has_controller) (a plugin without one is legal:
//!   [`params`](plugin::Plugin::params) and the other controller views answer `None`) and
//!   [`Plugin::has_separate_controller`](plugin::Plugin::has_separate_controller) say which case it is.
//! - **State is two blobs.** [`ext::state`] saves the component's and, for a separate controller, the
//!   controller's own; a load gives the component's bytes to `setState` and to the controller's
//!   `setComponentState`, so the controller's parameters follow. A single-component plugin has one blob.
//! - **The halves talk to each other** through [`ext::messaging`] (messages the connection delivers) and
//!   [`ext::data_exchange`] (blocks from the processor to the controller). The app can send a message to
//!   either half; it does not see the plugin's own traffic.
//! - **Edits come from the controller.** The editor edits the controller, the controller calls the component
//!   handler, and the app carries the value to the processor ([Parameter edits](#acting-on-notices)).
//!   `set_value` on the app's side goes to the controller; the app sends the same value to the processor as a
//!   parameter change.
//! - **Every view is offered in every state.** The controller exists, initialized and connected, from creation
//!   to the end of the plugin: `params()`, `state()` and the others work on an `Inactive`, a `SetUp` and an
//!   `Active` plugin alike, and activation and deactivation leave the controller alone.
//! - **Both halves end together**: `terminate` runs on the component and on a separate controller, in that
//!   order, after the connection is disconnected.
//!
//! # Errors
//!
//! Every fallible call returns [`Error`]: an [`ErrorKind`] (what sort of failure), a
//! reason, the plugin's raw `tresult` when a call answered one ([`Error::tresult`]) and, when there is one, a
//! [source](std::error::Error::source). The reason is the whole text `Display` prints, `"<call>: <what
//! happened>"` (for example "show the editor: the plugin refused"), so an error that passed through `?` still
//! says which call failed; it does **not** include the source, so walk
//! [`source()`](std::error::Error::source) to print the cause. The kind is what a host acts on; the reason is
//! text for people.
//!
//! | Kind | Whose fault | A host's policy | Returned by |
//! |---|---|---|---|
//! | [`InvalidInput`](ErrorKind::InvalidInput) | the caller's argument: an empty or over-long host name, a directory that names no bundle binary, an id VST 3 reserves, a text with a NUL, a capacity the memory cannot hold, buffers that do not match the plugin's buses, events or changes the plugin cannot be given, a call out of its place (a second view, a controller blob for a single-component plugin, a `Processor` of another plugin passed to `enter_on_main_thread`). The plugin was not called | fix the call | `Host::new`, `Module::open` (only the naming of a bundle's binary), `activate`, `process`, the extension setters and `state` |
//! | [`Refused`](ErrorKind::Refused) | the plugin answered false to a well-formed request (`kResultFalse`, `kInternalError`, `kInvalidArgument`, or an answer the call does not allow; a method says where false is the normal "none", as `param_at`'s) | retry, or tell the user | `Module::open` (the entry hook said `false`), `create_plugin` (`initialize`), `configure`, `activate`, `start_processing`, `process`, the extension calls |
//! | [`Malformed`](ErrorKind::Malformed) | the plugin broke the ABI or the spec: a `tresult` outside the set, a count below zero, a value out of its range, a null pointer or object where one is required, text that is not text; never `Refused`, `NotFound` or `Unsupported` | quarantine the plugin | class, bus and parameter reads, `create_plugin`, `Module::open` (a null factory), the extension calls |
//! | [`Unsupported`](ErrorKind::Unsupported) | the plugin does not offer the extension or interface the call needs (`kNotImplemented`, `kNoInterface`), an editor on a window system this binding does not host (Wayland) | do without | `configure` (a sample type the plugin cannot process), `create_plugin`, `ext::gui`, the controller calls |
//! | [`WrongState`](ErrorKind::WrongState), [`OutOfMemory`](ErrorKind::OutOfMemory) | the plugin answered `kNotInitialized` or `kOutOfMemory` | retry, or tell the user | the calls that read the answer |
//! | [`Incompatible`](ErrorKind::Incompatible) | the library is not a VST 3 module this binding can use: no mandatory entry or exit hook, no `GetPluginFactory` | skip the file | `Module::open` |
//! | [`NotFound`](ErrorKind::NotFound) | no such id or index: the class, bus, parameter, unit or program named does not exist | skip it | `create_plugin`, `Factory::class_info`, the controller and unit lookups |
//! | [`Io`](ErrorKind::Io) | the library path cannot be resolved or the library cannot be loaded (the source is the loader's error), or a stream the app gave (`Write`, `Read`) failed (an `io::Error`) | report | `Module::open`, the state, compatibility and unit-data calls |
//! | [`Panicked`](ErrorKind::Panicked) | a panic was caught in app code the call runs: the `Write` or `Read` of a stream | fix the app code | the state, compatibility and unit-data calls |
//! | [`Busy`](ErrorKind::Busy) | the audio-thread role is held: by another thread (transient: retry later), or by an `AudioThread` that was forgotten (permanent: it never ends) | retry later; for a forgotten `AudioThread`, fix the code that forgot it | `deactivate`, `close`, `Processor::enter`, `Plugin::enter_on_main_thread` |
//! | [`MainThread`](ErrorKind::MainThread) | `Processor::enter` on the plugin's own main thread: a setup error, never transient | take the role there with `Plugin::enter_on_main_thread(&mut processor)`, or run the audio callback on another thread | `Processor::enter` |
//! | [`Gone`](ErrorKind::Gone) | the activation this [`Processor`](plugin::Processor) belongs to has ended | stop calling it | `Processor::enter` |
//! | [`NotProcessing`](ErrorKind::NotProcessing), [`AlreadyProcessing`](ErrorKind::AlreadyProcessing) | the call is out of order | fix the call | `stop_processing`, `process`; `start_processing` |
//!
//! **Malformed against Refused.** A `Refused` plugin is working and said no; a `Malformed` one answered
//! something the VST 3 headers say it must never answer. A host retries or reports the first and may stop
//! using a plugin after the second. A walk over a list (classes, buses, parameters, units, programs, note
//! expressions, mappings) shows the same split: one **item** that breaks a rule is that item's `Err` and the
//! walk goes on, so `filter_map(Result::ok)` keeps the readable items where `?` in a loop stops at the first;
//! a **count** that breaks a rule (below zero, or over the binding's bound) fails the call that starts the
//! walk, or is the walk's only item.
//!
//! A call that consumes a plugin and fails gives it back in a [`Failed<S>`](Failed): one type for
//! `configure`, `activate`, `deactivate` and `close`, holding the plugin and the cause, and `!Send` for it.
//! `into_inner` returns the plugin and `into_parts` the plugin and the [`Error`]; `Error::from` drops the
//! plugin and keeps the [`Error`] (which is `Send + Sync`, so it goes into an `anyhow::Error`). It prints a fixed
//! text ("the plugin was not configured", "... activated", "... deactivated", "... closed") and its `source`
//! is the cause, so a printed chain shows the cause once, as in tutti-clap.
//!
//! **`?` and the handback errors.** Each converts into [`Error`] (`From`), dropping the plugin, so:
//!
//! - in a function that returns [`Error`], write `plugin.activate(..)?`;
//! - in one that returns `Box<dyn std::error::Error>`, `?` works on the handback error itself;
//! - in one that returns `anyhow::Result` or `Box<dyn Error + Send + Sync>`, `?` cannot convert a `!Send`
//!   error, and the compiler's message is long: write `.map_err(Error::from)?` to drop the plugin and keep the cause. `?` makes one conversion, so it cannot go
//!   through [`Error`] on its own.
//!
//! To keep the plugin (to retry a refused activation, say), take it with `into_inner` or `into_parts` first.
//!
//! ```
//! # use tutti_vst3::{ErrorKind, Failed};
//! # use tutti_vst3::events::EventCapacity;
//! # use tutti_vst3::param_changes::ChangeCapacity;
//! # use tutti_vst3::plugin::{Active, Plugin, Processor, SetUp};
//! /// Retries an activation that the plugin refused, with smaller lists.
//! fn activate(mut plugin: Plugin<SetUp>) -> Option<(Plugin<Active>, Processor)> {
//!     for queues in [128, 32, 8] {
//!         match plugin.activate(EventCapacity::default(), ChangeCapacity::new(queues, 16)) {
//!             Ok(active) => return Some(active),
//!             Err(failed) if failed.error().kind() == ErrorKind::Refused => plugin = failed.into_inner(),
//!             Err(_) => return None,
//!         }
//!     }
//!     None
//! }
//! # let _: fn(Plugin<SetUp>) -> Option<(Plugin<Active>, Processor)> = activate;
//! # fn _unused(_: Failed<SetUp>) {}
//! ```
//!
//! An [`Incompatible`](ErrorKind::Incompatible) error names no plugin version: it ends `Module::open` before
//! the factory exists (no entry or exit hook, no `GetPluginFactory`), and a VST 3 module has no version to
//! read until its factory answers.
//!
//! # Trust and what is checked
//!
//! A plugin is native code in the host's process: loading a module runs its initializers, and a plugin that
//! over-releases an object or keeps a host object past its life can corrupt the host. The app decides which
//! libraries to open, and [`Module::open`](module::Module::open) is a safe function on that understanding, as
//! running any program is.
//!
//! What the binding makes checkable from safe Rust, so a plugin that *mishandles* the API is an error and not
//! undefined behaviour:
//!
//! - every argument of `configure`, `activate` and `process` against what the plugin declared (frame count,
//!   the active buses and their channel counts, buffer lengths, the sample type, in-place pairs, event bus,
//!   channel, note id and order, parameter queue ids, order and offsets, a transport whose rate and clock
//!   fit), **before** the plugin is called;
//! - every string, count and pointer a plugin hands back: strings are never repaired (a class name that is
//!   not UTF-8 is an error), a C string read from a fixed array is bounded by the array, a count below zero
//!   or a value outside its range is [`ErrorKind::Malformed`], and a plugin's output events and parameter
//!   points the lists refuse are counted ([`ProcessorCounts::events_lost`](crate::plugin::ProcessorCounts::events_lost));
//! - the thread of every host callback, with a panic guard around each (a panic never unwinds into C);
//! - the objects lent to a plugin ([the lent-object rule](#the-lent-object-rule)).
//!
//! What it cannot do:
//!
//! - make the plugin's own code safe. A plugin that crashes, corrupts memory, or never returns from a call,
//!   takes the host down or hangs it. Hosting a plugin in another process is the app's remedy, and this crate
//!   has no part in it;
//! - make the pointer of [`Plugin::raw_component_interface`](plugin::Plugin::raw_component_interface) or
//!   [`Factory::raw_create_instance`](factory::Factory::raw_create_instance) safe: it is an opaque
//!   reference-counted pointer with no safe method on it, and using it is the caller's `unsafe`.
//!   [`Plugin::raw_plugin`](plugin::Plugin::raw_plugin), the plugin's own component, is an `unsafe fn`
//!   because a call through it can change the plugin's state behind the binding's back;
//! - guarantee that the *app* follows the poll loop: a command that is not read is lost when the queue fills,
//!   and an offered interface that the app does not serve is a broken promise to the plugin.
//!
//! # Audio-thread collections
//!
//! The lists a block fills (the process-time event and parameter lists, [`process::OutEvents`] and
//! [`process::OutChanges`]) are `Vec`s whose capacity is reserved when the plugin is activated or the list is
//! built, and every push is checked against it: a push past it is refused and counted, and nothing grows or
//! allocates in a block. They become `tutti_rt_capped_vec::CappedVec`s when the crate adopts the split
//! `tutti-rt` crates.
//!
//! # Dependencies in the public API
//!
//! Every dependency crate whose types the API names is re-exported at the root, so an app writes
//! `tutti_vst3::tutti_units::Samples` and gets the revision this crate was built against, never "expected
//! `Samples`, found `Samples`": [`tutti_units`] (quantities and ids), [`tutti_buffers`] (audio views and
//! `Float`), [`tutti_events`] (`Events`, `Timed`), [`tutti_midi1`] (note numbers and channels),
//! [`tutti_rt_main_thread`] (`MainThreadMarker`), [`keyboard_types`] (the keys sent to an editor),
//! [`raw_window_handle`] (the parent window of the [editor](ext::gui)) and [`color`] (the color of a channel
//! context). `bitflags` is not re-exported: the flag types it generates are used through their own inherent
//! methods and the standard traits, and no signature names a `bitflags` item.
//!
//! The types an app makes to call the API:
//!
//! | Type | Crate | Made with |
//! |---|---|---|
//! | `SampleRate`, `Samples`, `ParamId`, `Normalized`, `Latency` | [`tutti_units`] | `SampleRate::new(48_000.0)` (an `Option`), `Samples::new(64)`, `Normalized::new(0.5)` (an `Option`, `0..=1`), `ParamId::new(7)` |
//! | `MaxBlock`, `ChannelCount`, `Planes`, `PlanesMut` | [`tutti_buffers`] | `MaxBlock::new(Samples::new(512))`; `SpeakerMask::channels()` gives a bus's `ChannelCount` ([`BusLayout::active_audio`](bus::BusLayout::active_audio) gives those of the active buses; `STEREO`, `from_count(u16)` and `clamped(usize)` exist too); `PlanesMut::new(&mut data, channels)` (planar: one plane per channel, back to back) |
//! | `Events`, `Timed` | [`tutti_events`] | an event stream over a block's length ([`Process::in_events`](process::Process::in_events)) |
//! | `NoteNumber`, `MidiChannel` | [`tutti_midi1`] | `NoteNumber::new(60)` (an `Option`) for a [`NoteOn`](events::NoteOn) |
//! | `MainThreadMarker` | [`tutti_rt_main_thread`] | `MainThreadMarker::new()` on the main thread |
//!
//! These crates are **pre-1.0**: `color` 0.3, `raw-window-handle` 0.6, `keyboard-types` 0.8 and the `tutti_*`
//! crates (which this crate pins by git revision) may break in a minor release, and so may this crate's API
//! where it exposes them. A semver-breaking change of one of them is a breaking release of `tutti-vst3`.
//!
//! # Conventions
//!
//! - **Typed values.** A quantity that has a `tutti_units` unit uses it (`Samples`, `SampleRate`, `Latency`,
//!   `Normalized`, `ParamId`, ...). A field with no unit stays a bare number: a bus's channel count and a
//!   [`Transport`](events::Transport)'s `tempo` (a [`SpeakerMask`](id::SpeakerMask) gives its
//!   `ChannelCount` with `channels`).
//! - **Ids.** A class is a [`ClassId`](id::ClassId) (built with [`inline_uid`](id::inline_uid) or parsed from
//!   the text of a UID), an interface an [`InterfaceId`](id::InterfaceId), a unit a [`UnitId`](id::UnitId), a
//!   program list a [`ProgramListId`](id::ProgramListId); only a parameter's id is the shared
//!   `tutti_param::ParamId`. An id VST 3 reserves is refused by a constructor that returns `Option`.
//! - **`new`.** `new` checks a range and returns `Option` (or `Result`); a value the app builds takes `new` for
//!   its required fields and `with_x` for an optional one (`ClassInfo::new(id, name, source).with_vendor(..)`).
//!   A value of which every number is valid has an infallible `new` and `get` ([`BusChannel`](events::BusChannel));
//!   a set of bits is `from_bits` and `bits` ([`SpeakerMask`](id::SpeakerMask), [`SilenceFlags`](audio_buffer::SilenceFlags)),
//!   and a byte id is `from_bytes` and `to_bytes` ([`ClassId`](id::ClassId)).
//! - **Records.** A public record whose fields VST 3 may extend is `#[non_exhaustive]`, so a new field is not
//!   a breaking change. One a plugin produces (`BusInfo`, `ParamInfo`, `ClassInfo`, ...) is read through
//!   its fields and made by the binding.
//! - **Names.** A setter is `with_x` on a builder (consuming) and the getter of the same value is `x()` where the
//!   builder is a value the app keeps ([`Host`](host::Host)'s `command_capacity()`); a [`Process`](process::Process)
//!   is built for one block and read by nobody, so its `audio_inputs(..)` and `audio_outputs(..)` take no `with_`; a
//!   host interface the app offers is `offer_x` (`offer`, `with_gui`, `with_context_menu`).
//! - **Iterators.** A list a plugin reports (classes, buses, parameters, units) is a named iterator that is
//!   `ExactSizeIterator + FusedIterator`; each item is a round trip to the plugin, and an item may be an
//!   `Err`: the walk continues after it (see [Errors](#errors)). The one list of unknown length, the open
//!   data-exchange queues ([`DataQueues`](ext::data_exchange::DataQueues)), is neither, as its rustdoc says.
//!
//! # Feature flags
//!
//! Neither flag is on by default.
//!
//! - **`serde`**: `Serialize` and `Deserialize` for the plain data types: ids, units, flags, closed enums and
//!   the records a plugin describes itself with ([`ClassInfo`](factory::ClassInfo), [`BusInfo`](bus::BusInfo),
//!   ...). A range-checked value deserializes through its `new`, so a document cannot carry one the type
//!   refuses.
//! - **`moduleinfo`**: the `moduleinfo` module, which reads a bundle's `Contents/Resources/moduleinfo.json`
//!   (its classes, without loading the module). It adds no dependency. It is a feature, and [`compat`] is not,
//!   because `compat` is part of the SDK's own interface set (`IPluginCompatibility`) and every host that loads
//!   a module may need it, while `moduleinfo` is a second way to list classes that a host opts into, with a
//!   JSON5 reader of its own to compile.
//!
//! The run loop ([`ext::run_loop`]) exists on Linux only. An editor on Wayland is not hosted: the window is
//! refused with [`ErrorKind::Unsupported`], and X11 embedding covers Linux.
//!
//! # Modules
//!
//! The modules follow the VST 3 headers; every item has one path. The crate root holds the errors ([`Error`],
//! [`ErrorKind`] and [`Failed`], which hands a plugin back) and the re-exports named above.
//!
//! | Module | VST 3 header | Holds |
//! |---|---|---|
//! | [`module`] | `module.h` (the SDK's hosting code) | [`Module`](module::Module): load a library and run its entry hook; [`module::bundle`] names a bundle's binary |
//! | [`search`] | | the folders a host searches for bundles |
//! | `moduleinfo` | `moduleinfo.json` | a bundle's classes without loading it (feature `moduleinfo`) |
//! | [`factory`] | `ipluginbase.h` | [`Factory`](factory::Factory), [`ClassInfo`](factory::ClassInfo), [`plug_type`](factory::plug_type) |
//! | [`compat`] | `iplugincompatibility.h` | the compatibility JSON of a class |
//! | [`host`] | `ivsthostapplication.h`, `ivsteditcontroller.h` (handler) | [`Host`](host::Host), [`Notices`](host::Notices), [`HostEvent`](host::HostEvent), the offer flags |
//! | [`plugin`] | `ivstcomponent.h`, `ivstaudioprocessor.h` | [`Plugin`](plugin::Plugin), [`Processor`](plugin::Processor), [`AudioThread`](plugin::AudioThread) |
//! | [`bus`] | `ivstcomponent.h` | buses, arrangements and the layout of an activation |
//! | [`process`] | `ivstaudioprocessor.h` | [`Process`](process::Process), [`ProcessSetup`](process::ProcessSetup), the output lists |
//! | [`audio_buffer`] | `ivstaudioprocessor.h` | one bus's planar buffer for one block |
//! | [`events`] | `ivstevents.h`, `ivstprocesscontext.h` | the events of a block and the [`Transport`](events::Transport) |
//! | [`param_changes`] | `ivstparameterchanges.h` | the parameter changes of a block |
//! | [`ext`] | the controller and the optional interfaces | one module per header: parameters, state, messaging, editor, menus, units, note expressions, MIDI mapping, data exchange, ... |
//! | [`id`] | `funknown.h`, `vsttypes.h` | the id and mask types the rest names |
//!
//! # The typestate's edges
//!
//! A plugin is `Plugin<Inactive>` until `configure`, which gives a `Plugin<SetUp>`; `activate` gives a
//! `Plugin<Active>` and the audio-thread [`Processor`](plugin::Processor); `deactivate` gives the `SetUp` plugin
//! back. A call off an edge does not compile, and each block below names one and fails for that reason.
//!
//! An inactive plugin cannot be activated, and cannot be deactivated:
//!
//! ```compile_fail,E0599
//! use tutti_vst3::plugin::{Inactive, Plugin};
//! fn skip_setup(plugin: Plugin<Inactive>) {
//!     let _ = plugin.activate(Default::default(), Default::default());
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use tutti_vst3::plugin::{Inactive, Plugin};
//! fn never_active(plugin: Plugin<Inactive>) {
//!     let _ = plugin.deactivate();
//! }
//! ```
//!
//! An active plugin cannot be activated again, set up again, or have a bus activated:
//!
//! ```compile_fail,E0599
//! use tutti_vst3::plugin::{Active, Plugin};
//! fn again(plugin: Plugin<Active>) {
//!     let _ = plugin.activate(Default::default(), Default::default());
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use tutti_vst3::plugin::{Active, Plugin};
//! use tutti_vst3::process::ProcessSetup;
//! fn reconfigure(plugin: Plugin<Active>, setup: ProcessSetup) {
//!     let _ = plugin.configure::<f32>(setup);
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use tutti_vst3::bus::{Direction, MediaType};
//! use tutti_vst3::plugin::{Active, Plugin};
//! fn bus(plugin: &mut Plugin<Active>) {
//!     let _ = plugin.activate_bus(MediaType::Audio, Direction::Input, 0);
//! }
//! ```
//!
//! The audio thread's calls belong to [`AudioThread`](plugin::AudioThread), not to the main-thread handle:
//!
//! ```compile_fail,E0599
//! use tutti_vst3::plugin::{Active, Plugin};
//! fn on_main(plugin: &mut Plugin<Active>) {
//!     let _ = plugin.start_processing();
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use tutti_vst3::plugin::{Active, Plugin};
//! fn on_main(plugin: &mut Plugin<Active>) {
//!     let _ = plugin.process(todo!::<tutti_vst3::process::Process<'_, '_, '_, f32>>());
//! }
//! ```
//!
//! A block of `f32` takes `f32` buffers:
//!
//! ```compile_fail,E0308
//! use tutti_vst3::audio_buffer::AudioBufferMut;
//! use tutti_vst3::process::Process;
//! use tutti_vst3::tutti_units::Samples;
//! fn mixed(out: &mut [AudioBufferMut<'_, f64>]) {
//!     let _ = Process::<f32>::new(Samples::new(64)).audio_outputs(out);
//! }
//! ```
//!
//! A view borrows the plugin mutably, so two views of one plugin are never alive together:
//!
//! ```compile_fail,E0499
//! use tutti_vst3::plugin::{Inactive, Plugin};
//! fn two(plugin: &mut Plugin<Inactive>) {
//!     let params = plugin.params();
//!     let state = plugin.state();
//!     let _ = (params, state);
//! }
//! ```
//!
pub use color;
pub use keyboard_types;
pub use raw_window_handle;
pub use tutti_buffers;
pub use tutti_events;
pub use tutti_midi1;
pub use tutti_param;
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
mod parked;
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

pub use error::{Error, ErrorKind, Failed};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

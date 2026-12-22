# Reference: the headers

Each CLAP header the crate binds has one section below, in the order a host meets them. Every item is named from the crate root.

## Entry

`clap_plugin_entry` (entry.h): a loaded `.clap` library.

A plugin library is native code that runs when it is loaded and whenever it is called: opening one trusts
it to follow CLAP, as running any program does. [`Entry::open`] is safe on that understanding.

The library is initialized once per file, however many [`Entry`] values and plugins share it: `init` runs
when the first is opened and `deinit` when the last `Entry` and the last plugin made from it are gone,
after which the library is unloaded. An [`Entry`] is `Send + Sync` and cheap to clone. On macOS the path may
be a `.clap` bundle directory; elsewhere it is the library file.

From an entry the app takes [`plugin_factory`](Entry::plugin_factory) (the plugins) and
[`preset_discovery_factory`](Entry::preset_discovery_factory) (the presets), then creates a plugin with a
[`Host`]: see the [crate docs](crate#quick-start) for the whole path.

## Factories

The factories of a CLAP library (`factory/`).

A `.clap` library is opened as an [`Entry`], and the entry hands out factories: objects
with a CLAP-defined id that each answer one kind of question about the library. Every method of a factory is
`[thread-safe]`, so the factory types are `Send + Sync`, and each borrows the entry it came from, which keeps
the library loaded.

- [`plugin_factory`](#plugin-factory) lists the plugins in the library and makes them
  ([`Entry::plugin_factory`]). Every library has one.
- [`preset_discovery`](#preset-discovery-factory) lists the preset providers and lets an app index presets without loading a plugin
  ([`Entry::preset_discovery_factory`]).
- With the `unstable-drafts` feature, `plugin_invalidation` says where else a library's plugins may be
  found and `plugin_state_converter` converts other formats' state to CLAP's.

A factory this crate does not model is reached with
[`Entry::raw_factory`], whose use is the caller's `unsafe`.

### Examples

```no_run
use tutti_clap::Entry;

let entry = Entry::open("/usr/lib/clap/example.clap")?;
println!("plugins: {}", entry.plugin_factory().map_or(0, |f| f.descriptors().len()));
println!("preset providers: {}", entry.preset_discovery_factory().is_some());
# Ok::<(), tutti_clap::Error>(())
```

## Plugin factory

`clap_plugin_factory` (factory/plugin-factory.h): the plugins a library offers.

One `.clap` file may hold several plugins. The plugin factory counts them, describes each with a
[`Descriptor`] (id, name, vendor, features, ...), and creates one by id.

### Using it

1. [`Entry::open`] the library and ask it for [`Entry::plugin_factory`], which is `None` for a library that
   offers no plugins.
2. [`descriptors`](PluginFactory::descriptors) walks the plugins in index order. A descriptor is an owned
   copy: it needs neither the factory nor the library afterwards, so a plugin scanner can list a library,
   close it and show the result. Scanning loads the library but creates no plugin.
3. [`create_plugin`](PluginFactory::create_plugin) makes the plugin whose [`Descriptor::id`] is given, for a
   [`Host`]. The result is a [`Plugin<Inactive>`](Plugin): `init` has run and nothing else has.

### The factory and the host

The plugin keeps a pointer to the `clap_host` it was made with, so the binding builds one for each plugin
from the [`Host`] given to [`create_plugin`](PluginFactory::create_plugin): the host's name and version, the
extensions it [offers](Host::with_extensions), its capacities and its wake ([`Host::with_notify`]). The plugin owns
that state; the [`Host`] is only read during the call, so one [`Host`] makes any number of plugins and may be
dropped afterwards. The [`Host`] is `!Send` and made from a
[`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker), and `create_plugin` must be called on
that thread because `init` is `[main-thread]`; the plugin then lives on that thread.

Each plugin holds a clone of the [`Entry`], so the library stays loaded until the last plugin made from it
is dropped, even when the app drops its own [`Entry`] first.

### Errors

The plugin side that breaks the header is [`ErrorKind::Malformed`]: a
descriptor without an id or a name, a string that is not UTF-8, a factory with no `get_plugin_descriptor`.
A descriptor of an unusable `clap_version` is [`ErrorKind::Incompatible`].
A library that declines to make a plugin (an unknown id, say) is
[`ErrorKind::Refused`].

### Examples

List a library's plugins, with the features that tell an instrument from an effect:

```no_run
use tutti_clap::{Entry, PLUGIN_FEATURE_INSTRUMENT};

fn list(path: &str) -> Result<(), tutti_clap::Error> {
    let entry = Entry::open(path)?;
    let Some(factory) = entry.plugin_factory() else {
        return Ok(());
    };
    for descriptor in factory.descriptors() {
        let descriptor = descriptor?;
        let kind = if descriptor.features.iter().any(|f| f == PLUGIN_FEATURE_INSTRUMENT) {
            "instrument"
        } else {
            "other"
        };
        println!(
            "{} {:?} ({kind}) features: {}",
            descriptor.id,
            descriptor.name,
            descriptor.features.join(", "),
        );
    }
    Ok(())
}
# let _ = list;
```

Create the first plugin for a host:

```no_run
use tutti_clap::Entry;
use tutti_clap::Host;
use tutti_clap::tutti_rt_main_thread::MainThreadMarker;

fn first(path: &str, main: MainThreadMarker) -> Result<(), tutti_clap::Error> {
    let entry = Entry::open(path)?;
    let factory = entry.plugin_factory().expect("a plugin factory");
    let host = Host::new(main, "my-host", "0.1")?;
    let descriptor = factory.descriptors().next().expect("a plugin")?;
    let plugin = factory.create_plugin(&host, &descriptor.id, None)?;
    println!("{}", plugin.descriptor());
    Ok(())
}
# let _ = first;
```

## Preset discovery factory

`clap_preset_discovery_factory` (factory/preset-discovery.h): the presets a library offers.

A host indexes presets through a [`Provider`]: it creates one from the [`PresetDiscoveryFactory`], runs
[`init`](Provider::init) to learn what it declared (filetypes, locations, sound packs), then asks it for the
metadata of each file with [`metadata`](Provider::metadata). The indexer and the metadata receiver are
callbacks the host gives the provider; the binding builds them, collects what the provider declares, and
passes the metadata on to a [`MetadataReceiver`].

A provider's extension is reachable only after `init` (the header forbids the call before):

```compile_fail,E0599
use tutti_clap::{Created, Provider};

fn before_init(provider: &mut Provider<Created>) {
    provider.raw_extension(c"example.extension");
}
```

and so is reading metadata:

```compile_fail,E0599
use tutti_clap::{Created, MetadataReceiver, Provider};
use tutti_clap::PresetLocation;

fn before_init(provider: &mut Provider<Created>, receiver: &mut dyn MetadataReceiver) {
    provider.metadata(PresetLocation::Plugin, receiver).ok();
}
```

### Examples

```no_run
use tutti_clap::Entry;
use tutti_clap::IndexerInfo;

let entry = Entry::open("/usr/lib/clap/example.clap")?;
let factory = entry.preset_discovery_factory().expect("a preset discovery factory");
let indexer = IndexerInfo::new("my host");
for descriptor in factory.descriptors() {
    let descriptor = descriptor?;
    let (_provider, declarations) = factory.create(&indexer, &descriptor.id)?.init()?;
    println!("{}: {} locations", descriptor.name, declarations.locations.len());
}
# Ok::<(), tutti_clap::Error>(())
```

## Plugin

`clap_plugin` (plugin.h): a plugin instance, its descriptor, and its lifecycle as types.

CLAP's thread annotations are where a method exists: [`Plugin<S>`] is the main-thread handle, in the
state [`Inactive`] or [`Active`]; [`Processor`] is the `Send` half that
[`activate`](Plugin::activate) splits off, and [`AudioThread`] is the audio-thread role it hands out,
one block at a time.

### States

```text
                activate                  enter (per block), or enter_on_main_thread
  Plugin<Inactive> ─────▶ Plugin<Active> + Processor ─────▶ AudioThread
        ▲                        │                              │ start_processing ▶ Processing: process
        └────── deactivate ──────┘                              ▼
                                                         released at the end of the block
```

| Where | Calls |
|---|---|
| `Plugin<Inactive>` | [`activate`](Plugin::activate); the scans of ports, parameters and state; `flush` of the parameters |
| `Plugin<Active>` | [`deactivate`](Plugin::deactivate), [`enter_on_main_thread`](Plugin::enter_on_main_thread); the same scans where CLAP allows them while active; `latency`, `voice_info` |
| any `Plugin<S>` | [`take_notices`](Plugin::take_notices), [`host_events`](Plugin::host_events), [`on_main_thread`](Plugin::on_main_thread), [`close`](Plugin::close), [`descriptor`](Plugin::descriptor), the counters |
| [`Processor`] | [`enter`](Processor::enter) (never waits; refused on the plugin's own thread), [`counts`](Processor::counts) |
| [`AudioThread`] | [`start_processing`](AudioThread::start_processing), [`process`](Processing::process) (on the [`Processing`] it gives), [`stop_processing`](AudioThread::stop_processing), [`reset`](AudioThread::reset), the `Audio` views |

With the `unstable-drafts` feature a plugin is also `Activating` or `Deactivating` while a background job
runs (`Plugin::activate_in_background`); those states have only the calls that cannot race the job.
[`State`] and [`Main`] are sealed traits: they name the states and cannot be implemented elsewhere.

### Choosing the activation's arguments

[`activate`](Plugin::activate) takes the sample rate, the smallest and largest block `process` will be given
(`min_frames <= max_frames`, both in `1..=i32::MAX`; a host that always renders the same block size passes it
twice) and an [`EventCapacity`]: the most input events, and raw-event payload bytes, one block takes. The
plugin's audio ports are read at activation, and every `process` is checked against them.

### The audio-thread role

[`Processor::enter`] takes the role without waiting, and the [`AudioThread`] releases it when it drops.
One holder at a time. [`deactivate`](Plugin::deactivate) and the drop of a [`Plugin`] wait for a block in
flight, so hold the [`AudioThread`] for one block. [`Plugin::close`] never waits and gives the plugin back
while the role is held. Nothing on the audio thread allocates, frees, locks or waits.

A thread that is the plugin's main thread cannot [`enter`](Processor::enter) ([`ErrorKind::MainThread`]):
one thread that is both (an offline bounce) takes the role with [`Plugin::enter_on_main_thread`], whose
[`AudioThread`] and the plugin come back together, as `split_at_mut` gives two halves: the plugin stays
mutably borrowed while the [`AudioThread`] is used, and the app's main-thread calls meanwhile go through the
`&mut Plugin` that came with it.

### Dropping

A [`Plugin`] runs CLAP's order when dropped: the gui is destroyed, the plugin is deactivated (stopping
processing first) and destroyed. The drop never panics (see the `# Panics` of [`Plugin`]). Drop a
[`Processor`] on a control thread, between streams.

## Host

`clap_host` (host.h): what a host tells a plugin about itself, and what the plugin asks of it.

A [`Host`] is built once on the main thread and passed to
[`create_plugin`](PluginFactory::create_plugin); every plugin made with it
shares its facts, its command-queue size and the host extensions it offers. Then the traffic is one-way
from the plugin to the app, and **pull**: the binding records what a plugin calls, and the app reads it
(the poll loop is in the [crate docs](crate#the-host-side-a-poll-loop)).

| Plugin said | Carrier | The app reads it with |
|---|---|---|
| restart, process, callback, params flush | level: [`Requests`] in [`Notices`] | [`Plugin::take_notices`] |
| latency, tail, state, timers, ... changed | level: [`Changed`] in [`Notices`] | the same |
| a rescan of audio ports, note ports, parameters | level: the flags ORed in [`Notices`] | the same |
| `params.clear`, preset results, drafts' undo and transport requests | ordered queue: [`HostEvent`] | [`Plugin::host_events`] |
| a gui, context-menu or thread-pool request that needs an answer | a trait the app registered: [`HostGui`], [`HostContextMenu`], [`HostThreadPool`] | called by the binding on the thread CLAP names |
| a log message | ordered queue: [`PluginLog`], or the real-time log of `tutti_rt_log` on the audio thread | [`Plugin::plugin_logs`] |

### Offering extensions

An extension is offered by a [`HostExtensions`] flag ([`Host::with_extensions`]; a pure duty of the app), a builder
that takes a fact ([`with_audio_ports`](Host::with_audio_ports), [`with_note_ports`](Host::with_note_ports))
or a builder that registers a trait ([`with_gui`](Host::with_gui),
[`with_context_menu`](Host::with_context_menu), [`with_thread_pool`](Host::with_thread_pool)). Offering
is a promise that the app does the duty; `get_extension` answers null for an extension that was not
offered. The flags and their duties:

| Flag | The plugin may call | The app must |
|---|---|---|
| `PARAMS` | `rescan`, `clear`, `request_flush` | re-read the parameters after [`Notices::params`], clear what [`HostEvent::ParamsClear`] names, flush after [`Requests::PARAMS_FLUSH`] |
| `AUDIO_PORTS_CONFIG`, `SURROUND`, `AMBISONIC` | `rescan`, `changed` | re-read after the matching [`Changed`] flag |
| `LATENCY`, `TAIL` | `changed` | re-read after [`Changed::LATENCY`] (restart an active plugin) or [`Changed::TAIL`] |
| `STATE` | `mark_dirty` | save again after [`Changed::STATE_DIRTY`] |
| `NOTE_NAME`, `VOICE_INFO`, `REMOTE_CONTROLS` | `changed`, `suggest_page` | re-read after the flag; show [`Notices::suggest_page`] |
| `PRESET_LOAD` | `on_error`, `loaded` | take [`HostEvent::PresetError`] and [`HostEvent::PresetLoaded`] |
| `TIMER_SUPPORT`, `POSIX_FD_SUPPORT` | `register_timer`, `register_fd`, ... | schedule [`Plugin::timers`] / watch `Plugin::fds` after [`Changed::TIMERS`] / [`Changed::FDS`], call `on_timer` / `on_fd` |
| `TRACK_INFO` | `get` | give the track with [`Plugin::update_track_info`] |

### Always offered

The extensions whose duty is the binding's own are offered whatever the app says: `clap.log`,
`clap.thread-check`, `clap.event-registry` and, with the `unstable-drafts` feature,
`clap.background-progress`.

- **Logging.** A message from a thread that does not hold the audio-thread role is queued as a [`PluginLog`]
  (its [`LogSeverity`] and text), and the app takes it with [`Plugin::plugin_logs`]; the binding logs nothing
  itself. A message past [`Host::with_log_capacity`] or [`Host::with_max_message_bytes`], null or not UTF-8 is
  counted in [`Counts::plugin_logs_lost`]. A message from a thread inside
  `process` goes to the real-time log of `tutti_rt_log` instead (the audio thread must not call a
  subscriber), with the same target and fields and at most 1024 bytes of text. The app's audio thread
  sets its level with `tutti_rt_log::set_max_level` (a thread starts at `OFF`), flushes it into a ring
  after its call, and a control thread emits the records. A null or non-UTF-8 message is dropped.
- **Thread checks.** `is_main_thread` is true on the plugin's main thread (also while that thread holds the role
  offline, where both answers are true); `is_audio_thread` is true on the thread that holds the role.

### Loss

Nothing the plugin calls ever blocks. What cannot be recorded is counted:
[`host_events_lost`](Counts::host_events_lost) (a full queue, an oversize or unreadable
command), [`wrong_thread_calls`](Counts::wrong_thread_calls) (a call from the wrong thread),
[`busy_calls`](Counts::busy_calls) (a call refused because the app
holds the state it needs, a [`Timers`] or
[`Fds`] guard, or the call is re-entrant) and
[`panics`](Counts::panics). A call is counted in one of them only. A level is never lost.

## Process

`clap_process` (process.h): one block of audio and events.

A block is a [`Process`] value: the frame count, the audio buffers of each port, the input events, a place
for the plugin's output events and the transport. [`Processing::process`]
checks it against what the plugin declared, calls the plugin and returns a [`ProcessStatus`].

- **Frames.** `frames` is within the `[min, max]` of the activation. Every buffer holds exactly `frames`
  frames per channel.
- **One buffer per active port,** in port order: every port is active unless
  [switched off](PluginAudioPortsActivation), and the binding gives an inactive one zeros of its own. A plugin that declares audio ports refuses a block without them (`InvalidInput`): a block built with
  [`Process::new`] alone is for a plugin with none.
- **Audio** is planar: a port's channels are one plane each, back to back
  ([`PlanesMut::new`](tutti_buffers::PlanesMut::new) over one slice and a `ChannelCount`). An
  [`AudioInput::InPlace`] input shares the buffer of the output
  its `in_place_pair` names. `f32` blocks are always legal; `f64` blocks need an
  [`activate::<f64>`](Plugin::activate), which needs `SUPPORTS_64BITS` on every active port.
- **Input events** are [`Events`](tutti_events::Events) over a slice of
  [`Timed<Event>`](tutti_events::Timed): sorted, each offset inside the block, made for this block's length
  (`Events::new(&items, frames)`). At most the activation's [`EventCapacity`].
- **Output events** go to an [`OutEvents`] built before the stream starts; `process` empties it when it
  starts, so read it between blocks.
- **Steady time** is monotonic: a set time may not go backward except after
  [`reset`](AudioThread::reset) and at a new activation.

What is refused before the plugin is called is listed in the `# Errors` of
[`Processing::process`].

```
use tutti_clap::{Event, EventBody, ParamValue};
use tutti_clap::Process;
use tutti_clap::tutti_events::{Events, Timed};
use tutti_clap::tutti_units::Samples;
use tutti_clap::tutti_param::ParamId;

let frames = Samples::new(64);
// One parameter change, 16 frames into the block.
let items = [Timed::new(
    Samples::new(16),
    Event::new(EventBody::ParamValue(ParamValue::new(ParamId::new(1), 0.5))),
)];
let events = Events::new(&items, frames).expect("sorted and inside the block");
let block = Process::<f32>::new(frames).in_events(events);
assert_eq!(format!("{block:?}").contains("frames"), true);
```

## Events

The events of events.h: what a host sends a plugin in `process`, and what the plugin sends back.

A stream of input events is a slice of [`Timed<Event>`](tutti_events::Timed) (an offset in frames from the
block's start and an [`Event`]: flags and an [`EventBody`]) that `tutti_events::Events::new(&items, frames)`
checks is sorted and inside the block. Pass it with [`Process::in_events`].
What the plugin sends back is read with [`OutEvents::iter`]. Events are
typed (`NoteOn`, `ParamValue`, `Midi`, ...); an event of a space the crate does not know is
[`RawEvent`]. Ranges CLAP states (a velocity, a pan, a note id) are range-checked types: building one
outside its range is not possible.

```
use tutti_clap::{Event, EventBody, ParamValue};
use tutti_clap::tutti_events::{Events, Timed};
use tutti_clap::tutti_units::Samples;
use tutti_clap::tutti_param::ParamId;

let items = [Timed::new(
    Samples::new(0),
    Event::new(EventBody::ParamValue(ParamValue::new(ParamId::new(3), 0.25))),
)];
let events = Events::new(&items, Samples::new(32))?;
assert_eq!(events.len(), 1);
# Ok::<(), tutti_clap::tutti_events::EventsError>(())
```

An event's header time is the [`Timed`](tutti_events::Timed) offset it travels with, so an
[`Event`] holds the flags and the body.

### Building a block's events without allocating

The audio thread must not allocate, so a block's list is not a `Vec` made per block. Allocate one list
with the thread, with room for the most events a block takes (the same number the activation reserved in
its [`EventCapacity`]), and reuse it: `clear` keeps the room, and pushing below it allocates nothing. The
main thread reaches the audio thread through a bounded queue that was allocated before the first block:
any wait-free or lock-free queue that never allocates when it pushes or pops (a bounded
`std::sync::mpsc::sync_channel` as below; an SPSC ring such as `rtrb` is the usual choice in production). A
full queue refuses the push and gives the change back: the main thread retries or counts it, and never
waits.

```
use std::sync::mpsc::{self, Receiver};
use tutti_clap::{Event, EventBody, ParamValue};
use tutti_clap::tutti_events::{Events, EventsError, Timed};
use tutti_clap::tutti_units::Samples;
use tutti_clap::tutti_param::ParamId;

/// What the main thread sends: a change and the frame of the block it should land on, in time order.
struct Change {
    frame: usize,
    id: ParamId,
    value: f64,
}

/// Fills `items` (allocated once, with its capacity) from the queue, without allocating.
fn fill(items: &mut Vec<Timed<Event<'static>>>, queue: &Receiver<Change>, frames: usize) {
    items.clear();
    while items.len() < items.capacity() {
        let Ok(change) = queue.try_recv() else { break };
        // Past the block's end the change lands on its last frame; a later change never sorts before it.
        let at = Samples::new(change.frame.min(frames - 1));
        items.push(Timed::new(
            at,
            Event::new(EventBody::ParamValue(ParamValue::new(change.id, change.value))),
        ));
    }
}

# fn main() -> Result<(), EventsError> {
let (to_audio, queue) = mpsc::sync_channel(64); // allocated here, on the main thread
let mut items = Vec::with_capacity(16); // allocated with the audio thread

// Main thread: `try_send` never waits; a full queue gives the change back.
let change = Change { frame: 10, id: ParamId::new(3), value: 0.25 };
assert!(to_audio.try_send(change).is_ok());

// Audio thread, each block:
fill(&mut items, &queue, 64);
let events = Events::new(&items, Samples::new(64))?;
assert_eq!(events.len(), 1);
// ... `Process::<f32>::new(frames).in_events(events)`
# Ok(())
# }
```

[`examples/clap_realtime_host.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/clap_realtime_host.rs)
runs this beside a real audio thread.

## Audio buffer

`clap_audio_buffer` (audio-buffer.h): one audio port's data for one block, as `tutti-buffers` planar views.

A port's buffer is planar: its channels are one plane each, back to back in one slice, built with
[`Planes::new`](tutti_buffers::Planes::new) (input) or [`PlanesMut::new`](tutti_buffers::PlanesMut::new)
(output) over the slice and a [`ChannelCount`](tutti_buffers::ChannelCount). [`AudioBuffer`] is an input
(shared) buffer, [`AudioBufferMut`] an output buffer and [`AudioInput`] the input port of a block: its own
buffer, or [`InPlace`](AudioInput::InPlace) when it shares the buffer of the output its `in_place_pair`
names. Each carries the I/O `latency` and the [`ConstantMask`] of channels that hold one value for the
block; after `process` the mask of an output is what the plugin set.

```
use tutti_clap::{AudioBuffer, AudioBufferMut, AudioInput, ConstantMask};
use tutti_clap::tutti_buffers::{ChannelCount, Planes, PlanesMut};

let left_then_right = [0.0f32; 2 * 64];
let input = AudioInput::Buffer(
    AudioBuffer::from(Planes::new(&left_then_right, ChannelCount::STEREO)?)
        .with_constant_mask(ConstantMask::first_n(2)), // both channels are silence: say so
);
let mut data = [0.0f32; 2 * 64];
let output = AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?);
# let _ = (input, output);
# Ok::<(), tutti_clap::tutti_buffers::BufferError>(())
```

## Search

Where CLAP plugins live (`entry.h:12-32`): the file extension and the folders a host searches.

[`search_paths`] is a pure function of a [`SearchEnv`], the values a host would read from the process: the
OS, the home and application-data folders and `CLAP_PATH`. A test builds the environment of any OS on any
host, and an app that wants the real one calls [`SearchEnv::from_process`].

### Order

CLAP names the folders but ranks none of them. The list is in this reading, and each entry's
[`index`](SearchPath::index) is its **0-based position in the returned list** (so it counts the folders
that were left out as missing nothing: the list is compact):

1. every directory of `CLAP_PATH` ([`Origin::Env`]): the app's own setting beats a default;
2. the user's folder ([`Origin::User`]);
3. the machine's folder ([`Origin::Global`]).

### `CLAP_PATH`

`entry.h:26-29` asks a host to query it as "a list of directories formatted in the same manner as the host
OS binary search path": entries are separated by `:` on Linux and macOS and by `;` on Windows. The
separator follows [`SearchEnv::os`], not the host the code runs on. The spec is silent on an empty or a
relative entry; both are dropped (an empty entry would stand for the current directory, and a relative one
for a directory that changes with it). A repeated entry is kept: the list is the environment's, and
whoever walks it knows which folders it has seen.

### Paths of an OS

A path is built with the separator of [`SearchEnv::os`] (`/` for Linux and macOS, `\` for Windows), not of
the host the code runs on, so the table of an OS is the same on every host.

### Examples

```
use std::path::{Path, PathBuf};
use tutti_clap::{Origin, Os, SearchEnv, search_paths};

let mut env = SearchEnv::default();
env.os = Os::Linux;
env.home = Some(PathBuf::from("/home/ada"));
env.clap_path = Some("/opt/clap:relative".into());

let paths = search_paths(&env);
let found: Vec<_> = paths.iter().map(|p| (p.group, p.path.to_str().unwrap())).collect();
assert_eq!(
    found,
    [
        (Origin::Env, "/opt/clap"),
        (Origin::User, "/home/ada/.clap"),
        (Origin::Global, "/usr/lib/clap"),
    ]
);
```

## Plugin features

The 39 plugin feature strings (plugin-features.h), to compare with [`Descriptor::features`].

A plugin lists feature strings in its descriptor so a host can file it, filter it and decide how to use it.
The constants are CLAP's own spellings, in three groups of the header:

- the plugin's type: [`PLUGIN_FEATURE_INSTRUMENT`], [`PLUGIN_FEATURE_AUDIO_EFFECT`], [`PLUGIN_FEATURE_NOTE_EFFECT`], [`PLUGIN_FEATURE_NOTE_DETECTOR`] and [`PLUGIN_FEATURE_ANALYZER`];
- sub-categories, from [`PLUGIN_FEATURE_SYNTHESIZER`] to [`PLUGIN_FEATURE_MASTERING`]: what kind of instrument or effect it is;
- audio capabilities: [`PLUGIN_FEATURE_MONO`], [`PLUGIN_FEATURE_STEREO`], [`PLUGIN_FEATURE_SURROUND`] and [`PLUGIN_FEATURE_AMBISONIC`].

A descriptor holds the strings as the plugin wrote them, in its order. A plugin may list any of them and may
list strings of its own, so a host matches the ones it knows and ignores the rest; the strings compare
exactly, in lowercase. The strings are also what a preset's
[`add_feature`](MetadataReceiver::add_feature) takes.

### Examples

Match the type of a descriptor's plugin:

```
use tutti_clap::{PLUGIN_FEATURE_AUDIO_EFFECT, PLUGIN_FEATURE_INSTRUMENT, PLUGIN_FEATURE_STEREO};

fn has(features: &[String], wanted: &str) -> bool {
    features.iter().any(|f| f == wanted)
}

let features = ["instrument".to_string(), "synthesizer".to_string(), "stereo".to_string()];
assert!(has(&features, PLUGIN_FEATURE_INSTRUMENT));
assert!(has(&features, PLUGIN_FEATURE_STEREO));
assert!(!has(&features, PLUGIN_FEATURE_AUDIO_EFFECT));
```

## Ids

`clap_id` (id.h): an identifier, where `CLAP_INVALID_ID` is "none".

CLAP names ports, parameters, configurations and pages by a `u32` and keeps `u32::MAX`
(`CLAP_INVALID_ID`) for "no id". [`Id`] is a `u32` that cannot be that value, so a field that may be "none"
is an `Option<Id>` and a plain `Id` is always a real one. A parameter's id is its own type in
[`tutti_param::ParamId`], not an [`Id`].

### Examples

```
use tutti_clap::Id;

let port = Id::new(3).unwrap();
assert_eq!(port.get(), 3);
assert_eq!(port.to_string(), "3");
assert_eq!(Id::new(u32::MAX), None);
```

## Version

`clap_version` (version.h): the CLAP version a library or a host implements.

A library, a plugin descriptor and a host each carry the CLAP version they were built against.
[`Version::CURRENT`] is the one this crate implements; [`Entry::clap_version`]
and [`Descriptor::clap_version`] give a library's and a
plugin's. [`is_compatible`](Version::is_compatible) is the rule CLAP gives a host for using them, and the
binding applies it when a library is opened and a descriptor read: a failure is an
[`ErrorKind::Incompatible`] error, whose
[`plugin_version`](Error::plugin_version) is the version that failed.

### Examples

```
use tutti_clap::Version;

let library = Version::new(1, 1, 0);
assert!(library.is_compatible());
assert!(library < Version::CURRENT);
```

## Universal plugin id

`clap_universal_plugin_id` (universal-plugin-id.h): a plugin's ABI and identifier.

A [`UniversalPluginId`] names a plugin in any format: the ABI says which (`clap`, `vst3`, `vst2`, `au`) and
the id is that format's own. Preset discovery uses it for the plugins a preset works with
([`add_plugin_id`](MetadataReceiver::add_plugin_id)): a library may
describe a preset that loads in its VST3 build as well as in its CLAP build. The binding passes both
strings as the plugin wrote them and does not check the id against its ABI's format.

### Examples

```
use tutti_clap::UniversalPluginId;

let id = UniversalPluginId { abi: "au".into(), id: "aumu:Demo:Acme".into() };
assert_eq!(id.abi, "au");
```

## Timestamp

`clap_timestamp` (timestamp.h): seconds since the Unix epoch, where 0 is "unknown".

A [`Timestamp`] is how the preset-discovery factory dates a preset or a sound pack. It is a count of
whole seconds, so it is exact and cheap to store, and [`to_system_time`](Timestamp::to_system_time) turns
it into a [`SystemTime`](std::time::SystemTime) for display. CLAP uses `0` for "unknown", so [`Timestamp::UNKNOWN`] and
[`is_known`](Timestamp::is_known) keep that out of the arithmetic.

### Examples

```
use tutti_clap::Timestamp;

assert_eq!(Timestamp::UNKNOWN.to_string(), "unknown");
assert_eq!(Timestamp::new(1_700_000_000).to_string(), "1700000000");
```

## Fixed point

`clap_beattime` and `clap_sectime` (fixedpoint.h): positions as 31-bit fixed point.

CLAP keeps a position of the transport in an `i64` that counts `1 / 2^31` of a beat ([`BeatTime`]) or of a
second ([`SecTime`]), so the position is exact and compares without rounding. The binding keeps the raw
count ([`raw`](BeatTime::raw), [`from_raw`](BeatTime::from_raw)) and converts to and from the
[`tutti_units`] floats with [`TryRoundFrom`](tutti_units::TryRoundFrom) (a float to fixed point, which can fail) and [`RoundFrom`](tutti_units::RoundFrom)
(fixed point to a float, which cannot). Converting to fixed point rounds to the nearest unit; converting
back may round as `f64` does.

### Errors

A float that is NaN, infinite or too large for an `i64` count is refused with [`OutOfFixedRange`].

### Examples

```
use tutti_clap::{BEATTIME_FACTOR, BeatTime};
use tutti_units::{Beat, RoundFrom, TryRoundFrom};

let time = BeatTime::try_round_from(Beat::new(0.5)).unwrap();
assert_eq!(time.raw(), BEATTIME_FACTOR / 2);
assert_eq!(Beat::round_from(time), Beat::new(0.5));
assert!(BeatTime::try_round_from(Beat::new(f64::MAX)).is_err());
```

## String sizes

The sizes of CLAP's fixed string fields (string-sizes.h).

Some CLAP structs carry a name or a path in a fixed array that the plugin or the host fills and the other
side reads (a port's name, a note name). The array always holds the terminating NUL, so a
text of at most `size - 1` bytes fits. The binding reads such a field bounded by its size and refuses a
text that does not fit rather than cutting it.

### Examples

```
use tutti_clap::{CLAP_NAME_SIZE, CLAP_PATH_SIZE};

assert_eq!(CLAP_NAME_SIZE, 256);
assert_eq!(CLAP_PATH_SIZE, 1024);
```

## Color

`color.h`: CLAP's colour is an [`rgb::RGBA8`], converted field by field.

`clap_color` holds `alpha`, `red`, `green` and `blue` bytes. The binding uses [`rgb::RGBA8`] wherever CLAP
has a colour (a track's colour), so an app handles one colour type. Alpha `0` is fully
transparent. [`COLOR_TRANSPARENT`] is `CLAP_COLOR_TRANSPARENT`, the colour CLAP uses for "no colour".

### Examples

```
use tutti_clap::COLOR_TRANSPARENT;
use tutti_clap::rgb::RGBA8;

let orange = RGBA8 { r: 255, g: 128, b: 0, a: 255 };
assert_ne!(orange, COLOR_TRANSPARENT);
assert_eq!(COLOR_TRANSPARENT.a, 0);
```

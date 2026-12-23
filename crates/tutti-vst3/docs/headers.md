# Reference: the headers

Each VST 3 header the crate binds has one section below, in the order a host meets them. Every item is named from the crate root.

## Module

Loading a VST 3 module: the SDK's `public.sdk/source/vst/hosting/module*.{cpp,h}`.

A module is a `.vst3` bundle directory or a plain library file. It holds the plugin factory, which lists the
classes the module can create and makes them.

### Using it

1. [`Module::open`] loads the library, runs the platform's entry hook once and takes the plugin factory. The
   entry hook is `ModuleEntry` on Linux, `bundleEntry` on macOS (both mandatory) and `InitDll` on Windows
   (optional). A path that is a directory is a bundle: the binary inside it is loaded
   ([`module_binary`]).
2. [`Module::factory`] reads the module's [`Factory`]: its classes and the plugins it creates. Any number of
   `Factory` values may borrow one module.
3. A [`Plugin`] made from the factory holds a clone of the module, so the library stays
   loaded until the last plugin is dropped, even when the app drops its own `Module` first. The exit hook
   runs once, when the last holder drops.

A second `open` of a library that is loaded shares the first one's library and factory: the entry hook does
not run again. The library is the same when the files are: two paths to one bundle, a bundle and its binary,
or two hard links of one file are one load.

Finding bundles is the app's. The binding names the folders a host searches
([`search_paths`]) and where a bundle's binary lives
([`module_binary`]), and reads no folder (on macOS `module_binary` reads the bundle's `Info.plist`).
A bundle's `moduleinfo.json` ([`module_info_path`]) lists its classes without loading it (the opt-in
`moduleinfo` feature parses it).

### Where the library is named from

The binary's name is derived from the path as it was given, as the SDK derives it: the stem of the bundle's
path (`Contents/<arch>-linux/<stem>.so`, `Contents/<arch>-win/<stem>.vst3`). A bundle that is a symlink to a
versioned bundle (`Foo.vst3 -> Foo-1.2.vst3`) holds `Foo.so`, not `Foo-1.2.so`. Only the identity of the
load is the canonical file ([`Module::path`]).

### Threads

A `Module` is `Send + Sync`: it is a holder count and a path. The entry hook runs in `open`, which takes a
[`MainThreadMarker`](tutti_rt_main_thread::MainThreadMarker). The SDK states no thread for the exit hook, so the binding runs it on the main thread:
when the last holder drops on any other thread the library stays loaded, parked on a list, until the next
main-thread call that holds a marker ([`Module::open`], [`Module::factory`], [`Module::raw_factory`], or
creating, closing or dropping a plugin on the main thread) finishes it. A module opened again meanwhile never
has its entry hook run before the exit hook of the load it replaces.

### Objects lent to a plugin

An object the binding lends to a plugin (a state stream, a message, the lists of a block, a context menu) is
never freed while the module lives: a plugin may keep a pointer to it, with or without a reference count, and
the count cannot say which. At the end of its life the object is parked, inert, in a list the module holds
for its plugin; it is freed after the exit hook has run and the library is unloaded, when no plugin code is
left to reach it.

### Errors

Every error of this module has "open the module": [`ErrorKind::Io`] when the library cannot be found or
loaded, [`ErrorKind::Incompatible`] when it is not a VST 3 module, [`ErrorKind::Refused`] when its entry hook
answers `false`, [`ErrorKind::Malformed`] when `GetPluginFactory` answers null. The list is at
[`Module::open`].

### Trust

Loading a library runs its initializers, and a plugin is native code that can do anything the process
can: the app decides which libraries to open.

### Examples

List a bundle's classes:

```no_run
use tutti_vst3::Module;
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;

let main = MainThreadMarker::new().expect("on the main thread");
let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
for class in module.factory(main).class_infos()? {
    println!("{}", class?.name);
}
# Ok::<(), tutti_vst3::Error>(())
```

## Search

Where VST 3 plugins live: the bundle extension and the folders a host searches (the portal's "Plugin
Locations").

[`search_paths`] is a pure function of a [`SearchEnv`], the values a host would read from the process: the
OS, the home and application-data folders and the host's own folder. A test builds the environment of any
OS on any host, and an app that wants the real one calls [`SearchEnv::from_process`].

### Using it

1. Build a [`SearchEnv`]: [`SearchEnv::from_process`] reads this process's, and the `with_*` setters name any OS's.
2. [`search_paths`] gives the [`SearchPath`] folders in the order the host scans them. It reads no folder.
3. The app walks each folder, recursively, for entries that end in [`BUNDLE_EXTENSION`] and opens a bundle with
   [`Module::open`] (the binary inside it is
   [`bundle::module_binary`](crate::module_binary)). The first plugin found for a class id
   wins (the portal's rule), so a later folder's copy of it is not used.

### Order and numbers

The list is the portal's: its folders in the order it numbers them, which is the order a host scans them
("The host should scan, at first, higher level of priority. First found plug-in (for a given Processor UID)
has to be used."). Each folder has a [`Level`], and its [`index`](SearchPath::index) is **the portal's
number for it**: 1-based and counted over the whole list of its OS, not restarting at each level (Linux's
global folders are 2 to 5), so a folder left out for an unset
variable leaves a gap and the others keep their numbers:

| # | macOS | Windows | Linux |
|---|---|---|---|
| 1 | User `~/Library/Audio/Plug-ins/VST3` | User `%LOCALAPPDATA%/Programs/Common/VST3` | User `~/.vst3` |
| 2 | Global `/Library/Audio/Plug-ins/VST3` | Global `%COMMONPROGRAMFILES%/VST3` | Global `/usr/lib64/vst3` |
| 3 | Global `/Network/Library/Audio/Plug-ins/VST3` | Application `$APPFOLDER/VST3` | Global `/usr/lib/vst3` |
| 4 | Application `$APPFOLDER/Contents/VST3` | | Global `/usr/local/lib64/vst3` |
| 5 | | | Global `/usr/local/lib/vst3` |
| 6 | | | Application `$APPFOLDER/vst3` |

The binding follows the portal, not the SDK's sample host, which scans fewer folders on Linux
(`module_linux.cpp:263-293`). The Windows `Program Files (x86)` folder, for 32-bit plugins, is left out:
the binding loads none. No environment variable defines a VST 3 folder, so none is read.

A path is built with the separator of [`SearchEnv::os`] (`/` for Linux and macOS, `\` for Windows), not of
the host the code runs on, so the table of an OS is the same on every host.

### Examples

```
use std::path::PathBuf;
use tutti_vst3::{Level, Os, SearchEnv, search_paths};

let mut env = SearchEnv::default();
env.os = Os::Linux;
env.home = Some(PathBuf::from("/home/ada"));

// Five folders: `$APPFOLDER` is unset, so the sixth is left out.
let paths = search_paths(&env);
assert_eq!(paths.len(), 5);
assert_eq!((paths[0].group, paths[0].index), (Level::User, 1));
assert_eq!((paths[4].group, paths[4].index), (Level::Global, 5));
```

## Factory

`ipluginbase.h`: the plugin factory: what a module can create.

One module holds one factory. It describes itself ([`Factory::info`]), lists its classes with a [`ClassInfo`]
each ([`Factory::class_infos`]) and creates the plugin of a class ([`Factory::create_plugin`]).

### Using it

1. [`Module::factory`] gives the [`Factory`] of a loaded module. It borrows the module and is read on the main
   thread.
2. [`class_infos`](Factory::class_infos) walks the classes in the factory's order. The count is read once;
   each item asks the best of `IPluginFactory3`, `2` and `1` the factory has (the item's [`source`](ClassInfo::source)
   says which answered), and falls back to the next older one for a class the newer call does not answer
   `kResultOk` for. An item the factory refuses or finds malformed is that item's `Err`, and the walk goes on
   with the next class.
3. A [`ClassInfo`] says what a class is; classifying it (an instrument, an effect) is the app's:
   [`ClassInfo::sub_categories`] splits the `'|'`-separated field, and [`plug_type`](crate::plug_type) names the strings the
   headers define. A [`Category::AudioEffect`] class is a component; the others are its controller and
   compatibility classes.
4. [`create_plugin`](Factory::create_plugin) makes the plugin of a component class for a
   [`Host`]. A class read from a bundle's `moduleinfo.json` has [`InfoSource::ModuleInfo`] and
   needs no module at all.

### Errors

Reading a class list fails with "read a class", the factory's own description with
"read the factory's information" and creating a plugin with "create the plugin". The plugin side that breaks
the header is [`ErrorKind::Malformed`] (a negative count, text that is not text), a call it declines is
[`ErrorKind::Refused`], and a class it cannot make is [`ErrorKind::NotFound`] or [`ErrorKind::Unsupported`].
Each call lists its own.

### Examples

List the classes, and keep what failed to read in the list:

```no_run
use tutti_vst3::Category;
use tutti_vst3::Module;
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;

let main = MainThreadMarker::new().expect("on the main thread");
let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
let factory = module.factory(main);
println!("by {}", factory.info()?.vendor);
for class in factory.class_infos()? {
    match class {
        Ok(class) if class.category == Category::AudioEffect => {
            println!("{} ({})", class.name, class.sub_categories_text());
        }
        Ok(_) => {}
        // One bad class is one `Err`; the next class is read.
        Err(error) => eprintln!("a class was skipped: {error}"),
    }
}
# Ok::<(), tutti_vst3::Error>(())
```

## Compatibility

`iplugincompatibility.h`: `IPluginCompatibility`, the JSON that says which older plugin classes a class
replaces.

A module's `moduleinfo.json` carries the same information, and a host that finds one ignores this class
(the header says so); applying it is the app's. [`PluginCompatibility::json`] writes the class's JSON
into a stream; the binding does not parse it.

### Using it

1. Find a class whose [`Category`] is [`Category::PluginCompatibility`] among
   [`Factory::class_infos`].
2. [`PluginCompatibility::new`] creates it from the factory, on the main thread.
3. [`json`](PluginCompatibility::json) writes the JSON into any `Write + Seek` (a `Cursor<Vec<u8>>`). The
   plugin writes through the stream during the call only; the call returns when it has written all of it,
   and may be repeated.

### Examples

```no_run
use std::io::Cursor;
use tutti_vst3::PluginCompatibility;
use tutti_vst3::Category;
use tutti_vst3::Module;
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;

let main = MainThreadMarker::new().expect("on the main thread");
let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
let factory = module.factory(main);
for class in factory.class_infos()? {
    let class = class?;
    if class.category == Category::PluginCompatibility {
        let mut compat = PluginCompatibility::new(&factory, &class.id, main)?;
        let mut json = Cursor::new(Vec::new());
        compat.json(&mut json)?;
        println!("{}", String::from_utf8_lossy(json.get_ref()));
    }
}
# Ok::<(), tutti_vst3::Error>(())
```

## Host

`ivsthostapplication.h`, `ivstpluginterfacesupport.h` and the handler half of `ivsteditcontroller.h`: what
the host is to a plugin, and what the plugin asked of it.

A plugin reaches the host through objects the binding implements. Three mechanisms:

1. **Recorded.** What the plugin said is kept for the app to read between blocks: levels in
   [`Notices`] ([`take_notices`](Plugin::take_notices)), ordered commands as [`HostEvent`]s
   ([`host_events`](Plugin::host_events)), the latest value of each edited parameter
   in [`Plugin::take_edits`].
2. **Answered by the binding**: `IHostApplication` (the host's name and `createInstance` of messages and
   attribute lists), `IPlugInterfaceSupport` and `IComponentHandlerSystemTime`.
3. **Host traits** where the plugin needs the app's answer during its call (a view's `IPlugFrame`).

A callback runs on the thread the plugin chose. A call that must be on the main thread and is not is
refused, not acted on, and counted in [`Counts::wrong_thread_calls`]; a call that
arrives while the app holds the state it needs is counted in
[`Counts::busy_calls`]; a command the queue could not
take is counted in [`Counts::host_events_lost`].

```no_run
# use tutti_vst3::{Host, HostExtensions};
# fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
let host = Host::new(main, "my host")?
    .with_command_capacity(64)
    .with_extensions(HostExtensions::COMPONENT_HANDLER_2 | HostExtensions::UNIT_HANDLER);
# let _ = host;
# Ok(()) }
```

## Plugin

`ivstcomponent.h` and the lifecycle half of `ivstaudioprocessor.h`: the plugin, its states and the audio
thread.

A [`Plugin<S>`] owns the component and, when separate, the edit controller. `S` is the state:

```text
create_plugin ─► Plugin<Inactive> ──setup_processing──► Plugin<SetUp> ──activate──► (Plugin<Active>, Processor)
                       (terminate only)             ▲  │ setup_processing             │
                                                    │  ▼                              │ deactivate(self)
                                                    └── Plugin<SetUp> ◄───────────────┘
```

`Inactive` is the state after creation: initialized and connected. `SetUp` is Setup Done (after
`setupProcessing`); `Active` is Activated. Processing is the plugin's own flag, not a state of
[`Plugin`]: [`AudioThread::start_processing`] turns it on and gives the [`Processing`] handle, the only
way to process or flush a block, and it stays on until [`AudioThread::stop_processing`] or deactivation. Each call is where its header annotation puts it; where the binding
allows more, the method's doc says so.

[`activate`](Plugin::activate) splits the plugin into the `Plugin<Active>` (main thread) and a
[`Processor`] (any thread, `Send`). The audio thread takes the role with [`Processor::enter`] for one block;
a thread that is both (an offline bounce) takes it with [`Plugin::enter_on_main_thread`], which gives the
[`AudioThread`] and the plugin back together, as `split_at_mut` gives two halves: the plugin stays borrowed
while the [`AudioThread`] is used, and the main-thread calls go through the `&mut Plugin` that came with it.
[`deactivate`](Plugin::deactivate) takes the role itself, so no block is running when `setActive(false)` is
called.

The crate documentation has the whole lifecycle with a runnable example, the threading model and the poll
loop; this module's items are the types and calls it names.

### Examples

The states in types: each call consumes the plugin and gives it back in the next state.

```no_run
use tutti_vst3::BlockCapacity;
use tutti_vst3::{Inactive, Plugin, Processor};
use tutti_vst3::ProcessSetup;

fn start(plugin: Plugin<Inactive>, setup: ProcessSetup) -> Result<Processor, tutti_vst3::Error> {
    let mut plugin = plugin.setup_processing::<f32>(setup)?;
    plugin.activate_default_buses()?;
    let (_plugin, processor) =
        plugin.activate(BlockCapacity::default(), BlockCapacity::default())?;
    Ok(processor) // a real host keeps `_plugin` (it is `!Send`) and moves the `Processor` away
}
# let _ = start;
```

### Panics

Dropping a `Plugin` never panics for its own thread's role: a thread that is both the plugin's main thread
and its audio thread takes the role with [`Plugin::enter_on_main_thread`], whose [`AudioThread`] keeps the plugin
borrowed, so the borrow keeps the plugin from being dropped or moved by name. A plugin swapped out of the
returned `&mut Plugin` (`mem::replace`, `mem::swap`) and dropped while the role is held is torn down when
the role ends: the [`AudioThread`]'s drop, on that thread, stops processing if it was started, deactivates
and destroys it in the usual order. An `AudioThread` forgotten with `mem::forget` never ends, so the plugin
it was waiting to tear down is leaked (destroying the instance under a held role would be a use after
free), silently: [`close`](Plugin::close) is the call that reports a held role. Dropping a `Plugin`
from inside one of its own host callbacks still leaks and panics.

```compile_fail,E0505
use tutti_vst3::{Active, Plugin, Processor};

fn drop_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    drop(plugin); // error[E0505]: the `AudioThread` keeps the plugin borrowed
    drop(audio);
}
```

Letting go of the returned `&mut Plugin` early does not free the plugin:

```compile_fail,E0505
use tutti_vst3::{Active, Plugin, Processor};

fn drop_after_the_half_is_dropped(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    let _ = half;
    drop(plugin); // error[E0505]: the `AudioThread` still lives
    drop(audio);
}
```

```compile_fail,E0505
use tutti_vst3::{Active, Plugin, Processor};

fn close_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    let _ = plugin.close(); // error[E0505]
    drop(audio);
}
```

```compile_fail,E0505
use tutti_vst3::{Active, Plugin, Processor};

fn move_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    let moved = plugin; // error[E0505]
    drop(audio);
    drop(moved);
}
```

### Threads

`Plugin<S>` is `!Send`: every controller and component call is `[UI-thread]`, and `!Send` keeps `terminate`
on the creating thread.

## Buses

`ivstcomponent.h`: the buses a component has, and how their channels are arranged.

A component has audio and event buses, input and output.

### Using it

1. [`Plugin::buses`] lists the buses of one media type and direction: one
   iterator, the count taken once. A bus the plugin cannot describe is that item's `Err` and the walk goes on
   with the next bus. [`bus_info`](Plugin::bus_info) looks one up by its index, which is its
   identity: `activateBus` and the order of a block's buffers name it.
2. Every bus starts inactive. [`activate_bus`](Plugin::activate_bus) activates one;
   [`activate_default_buses`](Plugin::activate_default_buses) activates those the plugin flags
   [`BusFlags::DEFAULT_ACTIVE`].
3. [`activate`](Plugin::activate) reads the buses once into a [`BusLayout`]. From then on a
   block carries one audio buffer for each *active* audio input and output bus, in bus order, and none for an
   inactive one: the binding hands the plugin a silent buffer of its own for it (an input flagged silent).
   A block whose buffers are not one per active bus is refused with
   [`ErrorKind::InvalidInput`].

### Arrangements

[`set_bus_arrangements`](Plugin::set_bus_arrangements) offers the plugin a
[`SpeakerMask`] per audio bus, one for each input and output bus the plugin has. The answer is
[`ProposalReply::Accepted`] (the plugin now has the proposal) or [`ProposalReply::Adapted`] (the plugin kept or
chose other arrangements: read them back with
[`bus_arrangement`](Plugin::bus_arrangement), and propose again or accept them).

[`propose_arrangements`](Plugin::propose_arrangements) changes only the buses it names and offers every other
bus the arrangement it has. [`BusInfo`] carries an audio bus's arrangement, and a
[`SpeakerMask`] converts to and from a [`ChannelMap`](tutti_buffers::ChannelMap), which names the speaker each
channel feeds.

The binding does with these what the SDK's hosting code does, and nothing more (paths are under
`public.sdk/source/vst`):

- A bus's buffers have `BusInfo::channelCount` channels (`hosting/processdata.cpp`,
  `HostProcessData::createBuffers`), which asks for no arrangement. `ivstaudioprocessor.h` says `getBusInfo` and
  `getBusArrangement` "should be always return the same information", and the validator fails a plugin whose counts
  differ (`testsuite/bus/checkaudiobusarrangement.cpp`), but the host side does not compare them: the arrangement is
  reported as read.
- A plugin that declines `getBusArrangement` still has its buses used, without one (`auwrapper/auwrapper.mm`,
  `AUWrapper::Initialize`).
- The unnamed buses of a proposal are offered their current arrangements
  (`testsuite/bus/sidechainarrangement.cpp`); the header: "The host should always deliver the same number of input
  and output busses than the plug-in needs". No arrangement is substituted, so a bus of no channels is offered the
  empty one, which the wrappers also send (`auwrapper/auwrapper.mm`, `numChannelsToSpeakerArrangement`). The SDK
  does not say what to send for a bus whose arrangement cannot be read, so such a proposal is an error.

### Examples

Activate the buses the plugin flags active by default, then list the audio inputs:

```no_run
# use tutti_vst3::{Plugin, SetUp};
use tutti_vst3::{Direction, MediaType};
# fn demo(mut plugin: Plugin<SetUp>) -> Result<(), tutti_vst3::Error> {
plugin.activate_default_buses()?;
for (index, bus) in plugin.buses(MediaType::Audio, Direction::Input)?.enumerate() {
    // A bus the plugin could not describe is this item's `Err`; the next one is read.
    match bus {
        Ok(bus) => println!("input {index}: {} ({} channels)", bus.name, bus.channels.count()),
        Err(error) => eprintln!("input {index}: {error}"),
    }
}
# Ok(()) }
```

Propose stereo and read back what the plugin kept:

```no_run
# use tutti_vst3::{Inactive, Plugin};
# use tutti_vst3::{ProposalReply, Direction};
# use tutti_vst3::SpeakerMask;
# fn demo(mut plugin: Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
let stereo = [SpeakerMask::STEREO];
match plugin.set_bus_arrangements(&stereo, &stereo)? {
    ProposalReply::Accepted => {}
    ProposalReply::Adapted => {
        // The plugin kept its own: read it back.
        let _ = plugin.bus_arrangement(Direction::Output, 0)?;
    }
    _ => {}
}
# Ok(()) }
```

## Process

`IAudioProcessor::process` (`ivstaudioprocessor.h`): one block of audio, events and parameter changes.

A block is a [`Process`] value: the frame count, the audio buffers of each bus, the input events and
parameter changes, a place for what the plugin writes and the transport.
[`Processing::process`] checks it against what the plugin declared,
calls the plugin and returns `()`: VST3's `process` answers `kResultOk` or an error.

- **Frames** are within `0..=max_block`; `0` is the flush form. Every buffer holds exactly `frames`.
- **Buses**: a block carries one buffer for each *active* audio bus, in `getBusInfo` order: input slot `i` is
  the `i`-th active input bus (see [`BusLayout`]), and each buffer has the bus's channel
  count. An inactive bus gets no buffer from the app: the binding gives it a silent one of its own. A count
  that differs from the active buses is [`ErrorKind::InvalidInput`] and the
  plugin is not called.
- **Input events** are [`Events`](tutti_events::Events) over a slice of
  [`Timed<Event>`](tutti_events::Timed): sorted by offset and by project position, each offset inside the
  block, at most the activation's [`EventCapacity`].
- **Input parameter changes** are one [`ParamQueue`] per parameter id, points sorted by offset, values in
  `0..=1`, offsets inside the block.
- **Output** goes to an [`OutEvents`] and an [`OutChanges`] built before the stream starts; `process`
  empties them when it starts, so read them between blocks.
- **Prefetch** is per block ([`Process::prefetch`]); a setup configured [`ProcessMode::Offline`] always
  sends offline blocks.

### Errors

[`process`](Processing::process) refuses a block that does not match what the plugin
declared before it calls the plugin, with [`ErrorKind::InvalidInput`] and
a reason that starts with "process a block"; the plugin's own
refusal is [`ErrorKind::Refused`]. The error is the report: no counter repeats it.

### Examples

A block of 64 frames through a stereo effect with one parameter change, the buffers built from the layout:

```no_run
use tutti_vst3::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_vst3::{ParamPoint, ParamQueue};
use tutti_vst3::AudioThread;
use tutti_vst3::Process;
use tutti_vst3::tutti_buffers::{ChannelCount, Planes, PlanesMut};
use tutti_vst3::tutti_units::{Normalized, Samples};
use tutti_vst3::tutti_param::ParamId;

fn block(audio: &mut AudioThread<'_>, input: &[f32], output: &mut [f32]) -> Result<(), Box<dyn std::error::Error>> {
    let inputs = [AudioInput::Buffer(AudioBuffer::from(Planes::new(input, ChannelCount::STEREO)?))];
    let mut outputs = [AudioBufferMut::from(PlanesMut::new(output, ChannelCount::STEREO)?)];
    // A point at offset 0 sets the parameter for the whole block.
    let points = [ParamPoint::new(0, Normalized::new(0.5).expect("in range"))];
    let changes = [ParamQueue::new(ParamId::new(7), &points)];
    audio.start_processing()?.process(
        Process::<f32>::new(Samples::new(64))
            .audio_inputs(&inputs)
            .audio_outputs(&mut outputs)
            .in_changes(&changes),
    )?;
    Ok(())
}
# let _ = block;
```

The block value alone:

```
use tutti_vst3::Process;
use tutti_vst3::tutti_units::Samples;

let block = Process::<f32>::new(Samples::new(64));
assert!(format!("{block:?}").contains("frames"));
```

## Audio buffer

`AudioBusBuffers` (`ivstaudioprocessor.h`): one audio bus's data for one block, as `tutti-buffers` planar
views.

A bus's buffer is planar: its channels are one plane each, back to back in one slice, built with
[`Planes::new`](tutti_buffers::Planes::new) (input) or [`PlanesMut::new`](tutti_buffers::PlanesMut::new)
(output) over the slice and a [`ChannelCount`](tutti_buffers::ChannelCount). [`AudioBuffer`] is an input
(shared) buffer, [`AudioBufferMut`] an output buffer and [`AudioInput`] the input bus of a block: its own
buffer, or [`InPlace`](AudioInput::InPlace) when it shares the buffer of the output bus of the same
index. Each carries the [`SilenceFlags`]: bit `c` set says channel `c` holds only zeros. After `process`
the flags of an output are what the plugin left.

### Using it

A block takes one input and one output buffer for each *active* audio bus, in bus order
([`BusLayout`]); an inactive bus has none, and the plugin is given a silent buffer of
the binding's own for it. Each buffer has the bus's channel count and the block's frame count. A block
whose buffers differ is refused with [`ErrorKind::InvalidInput`] before the
plugin is called.

An output's [`silence`](AudioBufferMut::silence) is not sent to the plugin (it sees no channel flagged); the
flags the plugin leaves are written back into it after `process`. An input's flags are sent as given.

### Examples

A stereo block's input flagged silent, and its output:

```
use tutti_vst3::{AudioBuffer, AudioBufferMut, AudioInput, SilenceFlags};
use tutti_vst3::tutti_buffers::{ChannelCount, Planes, PlanesMut};

let left_then_right = [0.0f32; 2 * 64];
let input = AudioInput::Buffer(
    AudioBuffer::from(Planes::new(&left_then_right, ChannelCount::STEREO)?)
        .with_silence(SilenceFlags::first(2)), // both channels are silence: say so
);
let mut data = [0.0f32; 2 * 64];
let output = AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?);
# let _ = (input, output);
# Ok::<(), tutti_vst3::tutti_buffers::BufferError>(())
```

## Events

`ivstevents.h`, `ivstnoteexpression.h` (event half) and `ivstprocesscontext.h`: the events of a block and
the transport.

An [`Event`] is the event's bus, its position in the project, its flags and an [`EventBody`]. Input events
are a borrowed, sorted [`Events`](tutti_events::Events) view; the binding copies them, with every payload
they point to, into the plugin-facing list during the call. Output events come back through
[`OutEvents`], each with its offset.

Note pitches are MIDI note numbers (`0..=127`), passed to the plugin as they are. VST3 names note 69 A3 where
MIDI names it A4: the number is the same, only the name differs. A note id of `-1` is none; ids in
`-10000..=-1000` are the plugin's own and an input event may not carry one.

### Using it

A block's input events are [`Events`](tutti_events::Events) over [`Timed<Event>`](tutti_events::Timed): each
event's offset is its frame in the block, and the [`Event`] says the bus, the project position and flags.
`process` refuses the block with [`ErrorKind::InvalidInput`], before the
plugin is called, when

- the list was made for another block length, or has more events than [`EventCapacity::count`], or its
  payloads (system exclusive data, chord and scale names, text) do not fit [`EventCapacity::raw_bytes`];
- an event names a bus the plugin does not have, or (a note event) a channel past its bus's channel count;
- a note's length is over `i32::MAX` samples, or an input event carries a note id in the plugin's range.

A velocity, a pressure and a tuning are checked value types ([`Velocity`](tutti_units::Velocity), [`Normalized`](tutti_units::Normalized), [`Tuning`]): a
wrong value is refused where it is built, not at `process`. A project position is a `tutti_units::Beat`
(a quarter note, VST3's `TQuarterNotes`), which takes any number: a position that is not finite is refused at
`process` (`InvalidInput`), and one a plugin sends is dropped.

The plugin's output events come back as [`Timed<Event>`](tutti_events::Timed)s of the app's [`OutEvents`], in offset
order; a
plugin event that breaks these rules is refused to the plugin and counted
([`ProcessorCounts::events_lost`]).

The transport of a block is a [`Transport`]: a field that is `None` is not valid, and the plugin is told so.

```
use tutti_vst3::{Event, EventBody, NoteOn, BusChannel};
use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;
use tutti_units::Velocity;

let velocity = Velocity::new(0.8).unwrap();
let on = NoteOn::new(BusChannel::new(0), NoteNumber::new(60).unwrap(), velocity);
let event = Event::new(EventBody::NoteOn(on));
assert_eq!(event.bus, 0);
```

## Parameter changes

`ivstparameterchanges.h`: the parameter values that change during a block.

A [`ParamQueue`] is one parameter's changes in a block: points sorted by offset, one queue per id. The
points are VST 3's: a point at offset 0 may be left out, a constant slope sends only the last sample's value,
and a jump is two points. The binding copies the app's queues into the objects the plugin sees, so the queues
are borrowed for the call only. [`OutChanges`] reads the queues the plugin wrote.

### Using it

A block's [`in_changes`](Process::in_changes) is a slice of queues. `process` refuses the
block with [`ErrorKind::InvalidInput`], before the plugin is called, when

- more queues than [`ChangeCapacity::queues`] are given, or a queue has more points than
  [`ChangeCapacity::points`] (the capacity reserved at activation);
- a queue names an id the plugin does not export, or two queues name one id;
- a queue's points are not sorted by offset (equal offsets are allowed), or a point's offset is not inside the
  block.

The values are [`Normalized`](tutti_units::Normalized): `0..=1` by construction.

```
use tutti_vst3::{ParamPoint, ParamQueue};
use tutti_vst3::tutti_units::Normalized;
use tutti_vst3::tutti_param::ParamId;

let points = [ParamPoint::new(0, Normalized::new(0.25).unwrap())];
let queue = ParamQueue::new(ParamId::new(7), &points);
assert_eq!(queue.points.len(), 1);
```

## Streams

`ibstream.h` and `ivstattributes.h` (`IStreamAttributes`): the stream a plugin saves its state into and
loads it from.

The streams are private: [`PluginState`] builds an `IBStream` over the
caller's value for the length of one call, with an optional
[`StateContext`] that makes it answer `IStreamAttributes`.

### The stream

An `IBStream` is a heap COM object, a [`PinnedWrapper`](tutti_vst3_sys::PinnedWrapper): the plugin gets a pointer for one call, and no
count frees it under the binding (a plugin that releases the stream it was lent once too often is
harmless). It is built over a borrowed reader or writer whose lifetime is erased and guarded by a live flag:
when the call returns, the stream is inert and every later call answers `kResultFalse` without touching the
(dropped) value. When the handle drops the object is parked, never freed: a plugin may call it from any thread, or
keep its pointer with or without a count, so the small inert object goes to the plugin's lot (see
[`Counts::parked_objects`]). When its count is at the host's own
(never touched, or balanced) the next stream of its kind takes it back and re-arms it; when the plugin still
holds it, it is never reused. The module frees what is parked after its library is unloaded.

A Rust I/O error of the app's `read`, `write` or `seek` becomes `kResultFalse` and is kept, as the first
failure of the stream, as the source of the operation's [`Error`]; `Interrupted` is retried; a panic in the
app's code is caught, answers `kResultFalse` and ends the stream; after a failure every later call fails
without reaching the app's value. A plugin that uses the stream from another thread, passes it a negative
count or a null buffer, reads a write stream or writes a read stream
breaks the contract: the operation fails with [`ErrorKind::Malformed`]. `setStreamSize` answers
`kResultFalse`: a `Write + Seek` cannot resize. The app's `Read` is given zeroed buffers, never the
plugin's memory.

### Positions

A blob's stream is its own: every position the plugin sees (`seek`, `tell`, `getStreamSize`) is relative
to where the blob starts, which is where the caller's `Write + Seek` stood when the call began. A plugin
that seeks to 0 to patch the header it wrote cannot reach the caller's bytes before the blob. The readings
follow the SDK's `MemoryStream` (`public.sdk/source/common/memorystream.cpp`): a seek past the end is
allowed (`seek`, lines 134-158: the cursor is not clamped to the size; a write then extends the stream and a
read answers 0 bytes, `read` lines 61-98); `tell` with a null pointer answers `kInvalidArgument` (`tell`,
lines 160-167); a null `result` of `seek` is allowed. A seek to before the start is a case the SDK leaves
undefined (its cursor goes negative and a later read copies from before the buffer): here it answers
`kInvalidArgument`, leaves the position where it was, and the stream stays usable: it is not a failure of
the operation. An unknown seek mode answers `kInvalidArgument` too (the SDK ignores it).

[`Error`]: Error
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Error details

The crate's error: which call was refused, and why.

[`Error`] carries an [`ErrorKind`] (what sort of failure: match on it to decide what to do), a reason, the
plugin's raw `tresult` when a call answered one and, when there is one, a source. The reason is the whole
text `Display` prints, `"<call>: <what happened>"` ("show the editor: the plugin refused"), so an error that
passed through `?` still says which call failed; it omits the source. Walk
[`source()`](std::error::Error::source) to print the cause (the loader's error for a library that would
not load, an `io::Error` from a stream, a `Utf8Error`).

The kinds name who is at fault:

- [`Refused`](ErrorKind::Refused), [`Unsupported`](ErrorKind::Unsupported),
  [`WrongState`](ErrorKind::WrongState) and [`OutOfMemory`](ErrorKind::OutOfMemory): the plugin
  *declined* (a legal answer: `kResultFalse`, `kInternalError`, `kInvalidArgument`, `kNotImplemented`,
  `kNotInitialized`, `kOutOfMemory`);
- [`Malformed`](ErrorKind::Malformed): the plugin *broke* the ABI or the spec (a `tresult` outside the
  set, a count below zero, a value out of its range, text that is not text);
- [`InvalidInput`](ErrorKind::InvalidInput), [`Busy`](ErrorKind::Busy) and [`Gone`](ErrorKind::Gone):
  the *caller* called it wrong or at the wrong time;
- [`Incompatible`](ErrorKind::Incompatible), [`NotFound`](ErrorKind::NotFound),
  [`Panicked`](ErrorKind::Panicked) and [`Io`](ErrorKind::Io): the module, the class, a callback or
  a stream.

A call that consumes a plugin and fails gives it back in [`Failed<S>`](Failed), one type for
`setup_processing`, `activate`, `deactivate` and `close`. It holds a plugin, so it is `!Send`; `Error::from`
(as `io::IntoInnerError` converts to `io::Error`) drops the plugin and keeps the `Send + Sync` [`Error`]. It prints a fixed text ("the plugin was not
configured", "... activated", "... deactivated", "... closed") and has the [`Error`] as its `source`, so
a printed chain shows the cause once.

### Examples

Decide what to do from the kind, and print the chain:

```
use std::error::Error as _;
use tutti_vst3::{Error, ErrorKind};

fn describe(error: &Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text.push_str(&format!(": {next}"));
        cause = next.source();
    }
    text
}

fn skip(error: &Error) -> bool {
    matches!(error.kind(), ErrorKind::Incompatible | ErrorKind::NotFound)
}
# let _ = (describe, skip);
```

## Ids

`funknown.h` and `vsttypes.h`: the ids a class and an interface have, and the speaker mask of a bus.

A [`ClassId`] is a `TUID`, 16 bytes, laid out as the platform lays them out (a COM `GUID` on Windows,
each of the four 32-bit words big-endian elsewhere). Build one with [`inline_uid`], the SDK's
`INLINE_UID`; its text form is `FUID::toString`'s 32 hexadecimal characters, the form
`moduleinfo.json` and the snapshot file names carry. [`InterfaceId`] names an interface the same way, and the
plugin's own ids ([`UnitId`], [`ProgramListId`]) refuse the values the headers reserve.

```
use tutti_vst3::{ClassId, inline_uid};

let id = inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
// `FUID::toString`: the same text on every platform.
assert_eq!(id.to_string(), "E831FF31F2D54301928EBBEE25697802");
assert_eq!("E831FF31F2D54301928EBBEE25697802".parse::<ClassId>(), Ok(id));
```

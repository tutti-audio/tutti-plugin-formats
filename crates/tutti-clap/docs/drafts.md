# Reference: the draft extensions and factories

Only with the `unstable-drafts` cargo feature.

## Background activation draft

`background-activation.h` (draft, `clap.background-activation/1`): activating and deactivating a plugin
from a background thread.

A plugin's `activate` can take long (it loads samples, builds tables) and blocks whichever thread calls
it. A plugin with this extension has a second pair of calls that the host may make from any thread but
the main one, so the main thread stays free while it runs. This is a draft: it may change in any CLAP
release.

The binding starts no thread. The transition is a pair of inert values the app runs where it likes: a
job (`run(self)`) and the plugin in a transition state. The exclusions CLAP states are the types: while
a transition is out, `activate`, `deactivate` and every other call that needs the plugin inactive or
active do not exist.

### Activating in the background

1. On the main thread, call
   [`Plugin::activate_in_background`] on an inactive
   plugin with the arguments of [`activate`](Plugin::activate). It reads the audio ports
   and reserves the scratch here, then gives back the plugin as a
   [`Plugin<Activating>`](Activating) and an [`ActivateJob`]. The call fails, giving the
   inactive plugin back in an [`Failed<Inactive>`](Failed), when the arguments are out
   of range, the ports cannot be read, or the plugin has no `clap.background-activation/1`
   ([`ErrorKind::Unsupported`]) or lacks `activate_from_background_thread` ([`ErrorKind::Malformed`]).
2. Move the job to a thread of the app's choice (it is `Send`, not `Sync`) and call
   [`ActivateJob::run`]. It **blocks** that thread for the length of the plugin's call, and returns an
   [`Activated`] token that is `Send + Sync`.
3. Meanwhile the main thread may read [`Plugin::progress`], call
   [`Plugin::cancel`], read the plugin's
   [`latency`](Plugin::latency) once the activation succeeded, take notices and host
   events, and drop or [close](Plugin::close) the plugin. Nothing else: the other calls
   are not defined on [`Activating`].
4. Carry the token back to the main thread and call
   [`Plugin::finish`]. It gives the
   [`Plugin<Active>`](Plugin) and its [`Processor`], as
   [`activate`](Plugin::activate) does.

A token that is another plugin's job gives the plugin back unchanged
([`Unfinished::WrongJob`]); a job that
failed gives it back inactive
([`Unfinished::Failed`]). A job dropped without
running leaves the plugin activating: drop or close the plugin to undo it.

### Deactivating in the background

The same with [`Plugin::deactivate_in_background`] on an
active plugin, which gives a [`Plugin<Deactivating>`](Deactivating) and a
[`DeactivateJob`], and [`DeactivateJob::run`], which gives a [`Deactivated`] token for
[`Plugin::finish`]. The activation's
[`Processor`] keeps working until the job runs: `run` takes the audio-thread
role, waiting for the block in flight (which is allowed off the audio thread), stops processing if it
is on, and calls the plugin. The `Processor` then answers [`ErrorKind::Gone`].

### Lifetime of a job

A job holds a lease on the instance: dropping or closing the plugin cancels the job (the plugin's
`is_canceled` answers true), and dropping it then waits for a call the job is in; a plugin that ignores
`is_canceled` makes that wait as long as its call takes.
[`Plugin::close`] never waits: it answers `Err(self)` while a job is in a
call. After the plugin was closed or dropped a job's `run` returns at once without calling the plugin.
Progress and cancelation are in [`background_progress`](#background-progress-draft).

### Examples

```no_run
use std::thread;

use tutti_clap::EventCapacity;
use tutti_clap::{Active, Inactive, Plugin, Processor};
use tutti_clap::tutti_buffers::MaxBlock;
use tutti_clap::tutti_units::{SampleRate, Samples};

// Activate on a worker thread, and read the plugin's progress from here while it runs.
fn bring_up(
    plugin: Plugin<Inactive>,
    rate: SampleRate,
    min: Samples,
    max: MaxBlock,
    events: EventCapacity,
) -> Result<(Plugin<Active>, Processor), Box<dyn std::error::Error>> {
    let (activating, job) = plugin.activate_in_background::<f32>(rate, min, max, events)?;
    let worker = thread::spawn(move || job.run());
    while !worker.is_finished() {
        if let Some(fraction) = activating.progress().fraction {
            println!("activating: {fraction:?}");
        }
        thread::yield_now();
    }
    let done = worker.join().expect("the activation thread panicked");
    Ok(activating.finish(done)?)
}
# let _ = bring_up;
```

## Background progress draft

`background-progress.h` (draft, `clap.background-progress/1`): a background job's progress and
cancelation.

A plugin's `*_from_background_thread` calls can take long. While one runs, the plugin reports how far it
is (`progress`) and checks whether the host wants it to stop (`is_canceled`), so the host can show a
progress bar and a cancel button. This is a draft: it may change in any CLAP release.

The extension is the host's, and the binding answers it itself (as it does `log`): it is the host's answer
about the binding's own job, so there is no flag to offer it and nothing for the app to implement. A
plugin calls `is_canceled` and `progress` from the thread that runs one of its background calls; the
binding finds the job by the calling thread, else the instance's running activation job, else its running
state job. With no job, `is_canceled` answers false and `progress` is dropped. A call made on the audio
thread or a realtime thread is refused (it is not a background call) and counted in
[`Counts::wrong_thread_calls`].

### What the app does

The jobs are made by [`background_activation`](#background-activation-draft) (an
[`ActivateJob`] or
[`DeactivateJob`]) and
[`background_state_context`](#background-state-context-draft) (a
[`SaveJob`] or
[`LoadJob`]); the app runs them and, from the main thread
while one is in flight:

- reads how far a transition is with [`Plugin::progress`], and how far
  a background save or load is with [`Plugin::state_progress`];
  each answers a [`Progress`], the plugin's last report, and a default one before it reported;
- asks the plugin to stop with [`Plugin::cancel`] or
  [`Plugin::cancel_state`]: the plugin's `is_canceled` answers true
  from then on. A cancelation is a request: the plugin ends its call when it chooses, and the job's
  result says whether it did (a canceled activation may still succeed).

### Examples

```no_run
use tutti_clap::{Active, Plugin};

// Show the progress of a background save, and cancel it once it reports over a half.
fn watch(plugin: &Plugin<Active>) {
    let progress = plugin.state_progress();
    if let Some(fraction) = progress.fraction {
        println!("{:?}: {fraction:?}", progress.message);
        if fraction.get() > 0.5 {
            plugin.cancel_state();
        }
    }
}
# let _ = watch;
```

## Background state context draft

`background-state-context.h` (draft, `clap.background-state-context/1`): saving and loading a plugin's
state from a background thread.

A plugin with a large state (sample data, a long history) can take long to save or load, and the main
thread is the one the user is typing on. A plugin with this extension has a second pair of state calls
that the host may make from a background thread. This is a draft: it may change in any CLAP release.

The binding starts no thread. A save or a load is an inert job value, [`SaveJob`] or [`LoadJob`], that
owns the stream and the plugin's state slot; the app runs it where it likes with `run(self)`.

### Using it

1. On the main thread, call [`Plugin::save_in_background`]
   with a [`Write`](std::io::Write) that is `Send + 'static`, or
   [`Plugin::load_in_background`] with a [`Read`](std::io::Read), and a
   [`StateContext`]. The plugin may be inactive or active. The call fails with
   [`ErrorKind::Unsupported`] when the plugin has no `clap.background-state-context/1`,
   [`ErrorKind::Malformed`] when it lacks the function, and [`ErrorKind::Busy`] when another background
   save or load holds the state slot.
2. Move the job to a thread of the app's choice and call [`SaveJob::run`] or [`LoadJob::run`]. It
   **blocks** that thread for the length of the plugin's call, and gives back the stream with the
   result as a tuple `(stream, Result<(), Error>)`: the writer or reader is the app's again whether the
   call succeeded or not.
3. Meanwhile the main thread may read [`Plugin::state_progress`]
   and ask the plugin to stop with [`Plugin::cancel_state`] (see
   [`background_progress`](#background-progress-draft)).

### While a job is out

Background save and load must not run concurrently with a main-thread one (CLAP). So while a job is out
(made and not yet run to its end, or dropped) `state().save`, `state().load` and the contextual ones
answer [`ErrorKind::Busy`], and so does a second `save_in_background` or `load_in_background`. Every
other call of the plugin is unaffected. A job dropped without running frees the slot; one that ran
frees it when `run` returns.

The job holds a lease on the instance as the activation jobs do (see
[`background_activation`](#background-activation-draft)): dropping or closing the plugin cancels
the job and waits for a call it is in, and a job that runs after the plugin was closed or dropped
returns [`ErrorKind::Gone`] without calling the plugin.

The stream is valid on the thread that runs the job only: the plugin using it from another thread is
[`ErrorKind::Malformed`].

### Examples

```no_run
use std::thread;

use tutti_clap::StateContext;
use tutti_clap::{Inactive, Plugin};

// Save a project's state on a worker thread, and take the bytes back.
fn save(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let job = plugin.save_in_background(Vec::new(), StateContext::ForProject)?;
    let worker = thread::spawn(move || job.run());
    let (bytes, result) = worker.join().expect("the save thread panicked");
    result?;
    Ok(bytes)
}
# let _ = save;
```

## Extensible audio ports draft

`extensible-audio-ports.h` (draft, `clap.extensible-audio-ports/1`): the host adds and removes audio ports.

A plugin whose port list is not fixed, such as a mixer or a modular rack that grows an input per
source, offers this extension. The host asks it to append a port or to drop one, and the plugin
answers with whether it did. This is a draft: it may change in any CLAP release.

### Using it

1. Take the view from an inactive plugin with
   [`Plugin::extensible_audio_ports`]: `None` when the
   plugin does not have the extension. The view exists for a [`Plugin<Inactive>`](Plugin)
   only; both calls are `[main-thread & !active]`, so the activation is the app's to end first.
2. [`add_port`](PluginExtensibleAudioPorts::add_port) appends a port, or
   [`remove_port`](PluginExtensibleAudioPorts::remove_port) removes the one at an index.
3. Read the plugin's ports again with [`Plugin::audio_ports`]
   before the next activation; [`Plugin::activate`] reads them too.

The port a call describes has the fields of a [`ConfigurationRequest`] bar the index: a direction, a
channel count, an optional [`PortType`] and the [`PortDetails`] that type needs (a surround port's
channel map, an ambisonic port's format, nothing for the rest).

### Errors

A plugin that declines a call is [`ErrorKind::Refused`]; one that lacks the function the extension
promises is [`ErrorKind::Malformed`]; an argument that breaks a rule is [`ErrorKind::InvalidInput`]
and the plugin is not called. The methods list their own kinds.

### Examples

```no_run
use tutti_clap::{Direction, PortType};
use tutti_clap::PortDetails;
use tutti_clap::tutti_buffers::ChannelCount;
use tutti_clap::{Inactive, Plugin};

// Give a mixer plugin one more stereo input, then drop its first input.
fn grow(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    if let Some(mut ports) = plugin.extensible_audio_ports() {
        ports.add_port(Direction::Input, ChannelCount::STEREO, Some(PortType::Stereo), PortDetails::None)?;
        ports.remove_port(Direction::Input, 0)?;
    }
    Ok(())
}
# let _ = grow;
```

## Flush events draft

`flush-events.h` (draft, `clap.flush-events/1`): event exchange with a plugin that is not processing.

A plugin that is asleep or inactive still has events to hear (a note, a parameter change) and events to
give (a note it finished). `flush` is the call that moves them without a `process`: the host hands it
input events and takes what the plugin pushes. It is the events' counterpart of the parameters' `flush`
([`PluginParams::flush`](PluginParams)). This is a draft: it may change in any CLAP
release.

### Using it

1. Offer the extension with
   [`HostExtensions::FLUSH_EVENTS`] in
   [`Host::with_extensions`]. Without it a plugin cannot ask for a flush.
2. Take the view with [`Plugin::flush_events`] on an inactive
   plugin (`[main-thread & !active]`), or with
   [`AudioThread::flush_events`] on the audio thread of an
   activation (`[audio-thread & active]`). The view is `None` when the plugin has no such extension.
3. Call [`flush`](PluginFlushEvents::flush) with the input [`Events`](tutti_events::Events) and an
   [`OutEvents`] that takes what the plugin pushes.

### The host's duty

A plugin asks for a flush with `clap_host_flush_events::request_flush`, which the binding raises as
[`Requests::FLUSH_EVENTS`] in
[`Notices::requests`], which
[`Plugin::take_notices`] reads.
After one the app calls `flush` (on the main thread while the plugin is inactive, on the audio thread
while it is active) or runs a `process`; a request is a level, so two requests before a take are one.

### Errors

[`ErrorKind::InvalidInput`] (without calling the plugin) for input that breaks a limit: more events than
the flush capacity, raw payloads over its bytes, a raw event of the core space, a value outside CLAP's
range or a block of more than `u32::MAX` frames; [`ErrorKind::Malformed`] when the plugin has no `flush`.
The limit of an inactive flush is
[`Host::with_flush_capacity`]; the audio view's is the
activation's [`EventCapacity`].

### Examples

```no_run
use tutti_clap::{Inactive, Plugin};
use tutti_clap::EventCapacity;
use tutti_clap::OutEvents;
use tutti_clap::tutti_events::Events;

// Let an inactive plugin deliver what it queued: no input, and what it pushes is read back.
fn drain(plugin: &mut Plugin<Inactive>) -> Result<usize, tutti_clap::Error> {
    let Some(mut flush) = plugin.flush_events() else { return Ok(0) };
    let mut out = OutEvents::with_capacity(EventCapacity::new(64, 0));
    flush.flush(Events::default(), &mut out)?;
    Ok(out.iter().count())
}
# let _ = drain;
```

## Gain adjustment metering draft

`gain-adjustment-metering.h` (draft, `clap.gain-adjustment-metering/0`): the gain a plugin is applying.

A compressor, limiter or gate reports how much it is turning the signal down (or up) so a host can draw
a gain-reduction meter next to the strip. The host polls one number, in dB, as often as it paints. This
is a draft: it may change in any CLAP release.

### Using it

1. Take the view from the audio thread of an activation with
   [`AudioThread::gain_adjustment_metering`]:
   `None` when the plugin has no such extension. The view exists in the [`Audio`] context only, so
   `get` is `[audio-thread]` by construction.
2. Call [`get`](PluginGainAdjustmentMetering::get) after a block was processed and hand the number to
   the thread that paints through a lock-free latest-value cell (an atomic `f64`, say): the audio thread
   never waits.

The host has no duty: the extension is the plugin's only, and there is no host flag or notice for it.

The number is a [`Db`](tutti_units::Db). Zero is no adjustment (or a plugin that is not processing),
negative is a reduction, positive an expansion. There is none (`None`) when the plugin has no `get` or
answers a NaN or an infinity.

## Mini curve display draft

`mini-curve-display.h` (draft, `clap.mini-curve-display/3`): a small curve the host draws for a plugin,
such as an equalizer's response in a mixer strip.

The plugin computes the curve and the host paints it, so a strip can show a plugin's character without
its gui. A curve is a row of `u16` points the plugin fills into a buffer the host owns; a plugin may give
several curves (a filter's gain and phase response), each with a [`CurveKind`] that says what its axes
mean. This is a draft: it may change in any CLAP release.

### Using it

1. Offer the extension with
   [`HostExtensions::MINI_CURVE_DISPLAY`] in
   [`Host::with_extensions`].
2. Tell the plugin the ranges of the axes with
   [`Plugin::set_curve_hints`], one [`CurveKind`] at a time
   (the plugin reads them with the host's `get_hints`).
3. Take the view with [`Plugin::mini_curve_display`] on an
   inactive or an active plugin (`[main-thread]`; `None` when the plugin has no such extension).
4. Call [`set_observed(true)`](PluginMiniCurveDisplay::set_observed) while a strip shows the curve, and
   `false` when it stops: [`render`](PluginMiniCurveDisplay::render) is refused while the curve is not
   observed, and becoming observed invalidates the curve and its axis names.
5. Read the axis names with [`axis_names`](PluginMiniCurveDisplay::axis_names), whose length is the
   number of curves the plugin wants painted, then call `render` with one [`CurveData`] per curve, each
   over a buffer of the width the strip paints.

### The host's duty

A plugin says its curve changed with `clap_host_mini_curve_display::changed`, which arrives as
[`Notices::mini_curve`], the flags of every call ORed
([`MiniCurveChanged`]). After one the app renders again (and reads the axis names again after
[`MiniCurveChanged::AXIS_NAME`]). A plugin may declare its curve dynamic (it changes without telling,
as a gain-reduction trace does) with `set_dynamic`, which arrives as
[`Notices::mini_curve_dynamic`]: the app then redraws on its
own clock instead of waiting for `changed`.

### Errors

[`ErrorKind::InvalidInput`] is a call the header forbids (a render while the curve is not observed, a
hint outside its rules); an item of [`axis_names`](PluginMiniCurveDisplay::axis_names) is
[`ErrorKind::Refused`] when the plugin has no names for a curve it counted and
[`ErrorKind::Malformed`] when a name is not UTF-8 or the plugin has no `get_axis_name`.

### Examples

```no_run
use tutti_clap::{CurveData, CurveHints, CurveKind};
use tutti_clap::{Inactive, Plugin};

// Paint a gain response of 128 points over 20 Hz to 20 kHz and -24 to +24 dB.
fn paint(plugin: &mut Plugin<Inactive>) -> Result<Vec<Vec<u16>>, tutti_clap::Error> {
    let hints = CurveHints::new(20.0, 20_000.0, -24.0, 24.0);
    plugin.set_curve_hints(CurveKind::GainResponse, Some(hints))?;
    let Some(mut curve) = plugin.mini_curve_display() else { return Ok(Vec::new()) };
    curve.set_observed(true);
    let count = curve.axis_names().len();
    let mut buffers = vec![vec![0u16; 128]; count];
    let mut data: Vec<CurveData<'_>> = buffers
        .iter_mut()
        .map(|values| CurveData::new(CurveKind::Unspecified, values))
        .collect();
    let rendered = curve.render(&mut data)?;
    drop(data);
    buffers.truncate(rendered as usize);
    Ok(buffers)
}
# let _ = paint;
```

## Octave number draft

`octave-number.h` (draft, `clap.octave-number/1`): the octave number of MIDI note 60.

Hosts disagree on whether MIDI note 60 is "C3", "C4" or "C5". A plugin that prints note names (a piano
roll, a key-range field) asks the host's convention so it prints the one the user sees elsewhere. In
this extension the host tells the plugin. This is a draft: it may change in any CLAP release.

### Using it

Take the view with [`Plugin::octave_number`] on an inactive or an
active plugin (`[main-thread]`; `None` when the plugin has no such extension) and call
[`set_note60_octave`](PluginOctaveNumber::set_note60_octave) with the octave number note 60 has in the
host. Call it again whenever the user changes the host's convention. The host has no duty: the
extension is the plugin's only, and the call returns nothing to act on.

## Param hovered draft

`param-hovered.h` (draft, `clap.param-hovered/1`): the parameter whose control the user's pointer is over.

The extension is the host's: a plugin tells the host with `update`, which arrives in
[`Notices::hovered`] as the last call ([`Hover::Nothing`] is a call with
`CLAP_INVALID_ID`: nothing hovered). The host offers it with
[`HostExtensions::PARAM_HOVERED`].

The module has no items: a host shows what the plugin points at (a highlight on its own control, a help
line) when it is told.

### What the host must do

After [`Plugin::take_notices`], look at
[`Notices::hovered`]. `None` is no call since the last take;
`Some(Hover::Nothing)` is a call with `CLAP_INVALID_ID`, so nothing is hovered now; `Some(Hover::Param(id))`
is the [`ParamId`] under the pointer. A notice is a level: only the last call is kept.

```no_run
use tutti_clap::{Hover, Notices};
use tutti_clap::{Inactive, Plugin};

fn hovered(plugin: &Plugin<Inactive>) -> Option<Hover> {
    let notices: Notices = plugin.take_notices();
    notices.hovered
}
```

[`ParamId`]: tutti_param::ParamId

## Params origin draft

`params-origin.h` (draft, `clap.params-origin/1`): the value a parameter's visual indication starts from.

A knob that sweeps a bipolar range is drawn as an arc that grows from a resting point, not from its
minimum (a pan knob grows from the centre). The origin is that point. The plugin gives it per parameter
and the host draws its own control from it. This is a draft: it may change in any CLAP release.

### Using it

1. Offer the extension with
   [`HostExtensions::PARAMS_ORIGIN`] in
   [`Host::with_extensions`].
2. Take the view with [`Plugin::params_origin`] on an inactive or
   an active plugin (`[main-thread]`; `None` when the plugin has no such extension).
3. For each parameter ([`PluginParams::iter`]), call
   [`get`](PluginParamsOrigin::get) with its [`ParamInfo`].

### The host's duty

A plugin tells the host an origin changed with `clap_host_params_origin::changed`, which arrives as
[`Changed::PARAMS_ORIGIN`] in
[`Notices::changed`]. After it the app reads every origin again and
redraws; it does the same after a [`ParamRescan::ALL`], which
invalidates the origins read before.

### Examples

```no_run
use tutti_clap::ErrorKind;
use tutti_clap::{Inactive, Plugin};

// The origin of every parameter that has one, by parameter name.
fn origins(plugin: &mut Plugin<Inactive>) -> Result<Vec<(String, f64)>, tutti_clap::Error> {
    let Some(list) = plugin.params().map(|mut params| params.iter().collect::<Result<Vec<_>, _>>())
    else {
        return Ok(Vec::new());
    };
    let Some(mut origin) = plugin.params_origin() else { return Ok(Vec::new()) };
    let mut found = Vec::new();
    for info in list? {
        match origin.get(&info) {
            Ok(value) => found.push((info.name.clone(), value)),
            Err(error) if error.kind() == ErrorKind::Refused => {} // no origin
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}
# let _ = origins;
```

## Project location draft

`project-location.h` (draft, `clap.project-location/2`): where a plugin sits in the host's project.

The host tells a plugin its place in the project as a path of elements from the project down to the
plugin's device: a project, a track group, a track, a nested device chain, the device. A plugin uses it
to label itself in its own gui ("Drums / Kick / Reverb") or to colour itself like its track. This is a
draft: it may change in any CLAP release.

### Using it

1. Build the path as a slice of [`ProjectLocationElement`]s, the project first and the device itself
   last. An element has a [`LocationKind`], the host's own id, a shown name and, optionally, an index
   within its parent, a colour and (for a track) a [`TrackKind`].
2. Take the view with [`Plugin::project_location`] on an
   inactive or an active plugin (`[main-thread]`; `None` when the plugin has no such extension) and call
   [`set`](PluginProjectLocation::set).
3. Call `set` again whenever the location changes: the plugin is moved, renamed or recoloured.

The host has no duty: the extension is the plugin's only. CLAP's `set` returns nothing, so the plugin
cannot refuse a location; the `Result` of [`set`](PluginProjectLocation::set) reports only an argument
the binding could not turn into C ([`ErrorKind::InvalidInput`]) or a plugin that has no `set`
([`ErrorKind::Malformed`]).

### Examples

```no_run
use tutti_clap::{LocationKind, ProjectLocationElement, TrackKind};
use tutti_clap::{Inactive, Plugin};
use tutti_clap::rgb::RGBA8;

fn place(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    let path = [
        ProjectLocationElement::new(LocationKind::Project, "song", "My song"),
        ProjectLocationElement::new(LocationKind::Track, "t3", "Lead")
            .with_track_kind(TrackKind::InstrumentTrack)
            .with_index(2)
            .with_color(RGBA8 { r: 200, g: 60, b: 40, a: 255 }),
        ProjectLocationElement::new(LocationKind::Device, "d1", "Synth").with_index(0),
    ];
    if let Some(mut location) = plugin.project_location() {
        location.set(&path)?;
    }
    Ok(())
}
# let _ = place;
```

## Resource directory draft

`resource-directory.h` (draft, `clap.resource-directory/1`): a directory the host gives a plugin for its
files.

A plugin with files of its own (samples, wavetables, a user's presets) can keep them beside the project
instead of in a global folder, so a project moves with its resources. The plugin asks the host for a
directory; the host answers with a path it owns, and later asks the plugin to collect its files into it
or to list the ones it uses there. Two directories exist: a *shared* one, common to every instance of
the plugin (read-only content), and an *exclusive* one, the instance's own (read-write content, copied
with the instance). This is a draft: it may change in any CLAP release.

### The host's duty

1. Offer the extension with
   [`Host::with_resource_directories`], naming the
   [`DirectoryAccesses`] the app serves. A plugin's request for an access the app never offered is
   answered false and is not queued.
2. Read [`HostEvent::RequestDirectory`] and
   [`HostEvent::ReleaseDirectory`] from
   [`Plugin::host_events`], on the main thread.
3. Answer a request with [`set_directory`](PluginResourceDirectory::set_directory): create the directory
   (the path must be absolute) and give it to the plugin. A release means the plugin is done with the
   directory, so the app may clean it up. The directory stays valid until the app sets another or the
   plugin is destroyed; `None` clears it.

### Using the plugin side

Take the view with [`Plugin::resource_directory`] on an
inactive or an active plugin (`[main-thread]`; `None` when the plugin has no such extension). Before the
project is saved or the instance is copied, call [`collect`](PluginResourceDirectory::collect) so the
plugin puts its resources into the directory; [`files`](PluginResourceDirectory::files) lists, relative
to the shared directory, the files the plugin uses there, which the app may delete when no plugin
needs them.

The host-event queue is bounded
([`Host::with_command_capacity`]); what it refuses is counted
in [`Counts::host_events_lost`].

### Errors

[`set_directory`](PluginResourceDirectory::set_directory) is [`ErrorKind::InvalidInput`] for a path that
is not absolute or holds a NUL and [`ErrorKind::Malformed`] for a plugin with no `set_directory`; an item
of [`files`](PluginResourceDirectory::files) is [`ErrorKind::Malformed`].

### Examples

```no_run
use std::path::Path;

use tutti_clap::{Collect, DirectoryAccess};
use tutti_clap::HostEvent;
use tutti_clap::{Inactive, Plugin};

// Serve each directory the plugin asks for under `root`, and list the shared files it uses.
fn serve(plugin: &mut Plugin<Inactive>, root: &Path) -> Result<(), tutti_clap::Error> {
    let events: Vec<_> = plugin.host_events().collect(); // the loop below calls the plugin again
    for event in events {
        if let HostEvent::RequestDirectory { access } = event {
            let dir = root.join(match access {
                DirectoryAccess::Shared => "shared",
                _ => "exclusive",
            });
            let _ = std::fs::create_dir_all(&dir);
            if let Some(mut resources) = plugin.resource_directory() {
                resources.set_directory(Some(&dir), access)?;
                resources.collect(Collect::UserContent);
            }
        }
    }
    if let Some(mut resources) = plugin.resource_directory() {
        for file in resources.files() {
            println!("uses {}", file?.display());
        }
    }
    Ok(())
}
# let _ = serve;
```

## Scratch memory draft

`scratch-memory.h` (draft, `clap.scratch-memory/1`): memory the host lends a plugin for the length of one
call, shared across plugins.

A plugin that needs a large work buffer inside `process` (an FFT, a convolution block) would otherwise
keep one per instance. With this extension it asks the host once, when it is activated, for the size it
may need, and in each call it borrows that much memory that every plugin of the host shares. This is a
draft: it may change in any CLAP release.

### The host's duty

Make a [`ScratchPool`] and offer it with [`Host::with_scratch`]; the
extension is then offered to every plugin made with that host, and the plugins share the pool. There is
no [`HostExtensions`] flag and no event to read: the binding answers the
plugin's `reserve` and `access` itself. Size the pool for the largest request a plugin may make
(`bytes`, which a larger `reserve` is refused for) and the most threads that are inside a plugin call at
once (`slots`: the audio thread, plus a thread-pool task for each worker).

A `reserve` above the pool's size is answered false, and the plugin decides what it does without the
memory. There is no plugin-side view to call: the reservation belongs to the plugin's `activate`, run by
[`Plugin::activate`] or a background activation.

### What a plugin gets

- `reserve` (`[main-thread & being-activated]`, so inside `activate`, or a background activation's
  [`ActivateJob::run`]) answers true for a request
  within the pool's size and false above it; the last call invalidates the ones before, a refused one
  included, and deactivating releases the request. The `max_concurrency_hint` is not used: the pool's slot
  count is the app's.
- `access` (`[audio-thread]`) gives the calling thread a slot for the length of the plugin's call (one
  `process`, or one thread-pool task): a slot is claimed with an atomic and released when the call
  returns, with no allocation and no lock. A thread past the slot count, one outside such a call, and a
  plugin that reserved nothing get null, which CLAP allows (scratch-memory.h).

The memory is zeroed once when the pool is made; whatever a call leaves in it, the next may find.

### Examples

```no_run
use tutti_clap::ScratchPool;
use tutti_clap::Host;
use tutti_clap::tutti_rt_main_thread::MainThreadMarker;

// One mebibyte of scratch for the audio thread and three thread-pool workers.
fn host(main: MainThreadMarker) -> Result<Host, tutti_clap::Error> {
    let pool = ScratchPool::new(1 << 20, 4)?;
    Ok(Host::new(main, "demo", "1")?.with_scratch(pool))
}
# let _ = host;
```

## Transport control draft

`transport-control.h` (draft, `clap.transport-control/2`): a plugin's requests of the host's transport.

A plugin with a play button, a tempo field or a loop control (a sequencer, a looper) asks the host to
start, stop, jump, loop, record or change the tempo. The extension is the host's only: the plugin calls
and the host decides. The host has no obligation to act on a request. This is a draft: it may change in
any CLAP release.

### The host's duty

1. Offer the extension with
   [`HostExtensions::TRANSPORT_CONTROL`] in
   [`Host::with_extensions`].
2. Read the requests, in order, from
   [`Plugin::host_events`] as
   [`HostEvent::Transport`] holding a [`TransportRequest`], on the main
   thread. The app applies the ones it honours to its own transport; the plugin learns the result from
   the transport it is given in `process`, not from an answer to the request.

The requests share the bounded host-event queue
([`Host::with_command_capacity`]): a request that finds it
full, a tempo that is not finite or not above 0, a time signature with a 0 numerator or denominator, a
position or a loop length whose fixed-point count is past 2^53 (an `f64` would round it) and a negative loop
length are dropped and counted in [`Counts::host_events_lost`].

A position is a [`Beat`](tutti_units::Beat) and a loop length a [`BeatDuration`](tutti_units::BeatDuration): `clap_beattime` is read as `count / 2^31`
beats, exactly for a count of at most 2^53, like the transport event's.

### Examples

```no_run
use tutti_clap::TransportRequest as Request;
use tutti_clap::HostEvent;
use tutti_clap::{Inactive, Plugin};

// Honour the plugin's play and stop buttons and ignore the rest.
fn transport(plugin: &mut Plugin<Inactive>, playing: &mut bool) {
    for event in plugin.host_events() {
        match event {
            HostEvent::Transport(Request::Start | Request::Continue) => *playing = true,
            HostEvent::Transport(Request::Stop | Request::Pause) => *playing = false,
            HostEvent::Transport(Request::TogglePlay) => *playing = !*playing,
            _ => {}
        }
    }
}
# let _ = transport;
```

## Triggers draft

`triggers.h` (draft, `clap.triggers/1`): events a plugin exposes that fire something, such as an envelope.

A parameter holds a value; a trigger has none, it is an instant: "fire the envelope", "reset the
sequence", "randomise". A plugin lists its triggers with an id, a name and a module path so a host can
offer them for automation and mapping, and the host fires one by sending a [`TriggerEvent`] in the
plugin's input events. This is a draft: it may change in any CLAP release.

The trigger event lives in its own event space, [`EVENT_SPACE_TRIGGERS`].

### Using it

1. Offer the extension with [`HostExtensions::TRIGGERS`] in
   [`Host::with_extensions`].
2. Take the view with [`Plugin::triggers`] on an inactive or an active
   plugin (`[main-thread]`; `None` when the plugin has no such extension).
3. Walk the triggers with [`iter`](PluginTriggers::iter): each is a [`TriggerInfo`] with an id, flags
   that say what an event can address (a note id, a key, a channel, a port), a name and a module path.
4. To fire one, put a [`TriggerEvent`] ([`EventBody::Trigger`]) in the
   input events of the next `process` or flush, with the [`cookie`](TriggerInfo::cookie) the info gave.

### The host's duty

A plugin changes its list with `clap_host_triggers::rescan`, which arrives as
[`Notices::triggers`] (the flags of every call, ORed). After one the app
walks the triggers again: [`TriggerRescan::INFO`] means a name or module changed and the new info is in
force at once; [`TriggerRescan::ALL`] means everything known about triggers is invalid, every cookie
issued before included (the binding then sends such a cookie to the plugin as null). A plugin removes
what the app holds for a trigger with `clear`, which arrives as
[`HostEvent::TriggersClear`] with a [`TriggerClear`]: the app
removes every reference to the trigger ([`TriggerClear::ALL`]) or its automation only
([`TriggerClear::AUTOMATIONS`]).

### Errors

An item of [`iter`](PluginTriggers::iter) is [`ErrorKind::Malformed`] when the plugin refuses an index
it counted, has no `get_info`, or answers an invalid id or a text that is not UTF-8.

### Examples

List the triggers, then build the event that fires the first one on every note:

```no_run
use tutti_clap::{Event, EventBody};
use tutti_clap::TriggerEvent;
use tutti_clap::{Inactive, Plugin};

fn first_trigger_event(plugin: &mut Plugin<Inactive>) -> Option<Event<'static>> {
    let mut triggers = plugin.triggers()?;
    let info = triggers.iter().find_map(Result::ok)?;
    let event = TriggerEvent::new(info.id).with_cookie(info.cookie);
    Some(Event::from(event))
}
# let _ = first_trigger_event;
```

## Tuning draft

`tuning.h` (draft, `clap.tuning/2`): a host's pool of tunings, and the event that selects one.

A tuning maps each MIDI key to a pitch offset from equal temperament, which lets a host retune every
plugin with one scale (just intonation, a microtonal scale). The host keeps a pool of tunings, each with
an id; a plugin lists them to the user and picks one with a [`TuningEvent`], and asks the host, per note
and in the audio thread, how far a key is from equal temperament and whether it should sound at all.
This is a draft: it may change in any CLAP release.

The tuning event lives in its own event space, [`EVENT_SPACE_TUNING`].

### The host's duty

The extension is mostly the host's, and the app implements two traits for it and registers both with
[`Host::with_tuning`], which is the offer (there is no
[`HostExtensions`] flag):

- [`HostTuning`], the audio thread's half: [`relative`](HostTuning::relative) and
  [`should_play`](HostTuning::should_play). It must never allocate, lock or wait.
- [`HostTuningPool`], the main thread's half: the [`TuningInfo`]s a plugin lists. The binding answers
  CLAP's count and info from the slice each time, so the pool may change between calls.

After the pool changes (a tuning is added or removed) the app tells each plugin with
[`PluginTuning::changed`], so it lists the pool again.

### Using the plugin side

Take the view with [`Plugin::tuning`] on an inactive or an active plugin
(`[main-thread]`; `None` when the plugin has no such extension) and call
[`changed`](PluginTuning::changed). To select a tuning, send a [`TuningEvent`]
([`EventBody::Tuning`]) in the plugin's input events.

### Examples

```no_run
use tutti_clap::{HostTuning, HostTuningPool, TuningInfo};
use tutti_clap::Host;
use tutti_clap::Id;
use tutti_clap::tutti_midi1::MidiChannel;
use tutti_clap::tutti_midi1::channel_voice::NoteNumber;
use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
use tutti_clap::tutti_units::Samples;

// A host whose one tuning is equal temperament, which every key plays at.
struct Equal;
impl HostTuning for Equal {
    fn relative(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber, _: Samples) -> f64 {
        0.0
    }
    fn should_play(&self, _: Option<Id>, _: Option<MidiChannel>, _: NoteNumber) -> bool {
        true
    }
}
struct Pool(Vec<TuningInfo>);
impl HostTuningPool for Pool {
    fn tunings(&self) -> &[TuningInfo] {
        &self.0
    }
}

fn host(main: MainThreadMarker) -> Result<Host, tutti_clap::Error> {
    let equal = TuningInfo::new(Id::new(1).unwrap(), "Equal temperament")?;
    Ok(Host::new(main, "demo", "1")?.with_tuning(Equal, Pool(vec![equal])))
}
# let _ = host;
```

## Undo draft

`undo.h` (draft, `clap.undo/4`): a plugin's undo history merged into the host's.

A plugin that edits its own state (a sampler cutting a sample, a sequencer drawing a note) has changes
the user expects to undo with the host's undo command, in order with the host's own. This is a draft: it
may change in any CLAP release.

Three extensions make it up:

- `clap.undo/4`, the host's: the plugin reports each change and may ask for an undo or a redo. It
  reaches the app as [`UndoEvent`]s in [`HostEvent::Undo`].
- `clap.undo_delta/4`, the plugin's, [`PluginUndoDelta`]: the plugin describes the deltas it gives and
  takes, and applies one when the host undoes or redoes.
- `clap.undo_context/4`, the plugin's, [`PluginUndoContext`]: the host tells the plugin whether an undo
  or a redo is possible and what it is called, so the plugin can show it. The plugin subscribes first.

### The host's duty

Offer `clap.undo/4` with [`HostExtensions::UNDO`] in
[`Host::with_extensions`], then read [`HostEvent::Undo`]
from [`Plugin::host_events`], in order, on the main thread:

- [`BeginChange`](UndoEvent::BeginChange): a long change (a drag) starts. Until a
  [`ChangeMade`](UndoEvent::ChangeMade) or a [`CancelChange`](UndoEvent::CancelChange) the app does not
  undo or redo.
- [`ChangeMade`](UndoEvent::ChangeMade): record an undo step named for the user. The plugin state saved
  now includes the change. With no [`Delta`] the app takes a snapshot of the plugin's state (save it
  before and after); with one it keeps the bytes and the plugin's [`UndoDeltaProperties`] format.
- [`RequestUndo`](UndoEvent::RequestUndo) and [`RequestRedo`](UndoEvent::RequestRedo): do what the host's
  own undo and redo do. Undoing a step of a delta is [`PluginUndoDelta::undo`]; of a snapshot, a state
  load.
- [`WantsContextUpdates`](UndoEvent::WantsContextUpdates): the plugin subscribed or unsubscribed from the
  context. While it is subscribed the app calls [`PluginUndoContext`] as its undo history changes.

The events share the bounded host-event queue
([`Host::with_command_capacity`]), and a change's name and
delta together are bounded by
[`Host::with_max_command_bytes`]: what either refuses is
counted in [`Counts::host_events_lost`].

### Errors

[`ErrorKind::Refused`] is the plugin declining a delta, or a context call before the plugin subscribed;
[`ErrorKind::Malformed`] is a plugin that lacks a function the extension promises;
[`ErrorKind::InvalidInput`] is a name with a NUL, and the plugin is not called.

### Examples

```no_run
use tutti_clap::UndoEvent;
use tutti_clap::HostEvent;
use tutti_clap::{Inactive, Plugin};

// Keep a stack of step names and tell a subscribed plugin what the next undo is.
fn track(plugin: &mut Plugin<Inactive>, steps: &mut Vec<String>) -> Result<(), tutti_clap::Error> {
    let mut changed = false;
    for event in plugin.host_events() {
        if let HostEvent::Undo(UndoEvent::ChangeMade { name, .. }) = event {
            steps.push(name);
            changed = true;
        }
    }
    if changed && let Some(mut context) = plugin.undo_context() {
        // Refused until the plugin sent `WantsContextUpdates(true)`.
        let _ = context.set_can_undo(true);
        let _ = context.set_undo_name(steps.last().map(String::as_str));
    }
    Ok(())
}
# let _ = track;
```

## Webview draft

`webview.h` (draft, `clap.webview/3`): a plugin whose gui is a web page the host shows.

The plugin ships a page (HTML, scripts, assets) and the host embeds a web view that loads it. The two
sides talk by opaque messages: the page's messages reach the plugin through the host, and the plugin
answers through the host. The binding carries bytes; their meaning is the plugin's. This is a draft: it
may change in any CLAP release.

### Using it

1. Offer the extension with
   [`HostExtensions::WEBVIEW`] in
   [`Host::with_extensions`].
2. Create the gui with [`WindowApi::Webview`] and give it its parent
   with [`PluginGui::set_parent_webview`].
3. Take the view with [`Plugin::webview`] on an inactive or an active
   plugin (`[main-thread]`; `None` when the plugin has no such extension).
4. Ask [`uri`](PluginWebview::uri) for the page to navigate to, before any message. A plugin that serves
   its own files is asked for each with [`resource`](PluginWebview::resource), with the host's URL prefix
   removed from the path.
5. Forward each message the page sends with [`receive`](PluginWebview::receive), while the web view is
   open and ready to take replies.

### The host's duty

A plugin sends a message to its page with `clap_host_webview::send`, which arrives as
[`HostEvent::WebviewMessage`] from
[`Plugin::host_events`]. The app posts the bytes to the page.
While the web view is not open and ready the plugin's `send` fails, so the app takes the events only
while it can post them. The event queue is bounded
([`Host::with_command_capacity`]), and so is one message
([`Host::with_max_command_bytes`]); what either refuses is
counted in [`Counts::host_events_lost`].

### Examples

```no_run
use tutti_clap::HostEvent;
use tutti_clap::{Inactive, Plugin};

// Move messages both ways between a plugin and the page the app shows; `from_page` is what the page
// sent since the last call and `to_page` takes what the plugin sent.
fn pump(
    plugin: &mut Plugin<Inactive>,
    from_page: &[Vec<u8>],
    to_page: &mut Vec<Vec<u8>>,
) -> Result<(), tutti_clap::Error> {
    if let Some(mut webview) = plugin.webview() {
        for message in from_page {
            webview.receive(message)?;
        }
    }
    for event in plugin.host_events() {
        if let HostEvent::WebviewMessage(bytes) = event {
            to_page.push(bytes);
        }
    }
    Ok(())
}
# let _ = pump;
```

## Plugin invalidation factory draft

`clap_plugin_invalidation_factory` (factory/draft/plugin-invalidation.h): where a library's plugin files
live, so a host knows when to scan again.

A host keeps a database of the plugins it found. When a library installs a new plugin, or the user adds a
preset pack, the database goes stale. The factory tells the host which directories and file names (a
glob each) hold what the library's plugins depend on, so the host can watch them and scan again when one
changes, instead of scanning everything on every start. This is a draft: it may change in any CLAP
release.

### Using it

1. Open the library with [`Entry::open`] and take the factory with
   [`Entry::plugin_invalidation_factory`]: `None` when the library has none. The factory is
   `Send + Sync` (its methods are `[thread-safe]`), so a scanner thread may hold it.
2. Walk the places with [`PluginInvalidationFactory::sources`]: each [`InvalidationSource`] is an
   absolute directory, a glob matched against file names there (no path) and whether subdirectories
   count.
3. Watch them with the OS's file watcher (the binding has none). When a matching file changes, call
   [`PluginInvalidationFactory::refresh`]; if it answers `false`, the plugin needs to be reloaded, so
   close the plugins made from the library and open it again.

The host has no flag or event for this extension: the factory is read, never called back.

### Errors

An item of [`sources`](PluginInvalidationFactory::sources) is [`ErrorKind::Malformed`] when the factory
refuses an index it counted, has no `get`, or answers a source with a null or non-UTF-8 directory or
glob, or a directory that is not absolute.

### Examples

```no_run
use std::path::PathBuf;

use tutti_clap::Entry;

// The directories to watch for a library, skipping a source the library got wrong.
fn watched(entry: &Entry) -> Vec<PathBuf> {
    let Some(factory) = entry.plugin_invalidation_factory() else { return Vec::new() };
    factory
        .sources()
        .filter_map(Result::ok)
        .map(|source| source.directory)
        .collect()
}
# let _ = watched;
```

## Plugin state converter factory draft

`clap_plugin_state_converter_factory` (factory/draft/plugin-state-converter.h): converting the saved state
of one plugin into another's.

A vendor that replaces a plugin (a rewrite, a rename, a move from another format) can ship a converter
that reads the old plugin's saved state and writes the new one's, so a project that uses the old plugin
opens with the new one and keeps its settings. The converter also maps a parameter of the old plugin to
the new one, for the automation. This is a draft: it may change in any CLAP release.

### Using it

1. Open the library with [`Entry::open`] and take the factory with
   [`Entry::plugin_state_converter_factory`]: `None` when the library has none. The factory is
   `Send + Sync` (its methods are `[thread-safe]`).
2. List the converters with [`PluginStateConverterFactory::descriptors`]. A
   [`StateConverterDescriptor`] names the plugin it reads
   ([`src_plugin_id`](StateConverterDescriptor::src_plugin_id)) and the one it writes
   ([`dst_plugin_id`](StateConverterDescriptor::dst_plugin_id)); pick the one whose source is the plugin
   the project saved.
3. Make it with [`PluginStateConverterFactory::create`], by the descriptor's id.
4. Convert the state with [`StateConverter::convert_state`], from a [`Read`](std::io::Read) of the saved bytes into a
   [`Write`](std::io::Write); the result is the state of the destination plugin, for its
   [`state().load`](PluginState). Map automation with
   [`convert_normalized_value`](StateConverter::convert_normalized_value) or
   [`convert_plain_value`](StateConverter::convert_plain_value).

The host has no flag or event for this factory. The [`StateConverter`] is `!Send`: it is dropped on the
thread that made it, and it keeps the library loaded until then. A conversion takes `&self` and is
`[thread-safe]`, and **blocks** for as long as the converter and the stream's `read` and `write` take.

### Errors

An item of [`descriptors`](PluginStateConverterFactory::descriptors) is [`ErrorKind::Malformed`] for a
descriptor the factory refuses or that has no id or name or a text that is not UTF-8;
[`create`](PluginStateConverterFactory::create) and
[`convert_state`](StateConverter::convert_state) list their own kinds.

### Examples

```no_run
use tutti_clap::Entry;

// Convert a saved state of the plugin `old_id` into the state of the plugin that replaced it.
fn upgrade(entry: &Entry, old_id: &str, saved: &[u8]) -> Result<Option<Vec<u8>>, tutti_clap::Error> {
    let Some(factory) = entry.plugin_state_converter_factory() else { return Ok(None) };
    for descriptor in factory.descriptors() {
        let descriptor = descriptor?;
        if descriptor.src_plugin_id.id == old_id {
            let converter = factory.create(&descriptor.id)?;
            let mut converted = Vec::new();
            converter.convert_state(saved, &mut converted)?;
            return Ok(Some(converted));
        }
    }
    Ok(None)
}
# let _ = upgrade;
```

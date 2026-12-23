# Reference: the extensions

## Extensions

CLAP's extensions (`ext/*.h`), plugin side: one section per header, one view type per extension.

An extension is a view `Plugin<Name><'_, C>` that [`Plugin`] and
[`AudioThread`] hand out, one accessor per extension, `None` when the plugin
has not got it. `C` is the context the view was taken in ([`Inactive`],
[`Active`] or [`Audio`]): a view's methods exist for the
contexts CLAP's thread annotations allow, so a call CLAP forbids in a context does not compile.

```compile_fail,E0599
# use tutti_clap::{Active, Plugin};
# use tutti_clap::Id;
// Selecting a port configuration is `[main-thread & !active]` (audio-ports-config.h): the view of an
// active plugin has no `select`.
fn select(plugin: &mut Plugin<Active>, id: Id) {
    let _ = plugin.audio_ports_config().unwrap().select(id);
}
```

The named iterators these views hand out are `ExactSizeIterator + FusedIterator` and not
`DoubleEndedIterator`: a walk is a round trip to the plugin per item, in index order. A list the plugin counts
above 1,048,576 (2^20) items is one `ErrorKind::Malformed` error and no more.

Every view is `!Send` and `!Sync`, whatever its context: it carries CLAP's thread annotations, which hold only
on the thread of the handle it was taken from (the crate docs' "Threads" section has the pinned cases).

The same call on an inactive plugin compiles:

```
# use tutti_clap::{Inactive, Plugin};
# use tutti_clap::Direction;
fn count(plugin: &mut Plugin<Inactive>) -> Option<usize> {
    plugin.audio_ports().map(|ports| ports.ports(Direction::Input).len())
}
# let _ = count;
```

### Draft extensions

With the `unstable-drafts` cargo feature the crate also binds CLAP's draft extensions
(`include/clap/ext/draft`). A draft may change in any CLAP release, and so may its binding: it is outside
this crate's semver promise. Each draft module follows the same shapes as a stable one (a
`Plugin<Name><'_, C>` view, a [`HostExtensions`] flag or a
[`Host`] builder for the host side, an [`Error`] with a reason
that names the call), and its page names the thread and state each call
needs. A draft whose host side carries a duty reaches the app as a
[`Notices`] field, a [`Changed`] or
[`Requests`] flag, or a [`HostEvent`] variant, and the page
says what the app does after it.

## Ambisonic extension

`ambisonic.h`: the channel format of an ambisonic port.

A port of type [`PortType::Ambisonic`] has `(order + 1)²` channels; this extension says how they are
arranged. An [`AmbisonicConfig`] holds the [`ordering`](AmbisonicOrdering) (FuMa or ACN) and the
[`normalization`](AmbisonicNormalization) (MaxN, SN3D, N3D, SN2D, N2D). The order is not in the
configuration: it follows from the port's channel count, and [`AmbisonicConfig::format`] joins the two into
a [`tutti_buffers::AmbisonicFormat`].

### Using it

1. [`Plugin::audio_ports`] finds the ports whose type is
   [`PortType::Ambisonic`] and their channel counts.
2. [`Plugin::ambisonic`] answers `None` when the plugin has no ambisonic
   extension. [`config`](PluginAmbisonic::config) reads the format of one port, and
   [`is_config_supported`](PluginAmbisonic::is_config_supported) asks whether the plugin takes a format.
3. To make a port take a format, send an [`AmbisonicConfig`] in a
   [`PortDetails::Ambisonic`] through
   [`configurable_audio_ports`](#configurable-audio-ports-extension).

Both calls are `[main-thread]`, and exist for an [`Inactive`] and an
[`Active`] plugin.

### The host's side

A plugin tells the host its format changed with `clap_host_ambisonic::changed`, while it is deactivated. The
app offers it with [`Host::with_extensions`] and [`HostExtensions::AMBISONIC`]; the duty is to
read the formats again when [`Notices::changed`] holds [`Changed::AMBISONIC`].

[`HostExtensions::AMBISONIC`]: HostExtensions::AMBISONIC
[`Notices::changed`]: Notices::changed
[`Changed::AMBISONIC`]: Changed::AMBISONIC
[`PortType::Ambisonic`]: PortType::Ambisonic

### Examples

```no_run
use tutti_buffers::{AmbisonicFormat, AmbisonicOrder};
use tutti_clap::Direction;
use tutti_clap::{Inactive, Plugin};

/// The format of the first input port, whose order the caller worked out from its channel count.
fn input_format(plugin: &mut Plugin<Inactive>, order: AmbisonicOrder) -> Option<AmbisonicFormat> {
    plugin.ambisonic()?.config(Direction::Input, 0)?.format(order)
}
# let _ = input_format;
```

## Audio ports extension

`audio-ports.h`: the audio ports a plugin describes, and the rescans it may ask the host for.

A plugin exchanges audio with its host through ports. Each port has an id, a name, a channel count, a
[type](PortType) and [flags](AudioPortFlags), and may name a port of the other direction whose buffer it can
share. The plugin describes them with the `clap.audio-ports` extension, which the app reads through
[`Plugin::audio_ports`].

### Reading the ports

1. Make the plugin ([`PluginFactory::create_plugin`]).
   It is [`Inactive`].
2. Take the view with `plugin.audio_ports()`; it is `None` when the plugin has no audio ports (a pure note
   effect, say). [`ports`](PluginAudioPorts::ports) walks one [`Direction`] in index order and
   [`port`](PluginAudioPorts::port) reads one port. Both copy: nothing borrows the plugin afterwards.
3. [Activate](Plugin::activate) the plugin. Activation reads the ports itself and checks
   every `process` call's buffers against them, so the layout the app activates with is the layout the
   plugin described at that moment.

The scan belongs to a deactivated plugin: audio-ports.h says it "has to be done while the plugin is
deactivated". The reads exist on the view of an [`Inactive`] and of an
[`Active`] plugin, because the plugin may rescan its port names while it is active
([`AudioPortsRescan::NAMES`]) and the app reads them right away; any other change needs the plugin
deactivated first. The view carries `[main-thread]` calls and is `!Send`.

### Building the buffers

`process` takes one buffer per active port, in port order (every port is active unless switched off), planar,
with the port's channel count. [`AudioPortInfo::channel_count`] is the
[`ChannelCount`](tutti_buffers::ChannelCount) the buffer types take, so the scan feeds the buffers like this:

```no_run
use tutti_clap::Direction;
use tutti_clap::{Inactive, Plugin};
use tutti_clap::tutti_buffers::ChannelCount;

/// One planar buffer of silence per output port, sized for `frames` frames per channel.
fn output_buffers(
    plugin: &mut Plugin<Inactive>,
    frames: usize,
) -> Result<Vec<(ChannelCount, Vec<f32>)>, Box<dyn std::error::Error>> {
    let Some(ports) = plugin.audio_ports() else {
        return Ok(Vec::new());
    };
    ports
        .ports(Direction::Output)
        .map(|port| {
            let channels = port?.channel_count;
            Ok((channels, vec![0.0; channels.count() * frames]))
        })
        .collect()
}
// Each buffer is then `PlanesMut::new(&mut data, channels)` in an `AudioBufferMut::from`.
# let _ = output_buffers;
```

[`examples/clap_offline_render.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/clap_offline_render.rs)
does this for inputs and outputs.

### Port types and in-place pairs

[`AudioPortInfo::port_type`] is [`PortType::Mono`] or [`PortType::Stereo`] for one or two channels, and
[`PortType::Surround`] or [`PortType::Ambisonic`] for the ports whose channel layout comes from the
[`surround`](#surround-extension) and [`ambisonic`](#ambisonic-extension) extensions. `None` is
"unspecified": arbitrary audio. A name CLAP does not define reads as [`PortType::Other`].

[`Plugin::port_channel_map`] puts the port type and what the extensions say together as a
[`ChannelMap`](tutti_buffers::ChannelMap), and [`ConfigurationRequest::from_channel_map`] asks for one.
[`AudioPortInfo::channel_map`] and [`MainPort::channel_map`] say it from the port type alone, which also works
for a port of a configuration the plugin does not have selected.

[`AudioPortInfo::in_place_pair`] names the port of the other direction whose buffer this port may share
(`None` is `CLAP_INVALID_ID`: no sharing), so a plugin that can process in place says so there. A port's
id may overlap between the two directions, so a port is named by its [`Direction`] and its id.

### What the plugin may ask of the host

A plugin tells the host its ports changed with `clap_host_audio_ports::rescan`. The host side exists only
when the app offers it: [`Host::with_audio_ports`] takes the
[`AudioPortsRescan`] flags the app performs, and `is_rescan_flag_supported` answers for exactly those.
Without the offer the plugin finds no `clap.audio-ports` host extension.

The app's duty after an offer: when [`Notices::audio_ports`] is not empty
after [`Plugin::take_notices`], read the ports again. For
[`NAMES`](AudioPortsRescan::NAMES) alone that is a read on the live plugin. For any other flag the app
[deactivates](Plugin::deactivate) the plugin, reads the ports, and activates it again. The
flags come exactly as the plugin sent them, so a flag the app did not offer can still appear.

### Errors

A plugin whose answers break the header ([`ErrorKind::Malformed`]) is the
plugin's fault, not the app's: a port with the id `CLAP_INVALID_ID`, a name that is not UTF-8, a missing
`get`, or no port for an index below its `count`.

### Examples

```no_run
use tutti_clap::Direction;
use tutti_clap::{Inactive, Plugin};

fn print_ports(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    let Some(ports) = plugin.audio_ports() else {
        println!("no audio ports");
        return Ok(());
    };
    for direction in [Direction::Input, Direction::Output] {
        for port in ports.ports(direction) {
            let port = port?;
            println!(
                "{direction} {}: {} ({} ch, {:?}, in place with {:?})",
                port.id, port.name, port.channel_count.count(), port.port_type, port.in_place_pair,
            );
        }
    }
    Ok(())
}
# let _ = print_ports;
```

## Audio ports activation extension

`audio-ports-activation.h`: switching a port on or off without changing the plugin's ports.

A plugin with several ports (a multi-output sampler, a side-chain input) may not need all of them. An
inactive port costs the plugin nothing: the host does not supply it, or ignores it. This extension lets the
app say which ports it will use, and tell the plugin the sample size it will give. It keeps the port layout
of [`audio_ports`](#audio-ports-extension) as it is, unlike
[`audio_ports_config`](#audio-ports-config-extension) and
[`configurable_audio_ports`](#configurable-audio-ports-extension), which change the layout. All ports are
active when a plugin is created.

### Switching a port

`set_active` is `[active ? audio-thread : main-thread]`, so there are two calls, one per context:

- On an [`Inactive`] plugin, [`Plugin::audio_ports_activation`]
  gives a view whose [`set_active`](PluginAudioPortsActivation::set_active) runs on the main thread. Do it
  before [`activate`](Plugin::activate).
- On the audio thread, [`AudioThread::audio_ports_activation`]
  gives an [`Audio`] view. Its `set_active` is refused, without calling the plugin, unless the plugin said
  [`can_activate_while_processing`](PluginAudioPortsActivation::can_activate_while_processing) when it was
  activated.

The view of an [`Active`] plugin on the main thread has
[`can_activate_while_processing`](PluginAudioPortsActivation::can_activate_while_processing) and no
`set_active`: CLAP gives an active plugin's call to the audio thread.

The extension has no host side.

### Blocks and inactive ports

The binding records each switch the plugin accepts. A block carries buffers for the active ports only, in
port order: the `i`-th slot is the `i`-th active port. An inactive port is given zeros the binding owns,
with its `constant_mask` set, as audio-ports-activation.h asks ("they shall be filled with 0 ... and the
constant_mask shall be set"); its output is discarded. Every port is active until switched off, and again
after [`select`](PluginAudioPortsConfig::select) or the plugin's `audio_ports.rescan(LIST)`. A switch
outlives the activation it was made in.

[`activate::<f64>`](Plugin::activate) is [`ErrorKind::Unsupported`] when an *active* port lacks
`CLAP_AUDIO_PORT_SUPPORTS_64BITS`; every port takes 32-bit ("32 bits support is required for both host and
plugins. 64 bits audio is optional.", audio-ports.h). In such an activation an inactive port without the
flag gets 32-bit zeros, also when it has `CLAP_AUDIO_PORT_REQUIRES_COMMON_SAMPLE_SIZE`: that flag binds
ports that are used with each other, and a deactivated port carries no audio.

### Errors

[`ErrorKind::Refused`] is the plugin's `false`: it failed, or an argument was invalid (a port index it does
not have, say). [`ErrorKind::Unsupported`] is switching a 32-bit port on in a 64-bit activation, which the
plugin is not asked about. [`ErrorKind::Malformed`] is a plugin that offers the extension without a `set_active`.

### Examples

```no_run
use tutti_clap::Direction;
use tutti_clap::SampleSize;
use tutti_clap::{Inactive, Plugin};

/// Turns off the second output before activation, and asks for 32-bit buffers on the first.
fn use_one_output(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    if let Some(activation) = plugin.audio_ports_activation() {
        activation.set_active(Direction::Output, 1, false, SampleSize::Unspecified)?;
        activation.set_active(Direction::Output, 0, true, SampleSize::F32)?;
    }
    Ok(())
}
# let _ = use_one_output;
```

## Audio ports config extension

`audio-ports-config.h`: the port configurations a plugin offers, and the host's rescan.

A plugin whose port layout can change offers a list of named configurations ("Stereo", "5.1", ...), each
giving how many input and output ports it has and the main ports. The host picks one and the plugin switches
its ports to it. This is the plugin-driven way to change the layout: the plugin lists what it can be, and the
app selects. Its two siblings answer other questions:

- [`configurable_audio_ports`](#configurable-audio-ports-extension): the app has a layout in mind (a track
  of six channels) and asks the plugin to take it, with no list.
- [`audio_ports_activation`](#audio-ports-activation-extension): the layout stays and a single port is
  switched on or off.

### Selecting a configuration

1. [`Plugin::audio_ports_config`] answers `None` when the plugin
   has no configurations. The view of an [`Inactive`] plugin has [`configs`](PluginAudioPortsConfig::configs)
   and [`select`](PluginAudioPortsConfig::select); the scan and `select` are `[main-thread &
   plugin-deactivated]`, so the view of an active plugin has neither (the accessor still answers `Some`, and the
   view has no methods).
2. [`select`](PluginAudioPortsConfig::select) one by its [`AudioPortsConfig::id`].
3. Read the ports again with [`audio_ports`](#audio-ports-extension) before activating: the configuration
   gives the counts and the main ports, and the ports themselves are what the plugin now reports.
   [`PluginAudioPortsConfigInfo`] gives the exact ports of a configuration without selecting it, and the
   selected one ([`current_config`](PluginAudioPortsConfigInfo::current_config)).

### What the plugin may ask of the host

A plugin whose list changed calls `clap_host_audio_ports_config::rescan`. The host side exists only after
[`Host::with_extensions`] with [`HostExtensions::AUDIO_PORTS_CONFIG`]; the app's duty is
then to scan the list again once [`Notices::changed`] holds
[`Changed::AUDIO_PORTS_CONFIG`], while the plugin is inactive.

[`HostExtensions::AUDIO_PORTS_CONFIG`]: HostExtensions::AUDIO_PORTS_CONFIG
[`Changed::AUDIO_PORTS_CONFIG`]: Changed::AUDIO_PORTS_CONFIG

### Examples

```no_run
use tutti_clap::tutti_buffers::ChannelCount;
use tutti_clap::{Inactive, Plugin};

/// Selects the first configuration with a stereo main output, if the plugin has one.
fn select_stereo(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_clap::Error> {
    let Some(configs) = plugin.audio_ports_config() else {
        return Ok(false);
    };
    for config in configs.configs() {
        let config = config?;
        if config.main_output.as_ref().is_some_and(|main| main.channel_count == ChannelCount::STEREO) {
            configs.select(config.id)?;
            return Ok(true);
        }
    }
    Ok(false)
}
# let _ = select_stereo;
```

## Configurable audio ports extension

`configurable-audio-ports.h`: the host pushes a port configuration to the plugin.

Where [`audio_ports_config`](#audio-ports-config-extension) has the plugin list the layouts it can take and
the app pick one, here the app starts from the layout it needs (a track of six channels, an ambisonic bus)
and asks the plugin to adopt it. It is the extension for a plugin that adapts to whatever surrounds it. A
plugin may offer both. [`audio_ports_activation`](#audio-ports-activation-extension) is the third: it
keeps the layout and switches one port on or off.

### Configuring the ports

1. [`Plugin::configurable_audio_ports`] answers `None`
   when the plugin has no such extension. Both calls are `[main-thread & !active]`: they exist on the view
   of an [`Inactive`] plugin only (the view of an active one has no methods).
2. Describe each port to change as a [`ConfigurationRequest`]: the [`Direction`], the port index, the channel
   count, and for a [`Surround`](PortType::Surround) or [`Ambisonic`](PortType::Ambisonic) port the matching
   [`PortDetails`]. A request is checked before the plugin is called: a mono port has one channel, a stereo
   port two, and a surround map holds one distinct [`SurroundChannel`] id per channel.
3. Ask [`can_apply_configuration`](PluginConfigurableAudioPorts::can_apply_configuration) to test the
   requests together without changing anything, then
   [`apply_configuration`](PluginConfigurableAudioPorts::apply_configuration) to apply all of them or
   none.
4. Read the ports again with [`audio_ports`](#audio-ports-extension) and activate.

The extension has no host side: the plugin never asks the host to apply anything.

### Examples

```no_run
use tutti_clap::{Direction, PortType};
use tutti_clap::ConfigurationRequest;
use tutti_clap::tutti_buffers::ChannelCount;
use tutti_clap::{Inactive, Plugin};

/// Asks the plugin to take a stereo main input and a stereo main output.
fn make_stereo(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_clap::Error> {
    let Some(ports) = plugin.configurable_audio_ports() else {
        return Ok(false);
    };
    let requests = [Direction::Input, Direction::Output]
        .map(|direction| {
            ConfigurationRequest::new(direction, 0, ChannelCount::STEREO)
                .with_port_type(PortType::Stereo)
        });
    if !ports.can_apply_configuration(&requests)? {
        return Ok(false);
    }
    ports.apply_configuration(&requests)?;
    Ok(true)
}
# let _ = make_stereo;
```

## Context menu extension

`context-menu.h`: the plugin's context menu items, and the host's.

A context menu is the menu a user opens on a plugin or on one of its parameters. CLAP lets each side
contribute items to the other's menu: the host asks the plugin for its items to add them to the host's
menu, and the plugin asks the host for its items to add them to the plugin's own menu. Both directions
build a menu through the same [`ContextMenuBuilder`] trait. On the plugin side the app implements the
builder and the plugin adds its items to it ([`PluginContextMenu::populate`]); on the host side the app
implements [`HostContextMenu`] and the binding hands it the plugin's own builder, wrapped as a
`&mut dyn ContextMenuBuilder`.

### Using it

The plugin's items, in the app's menu:

1. [`Plugin::context_menu`] gives the view on an
   [`Inactive`] or an [`Active`] plugin (`[main-thread]`),
   `None` when the plugin has no menu.
2. [`populate`](PluginContextMenu::populate) with a [`ContextMenuTarget`] ([`ContextMenuTarget::Global`] is the
   plugin as a whole) and an app builder: the plugin calls [`ContextMenuBuilder::add_item`] once per
   [`ContextMenuItem`], and [`supports`](ContextMenuBuilder::supports) to ask which kinds the app can
   show. Each entry carries an action id.
3. When the user picks an entry, [`perform`](PluginContextMenu::perform) with the same target and the
   entry's action id.

The host's items, in the plugin's menu: implement [`HostContextMenu`] and register it with
[`Host::with_context_menu`]. The plugin then calls the trait on
the main thread, inside its own call.

### What the host must do

Offering a [`HostContextMenu`] has no [`HostExtensions`] flag. The promise is
the trait's: [`populate`](HostContextMenu::populate) adds items through the builder it is given and returns
whether it did, [`perform`](HostContextMenu::perform) runs an action id that `populate` handed out,
[`can_popup`](HostContextMenu::can_popup) says whether the host shows a popup, and
[`popup`](HostContextMenu::popup) shows it.

### Errors

[`ErrorKind::Refused`] is the plugin returning false; [`ErrorKind::Malformed`] is a plugin with the
extension and no `populate` or `perform` function. A panic in the app's builder is caught, counted and
answered to the plugin as a refused item; it is no error of the call.

### Examples

Collect a plugin's items for one parameter:

```no_run
use tutti_clap::{ContextMenuBuilder, ContextMenuItem, ContextMenuItemKind, ContextMenuTarget};
use tutti_clap::{Inactive, Plugin};
use tutti_clap::tutti_param::ParamId;

#[derive(Default)]
struct Labels(Vec<String>);

impl ContextMenuBuilder for Labels {
    fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool {
        if let ContextMenuItem::Entry { label, .. } = item {
            self.0.push(label.to_owned());
        }
        true
    }
    fn supports(&self, kind: ContextMenuItemKind) -> bool {
        kind == ContextMenuItemKind::Entry
    }
}

fn entries(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_clap::Error> {
    let Some(mut menu) = plugin.context_menu() else { return Ok(Vec::new()) };
    let mut labels = Labels::default();
    menu.populate(ContextMenuTarget::Param(ParamId::new(0)), &mut labels)?;
    Ok(labels.0)
}
```

[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Gui extension

`gui.h`: a plugin's window, embedded in the host's or floating, and what the plugin asks of the host's.

A plugin with a gui draws its own window. The host either gives it a parent window to draw into
([`Embedding::Embedded`]) or lets the plugin open a window of its own ([`Embedding::Floating`]). The
plugin side is [`PluginGui`]; the host side is split by what the answer needs: `resize_hints_changed` and
`closed` are [`GuiNotices`] in [`Notices`]; `request_resize`, `request_show` and
`request_hide` answer, so they call the app's [`HostGui`], registered with
[`Host::with_gui`].

### Using it

Every call is `[main-thread]` and exists on an [`Inactive`] and an
[`Active`] plugin: a gui is independent of activation.

1. [`Plugin::gui`] gives the view, `None` when the plugin has no gui.
2. Pick an api and an embedding. [`is_api_supported`](PluginGui::is_api_supported) asks about one;
   [`preferred_api`](PluginGui::preferred_api) is the plugin's own hint, which the host need not honor.
   An embedded gui needs the [`WindowApi`] of the parent the host will give (`x11` on an X11 window, and
   so on); a floating gui may pass `None`.
3. [`create`](PluginGui::create) makes the gui's resources. Nothing is visible yet.
4. Embedded: [`set_scale`](PluginGui::set_scale) if the api uses physical sizes (not Cocoa, UIKit or
   webview), [`size`](PluginGui::size), and [`set_parent`](PluginGui::set_parent) with the host's window.
   Floating: [`set_transient`](PluginGui::set_transient) keeps the window above the host's, and
   [`suggest_title`](PluginGui::suggest_title) names it.
5. [`show`](PluginGui::show) and [`hide`](PluginGui::hide) toggle visibility; the resources stay.
6. An embedded window follows the host window's size: [`can_resize`](PluginGui::can_resize),
   [`resize_hints`](PluginGui::resize_hints) and [`adjust_size`](PluginGui::adjust_size) say what is
   allowed and [`set_size`](PluginGui::set_size) applies it.
7. [`destroy`](PluginGui::destroy) frees the resources and drops the window object the plugin was given.
   Dropping the [`Plugin`] destroys a gui that is still there, before the
   activation and the plugin, as CLAP orders it.

The view takes the window by value: [`set_parent`](PluginGui::set_parent) and
[`set_transient`](PluginGui::set_transient) want a `HasWindowHandle + 'static` and keep it alive until
`destroy` or the next call, because the plugin holds the native handle that long.

### What the host must do

Registering a [`HostGui`] with [`Host::with_gui`] offers `clap.gui` to the
plugins made with that host and promises these:

- Answer `request_resize` on the main thread: [`HostGui::request_resize`] returns true if the size is
  accepted (and the host then resizes its window; it need not call [`set_size`](PluginGui::set_size)),
  and [`request_show`](HostGui::request_show) and [`request_hide`](HostGui::request_hide) show or hide
  the host's frame around the gui.
- Read [`Notices::gui`] after a [`take_notices`](Plugin::take_notices):
  requests a plugin made off the main thread are recorded there as the last of each kind, and the
  app applies them on its own thread ([`set_size`](PluginGui::set_size) to revert a resize that cannot be
  satisfied). `closed` with [`was_destroyed`](GuiClosed::was_destroyed) set must be answered with
  [`destroy`](PluginGui::destroy).
- Re-read [`resize_hints`](PluginGui::resize_hints) after
  [`Changed::GUI_RESIZE_HINTS`].

### Errors

[`ErrorKind::InvalidInput`] is a call the typestate of the gui refuses without calling the plugin: a call
before `create`, a call that needs an embedded gui on a floating one (or the reverse), a second `create`,
a NUL in a name, a window of the wrong api. [`ErrorKind::Refused`] is the plugin returning false.
[`ErrorKind::Malformed`] is a function the plugin must have for the call and has not.

### Examples

Open an embedded gui in a host window, size it, and close it:

```no_run
use tutti_clap::{Embedding, GuiSize, WindowApi};
use tutti_clap::{Inactive, Plugin};
use tutti_clap::raw_window_handle::HasWindowHandle;

fn open(
    plugin: &mut Plugin<Inactive>,
    window: impl HasWindowHandle + 'static,
) -> Result<(), tutti_clap::Error> {
    let Some(mut gui) = plugin.gui() else { return Ok(()) };
    if !gui.is_api_supported(WindowApi::X11, Embedding::Embedded)? {
        return Ok(());
    }
    gui.create(Some(WindowApi::X11), Embedding::Embedded)?;
    let _ = gui.set_scale(1.0); // a plugin may ignore the scale: `Refused`
    gui.set_parent(window)?;
    if gui.can_resize()? {
        let wanted = gui.adjust_size(GuiSize::new(800, 600)).unwrap_or(GuiSize::new(800, 600));
        gui.set_size(wanted)?;
    }
    gui.show()?;
    assert!(gui.size().is_some());
    gui.destroy();
    Ok(())
}
```

[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Latency extension

`latency.h`: the latency a plugin adds.

A plugin that looks ahead or filters with delay reports how many frames its output lags its input, so the
host can delay the other signals to match (plugin delay compensation). The latency is fixed while the
plugin is active: the plugin may change it only inside `activate`.

### Using it

1. [`Plugin::latency`] exists on an [`Active`] plugin only
   (`[main-thread & (being-activated | active)]`); an inactive plugin has no accessor, so the call does
   not compile. `None` is a plugin without the extension: it adds no latency.
2. [`PluginLatency::get`] reads the frames as a [`Latency`], zero when the plugin has no `get`. With the
   `unstable-drafts` feature the view of a plugin whose background activation has succeeded has it too.

### What the host must do

A host that offers [`HostExtensions::LATENCY`] with
[`Host::with_extensions`] promises to re-read the latency after
[`Changed::LATENCY`] shows in
[`Notices::changed`] (the plugin says it from `activate`), and, if the
plugin is active, to restart it: the plugin asks with
[`Requests::RESTART`], after which the app deactivates the plugin and
activates it again, and reads the latency of the new activation.

### Examples

```no_run
use tutti_clap::{Active, Plugin};
use tutti_clap::tutti_units::Latency;

fn reported(plugin: &mut Plugin<Active>) -> Latency {
    plugin.latency().map_or(Latency::ZERO, |latency| latency.get())
}
```

[`Active`]: Active
[`Latency`]: tutti_units::Latency

## Note name extension

`note-name.h`: the names a plugin gives to notes, such as a drum map.

A drum machine or a sampler names its keys ("Kick", "Snare") and a host shows those names in its piano
roll or drum editor. A [`NoteName`] names a key on a note port and a channel; each of the three may be
"every" (`None`, CLAP's `-1`), so one entry can name a key on all channels.

### Using it

1. [`Plugin::note_name`] gives the view on an
   [`Inactive`] or an [`Active`] plugin
   (`[main-thread]`), `None` when the plugin has no note names.
2. [`note_names`](PluginNoteName::note_names) scans the names into owned [`NoteName`] copies, in index
   order. An item that breaks a rule is an `Err` and the scan goes on.

### What the host must do

A host that offers [`HostExtensions::NOTE_NAME`] with
[`Host::with_extensions`] promises to scan the names again after
[`Changed::NOTE_NAME`] shows in
[`Notices::changed`].

### Errors

A scan item is an [`ErrorKind::Malformed`] error when the plugin breaks a
rule of the header; see [`note_names`](PluginNoteName::note_names).

### Examples

The name of key 36 on any channel of port 0:

```no_run
use tutti_clap::PortIndex;
use tutti_clap::{Inactive, Plugin};
use tutti_clap::tutti_midi1::channel_voice::NoteNumber;

fn kick(plugin: &mut Plugin<Inactive>) -> Result<Option<String>, tutti_clap::Error> {
    let Some(names) = plugin.note_name() else { return Ok(None) };
    let key = NoteNumber::new(36);
    for name in names.note_names() {
        let name = name?;
        if name.key == key && name.port.is_none_or(|port| Some(port) == PortIndex::new(0)) {
            return Ok(Some(name.name));
        }
    }
    Ok(None)
}
```

## Note ports extension

`note-ports.h`: the note ports a plugin describes, and the dialects a host sends.

A note port is where a plugin takes notes in (an instrument) or gives them out (a note effect, an
arpeggiator). Each port speaks one or more [dialects](NoteDialects): CLAP's own note events, MIDI 1.0, MIDI
with MPE, or MIDI 2.0, and prefers one. The events themselves go through [`process`](#process) and
[`events`](#events); this module says which ports exist and what they understand.

### Reading the ports

1. [`Plugin::note_ports`] answers `None` when the plugin has no note
   ports. [`ports`](PluginNotePorts::ports) walks one [`Direction`] in index order and
   [`port`](PluginNotePorts::port) reads one port; both copy. The index is the port number events name.
2. Send a port the events of a dialect in [`NotePortInfo::supported_dialects`]; the
   [`preferred_dialect`](NotePortInfo::preferred_dialect) is the one the plugin likes best.

The scan belongs to a deactivated plugin ("the note ports scan has to be done while the plugin is
deactivated", note-ports.h), but the plugin may rescan its port names while it is active
([`NotePortsRescan::NAMES`]), so the reads exist on the view of an [`Inactive`] and of an
[`Active`] plugin. Every call is `[main-thread]`; the view is `!Send`.

### The host's side

The plugin asks which dialects the host sends, and tells the host its ports changed. Both exist only when the
app offers them with [`Host::with_note_ports`], which takes the
[`NoteDialects`] the app can send: `supported_dialects` answers with exactly that set. When
[`Notices::note_ports`] is not empty after
[`Plugin::take_notices`], read the ports again: for
[`NAMES`](NotePortsRescan::NAMES) alone on the live plugin, for [`ALL`](NotePortsRescan::ALL)
[deactivate](Plugin::deactivate) the plugin, read, and activate it again. The flags come as
the plugin sent them.

### Errors

[`ErrorKind::Malformed`] is a plugin that breaks the header: a port id of
`CLAP_INVALID_ID`, a preferred dialect that is not exactly one dialect, a name that is not UTF-8, a missing
`get`, or no port for an index below `count`.

### Examples

```no_run
use tutti_clap::Direction;
use tutti_clap::NoteDialects;
use tutti_clap::{Inactive, Plugin};

/// The indices of the input ports that take MIDI 1.0.
fn midi_inputs(plugin: &mut Plugin<Inactive>) -> Result<Vec<usize>, tutti_clap::Error> {
    let Some(ports) = plugin.note_ports() else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for (index, port) in ports.ports(Direction::Input).enumerate() {
        if port?.supported_dialects.contains(NoteDialects::MIDI) {
            found.push(index);
        }
    }
    Ok(found)
}
# let _ = midi_inputs;
```

## Param indication extension

`param-indication.h`: a small colour-based indication the host asks a plugin to show on a parameter.

A host that maps a hardware controller to a parameter, or automates one, tells the plugin so that the
plugin's gui can mark the control: a colour highlight, a small label naming the controller, a tooltip,
and an automation state ([`AutomationState`]). The plugin only shows them; indications are not saved in
its state and are off by default (param-indication.h). The extension flows from the host to the plugin,
so it has no [`HostExtensions`] flag and no notice to act on.

### Using it

1. [`Plugin::param_indication`] gives the view on an
   [`Inactive`] or an [`Active`] plugin (`[main-thread]`),
   `None` when the plugin has no such hook. The stable id and its `_COMPAT` id answer to the same view.
2. [`set_mapping`](PluginParamIndication::set_mapping) when the user maps or unmaps a controller to a
   parameter of the plugin ([`ParamId`]).
3. [`set_automation`](PluginParamIndication::set_automation) when the automation state of a parameter
   changes.

Both calls are fire-and-forget: the plugin does not answer. A plugin that has the extension but not the
function a call needs is an [`ErrorKind::Malformed`] error.

### Examples

Show that a parameter is mapped to a controller and is being recorded:

```no_run
use tutti_clap::AutomationState;
use tutti_clap::{Inactive, Plugin};
use tutti_clap::rgb::RGBA8;
use tutti_clap::tutti_param::ParamId;

fn indicate(plugin: &mut Plugin<Inactive>, id: ParamId) -> Result<(), tutti_clap::Error> {
    let Some(indication) = plugin.param_indication() else { return Ok(()) };
    let red = RGBA8 { r: 255, g: 0, b: 0, a: 255 };
    indication.set_mapping(id, true, Some(red), Some("CC 7"), Some("Mapped to the volume knob"))?;
    indication.set_automation(id, AutomationState::Recording, Some(red))
}
```

## Params extension

`params.h`: a plugin's parameters, and what it tells the host about them.

A CLAP plugin publishes its parameters as a list of [`ParamInfo`] records addressed by a stable
[`ParamId`], each with a plain value in `[min_value, max_value]`. The extension has three parts: the
reads of the list, of a value and of its text; `flush`, which moves parameter events through a plugin that
is not processing; and the notices the plugin sends the host when its list or values change.

### Using it

1. [`Plugin::params`] gives the view, `None` when the plugin has no
   parameters. It exists on an [`Inactive`] plugin and on an [`Active`] one; the audio thread's view
   ([`AudioThread::params`]) is the [`Audio`] context.
2. [`iter`](PluginParams::iter) scans the list into owned [`ParamInfo`] copies, in index order. A
   parameter that breaks a rule is an `Err` item and the scan goes on. Keep the [`ParamInfo::cookie`] with
   the id: a [`ParamValue`] sent back with
   [`with_cookie`](ParamValue::with_cookie) lets the plugin skip its lookup.
3. [`value`](PluginParams::value) reads the plugin's current plain value, and
   [`value_to_text`](PluginParams::value_to_text) and [`text_to_value`](PluginParams::text_to_value)
   convert between a value and the text the plugin shows for it.
4. A value is written by sending a [`ParamValue`] event: with `process` while
   the plugin is active, or with `flush` while it is not (or from the audio thread between blocks).

The reads are `[main-thread]` and exist on both main-thread contexts. `flush` is
`[active ? audio-thread : main-thread]`: the [`Inactive`] view and the [`Audio`] view have it, the
[`Active`] main-thread view does not, so a flush of an active plugin from the main thread does not
compile.

### What the host must do

A host that offers [`HostExtensions::PARAMS`] with
[`Host::with_extensions`] promises the plugin three things:

- After [`Notices::params`] is not empty (read with
  [`Plugin::take_notices`]), re-read what it names:
  [`ParamRescan::VALUES`] the values, [`ParamRescan::TEXT`] the texts, [`ParamRescan::INFO`] the
  [`ParamInfo`] records. [`ParamRescan::ALL`] invalidates everything the app holds, every
  [`Cookie`] included: scan the list again and replace the stored cookies. A cookie issued before an
  `ALL` is passed to the plugin as null, which is always safe, so a stale one costs a lookup and
  nothing else.
- Clear what a [`HostEvent::ParamsClear`] names (the automation or
  the modulation the app holds for the parameter), read with
  [`Plugin::host_events`].
- Schedule a flush after [`Requests::PARAMS_FLUSH`]: call `flush`
  on the plugin's parameters while it is inactive, or run `process` while it is active, so the events the
  plugin wants to push reach the app.

The events a flush produces land in the caller's [`OutEvents`]; what `output` refuses is counted in
[`Counts::flush_events_lost`] (inactive) or
[`ProcessorCounts::events_lost`] (audio).

### Errors

[`ErrorKind::Malformed`] is the plugin's fault: a scan item whose record breaks a params.h rule, or a
call the plugin has no function for. [`ErrorKind::Refused`] is the plugin answering false. [`ErrorKind::InvalidInput`] is the caller's: a NUL in text, or
an input event the binding cannot encode (too many events for the flush capacity, a raw event of the
core space, a value outside CLAP's range).

### Examples

Scan the parameters, read each value and its text, then set one through an inactive flush:

```no_run
use tutti_clap::{Event, EventBody, ParamValue};
use tutti_clap::{Inactive, Plugin};
use tutti_clap::EventCapacity;
use tutti_clap::OutEvents;
use tutti_clap::tutti_events::{Events, Timed};
use tutti_clap::tutti_units::Samples;

fn demo(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    let Some(mut params) = plugin.params() else { return Ok(()) };
    let list: Vec<_> = params.iter().collect::<Result<_, _>>()?;
    for info in &list {
        let value = params.value(info.id)?;
        let shown = params.value_to_text(info.id, value).ok();
        println!("{}: {value} ({shown:?})", info.name);
    }
    if let Some(first) = list.first() {
        let set = ParamValue::new(first.id, first.default_value).with_cookie(first.cookie);
        let event = Timed::new(Samples::new(0), Event::from(set));
        let mut out = OutEvents::with_capacity(EventCapacity::new(16, 0));
        params.flush(Events::new(&[event], Samples::new(1)).unwrap(), &mut out)?;
        assert_eq!(params.value(first.id)?, first.default_value);
    }
    Ok(())
}
```

[`Active`]: Active
[`Cookie`]: Cookie
[`EventCapacity`]: EventCapacity
[`OutEvents`]: OutEvents
[`ErrorKind::Malformed`]: ErrorKind::Malformed
[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput

## Preset load extension

`preset-load.h`: loading a preset the preset discovery found.

The preset discovery factory ([`factory::preset_discovery`](#preset-discovery-factory)) lists
presets with a location and, for a container file, a load key. This extension is how the host tells a
plugin to load one of them: the plugin reads the preset in its own format, so the host needs no parser.

### Using it

1. [`Plugin::preset_load`] gives the view on an
   [`Inactive`] or an [`Active`] plugin
   (`[main-thread]`), `None` when the plugin cannot load presets. The stable id and its `_COMPAT` id answer
   to the same view.
2. [`from_location`](PluginPresetLoad::from_location) with a [`PresetLocation`] (a file path, or
   [`Plugin`](PresetLocation::Plugin) for a preset the plugin holds itself) and the `load_key` that
   discovery gave for a container file.

### What the host must do

A host that offers [`HostExtensions::PRESET_LOAD`] with
[`Host::with_extensions`] promises to read these from
[`Plugin::host_events`]:

- [`HostEvent::PresetError`]: the plugin could not load a preset,
  with the OS error and a message when it gave them. The app reports it to the user; `from_location`
  also returns [`ErrorKind::Refused`] for the same failure.
- [`HostEvent::PresetLoaded`]: the plugin loaded a preset by itself
  (the user picked one in its gui), so the app updates its own preset browser. Both events carry a
  [`PresetLocationOwned`].

### Errors

[`ErrorKind::InvalidInput`] is a NUL in the path or the key (or a path that is not UTF-8, off unix);
[`ErrorKind::Refused`] is the plugin returning false; [`ErrorKind::Malformed`] is a plugin with the
extension and no `from_location`.

### Examples

Load a preset file:

```no_run
use std::path::Path;
use tutti_clap::PresetLocation;
use tutti_clap::{Inactive, Plugin};

fn load(plugin: &mut Plugin<Inactive>, path: &Path) -> Result<bool, tutti_clap::Error> {
    let Some(presets) = plugin.preset_load() else { return Ok(false) };
    presets.from_location(PresetLocation::File(path), None)?;
    Ok(true)
}
```

[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Remote controls extension

`remote-controls.h`: pages of eight parameters for a hardware controller.

A plugin groups its most useful parameters into pages of [`REMOTE_CONTROLS_PER_PAGE`] controls, so a hardware
controller with eight knobs can map to a page at a time. Pages are in sections and may be specific to the
loaded preset ([`RemoteControlsPage::is_for_preset`]).

### Using it

1. [`Plugin::remote_controls`] gives the view on an
   [`Inactive`] or an [`Active`] plugin
   (`[main-thread]`), `None` when the plugin has none. The stable id and its `_COMPAT` id answer to the
   same view.
2. [`pages`](PluginRemoteControls::pages) scans the pages into owned [`RemoteControlsPage`] copies, in
   index order. A control with no parameter is `None` in [`param_ids`](RemoteControlsPage::param_ids);
   the others name a parameter of [`params`](#params-extension).

### What the host must do

A host that offers [`HostExtensions::REMOTE_CONTROLS`] with
[`Host::with_extensions`] promises two things:

- Scan [`pages`](PluginRemoteControls::pages) again after
  [`Changed::REMOTE_CONTROLS`] shows in
  [`Notices::changed`].
- Show the page [`Notices::suggest_page`] names, the last one the
  plugin suggested because it is what the user is editing in its gui. A suggestion of `CLAP_INVALID_ID` is
  not a page and is dropped by the binding.

### Errors

A scan item is an [`ErrorKind::Malformed`] error when the plugin breaks a
rule of the header; the scan goes on with the next page.

### Examples

List the pages with the parameters they map:

```no_run
use tutti_clap::{Inactive, Plugin};

fn pages(plugin: &mut Plugin<Inactive>) -> Result<Vec<(String, usize)>, tutti_clap::Error> {
    let Some(remote) = plugin.remote_controls() else { return Ok(Vec::new()) };
    remote
        .pages()
        .map(|page| page.map(|p| (p.page_name, p.param_ids.iter().flatten().count())))
        .collect()
}
```

## Render extension

`render.h`: whether a plugin has realtime pressure.

A plugin may use a costlier algorithm when it is not rendering in real time: a bounce to disk, say. The
host tells it which mode it is in with [`RenderMode`], and asks whether the plugin must run in real time
whatever the host does (a plugin that proxies a hardware device cannot be rendered faster than the device
runs). The extension is the host's to call; it has no [`HostExtensions`]
flag and raises no notice.

### Using it

1. [`Plugin::render`] gives the view on an
   [`Inactive`] or an [`Active`] plugin
   (`[main-thread]`), `None` when the plugin has no render hook. The audio thread has no view.
2. [`has_hard_realtime_requirement`](PluginRender::has_hard_realtime_requirement) says whether an offline
   render is allowed at all.
3. [`set`](PluginRender::set) with [`RenderMode::Offline`] before an offline render and
   [`RenderMode::Realtime`] after it. The default is realtime.

### Errors

[`ErrorKind::Refused`] is the plugin declining the mode (a plugin with a hard realtime requirement
refuses [`RenderMode::Offline`]); [`ErrorKind::Malformed`] is a plugin with the extension and no `set`.

### Examples

Switch a plugin to offline rendering when it allows it:

```no_run
use tutti_clap::RenderMode;
use tutti_clap::{Inactive, Plugin};

fn go_offline(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_clap::Error> {
    let Some(render) = plugin.render() else { return Ok(true) };
    if render.has_hard_realtime_requirement() {
        return Ok(false);
    }
    render.set(RenderMode::Offline)?;
    Ok(true)
}
```

[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## State extension

`state.h`: a plugin's state, saved into any [`Write`](std::io::Write) and loaded from any [`Read`](std::io::Read).

The state is the plugin's own opaque bytes: everything the plugin needs to come back as it was, including
parameter values that are not automation. A host stores the bytes in a project, a preset or a clone; the
binding never looks inside them. [`state_context`](#state-context-extension) is the same save and load
with a purpose named.

### Using it

1. [`Plugin::state`] gives the view, `None` when the plugin has no
   state. It exists on an [`Inactive`] and on an
   [`Active`] plugin, and on the main thread only (every view is `!Send`).
2. [`save`](PluginState::save) writes the state into any [`Write`](std::io::Write): a `Vec<u8>`, a file, a
   compressor. The call returns when the plugin has written all of it.
3. [`load`](PluginState::load) reads a state back from any [`Read`](std::io::Read). The plugin reads until it has what
   it needs, so a reader that holds more than one state is left positioned after the plugin's part, and a
   reader that ends early is a failure of the plugin's `load`.

A plugin that is loading a state may change its parameters, latency or tail: after `load`, take
[`Plugin::take_notices`] and read what it names.

### What the host must do

A host that offers [`HostExtensions::STATE`] with
[`Host::with_extensions`] promises to save the plugin's state again after
[`Changed::STATE_DIRTY`] shows in
[`Notices::changed`] (the plugin called `mark_dirty`): it marks its
project as modified, or saves at once.

### The stream

The plugin writes and reads through CLAP's streams, which the binding backs with the caller's value: a
stream call may transfer fewer bytes than asked (CLAP's streams are partial, stream.h) and the plugin
loops. A Rust I/O error becomes CLAP's `-1` and is kept as the [`Error`]'s
[source](std::error::Error::source); after one, the stream answers `-1` without reaching the value again.
A panic in the `Write` or `Read` is caught, answers `-1` and ends the stream.

Every `-1` is a failure of the operation, even if the plugin then returns true. The stream is valid only
during the plugin's `save` or `load` call (stream.h gives it no longer lifetime) and only on the main
thread: a plugin that uses it from another thread, passes it a null buffer or re-enters it from inside
the writer or the reader is at fault, and the call is an [`ErrorKind::Malformed`] error. A plugin that
keeps the stream past the call has a dangling pointer that the binding cannot detect. The `Read` is
given zeroed buffers of at most 64 KiB, never the plugin's uninitialised memory.

### Errors

Both calls fail with the same kinds, listed at [`save`](PluginState::save): [`ErrorKind::Io`] and
[`ErrorKind::Panicked`] are the caller's reader or writer, [`ErrorKind::Refused`] and
[`ErrorKind::Malformed`] the plugin's.

### Examples

Save the state, then load it back into the same plugin:

```no_run
use tutti_clap::{Inactive, Plugin};

fn roundtrip(plugin: &mut Plugin<Inactive>) -> Result<Vec<u8>, tutti_clap::Error> {
    let Some(state) = plugin.state() else { return Ok(Vec::new()) };
    let mut bytes = Vec::new();
    state.save(&mut bytes)?;
    state.load(bytes.as_slice())?;
    // A second save of the restored plugin writes a state the plugin accepts again.
    let mut again = Vec::new();
    state.save(&mut again)?;
    assert!(!again.is_empty());
    Ok(bytes)
}
```

## State context extension

`state-context.h`: the plugin state saved and loaded for a purpose.

A plugin may keep less in a preset than in a project, and more when it is duplicated: it asks what the
state is for. [`StateContext`] names the purpose (a preset, a duplicate of the instance, a project) and
[`PluginStateContext`] saves and loads like [`PluginState`], which the
module docs of [`state`](#state-extension) describe: the same streams, the same thread rule, the same
errors.

### Using it

1. [`Plugin::state_context`] gives the view on an inactive or an
   active plugin, `None` when the plugin has no `clap.state-context/2`. A plugin that has it has `state`
   too (state-context.h), so an app may fall back to [`Plugin::state`].
2. [`save`](PluginStateContext::save) and [`load`](PluginStateContext::load) take the context beside the
   stream. A state saved for one context loads for another, or through `state`.

The host duty of [`HostExtensions::STATE`] (save again after
[`Changed::STATE_DIRTY`]) is the one of `state`.

### Errors

The kinds are [`PluginState::save`]'s.

### Examples

Duplicate a plugin's state for a second instance:

```no_run
use tutti_clap::StateContext;
use tutti_clap::{Inactive, Plugin};

fn duplicate(from: &mut Plugin<Inactive>, to: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    let (Some(source), Some(target)) = (from.state_context(), to.state_context()) else {
        return Ok(());
    };
    let mut bytes = Vec::new();
    source.save(&mut bytes, StateContext::ForDuplicate)?;
    target.load(bytes.as_slice(), StateContext::ForDuplicate)
}
```

## Surround extension

`surround.h`: the channel map of a surround port.

A port of type [`PortType::Surround`] says only how many channels it has; this extension says which speaker
each channel feeds. A channel is a [`SurroundChannel`] (`CLAP_SURROUND_FL`, `..._LFE`, ...), a set of them is
a [`ChannelMask`], and a port's channel map is one id per channel, in the order the buffer holds them.
[`speaker_arrangement`] turns a map into a [`SpeakerArrangement`](tutti_buffers::SpeakerArrangement).

### Using it

1. [`Plugin::audio_ports`] finds the ports whose type is
   [`PortType::Surround`]; the channel count is there.
2. [`Plugin::surround`] answers `None` when the plugin has no surround
   extension. [`is_channel_mask_supported`](PluginSurround::is_channel_mask_supported) asks whether the
   plugin takes a set of channels, which an app does before it builds a track for the plugin.
3. [`channel_map`](PluginSurround::channel_map) fills a buffer with the ids of one port's channels.

Both calls are `[main-thread]`, and the view exists for an [`Inactive`] and an
[`Active`] plugin: surround.h states no `!active` rule for them. To change a port's
channels, use [`configurable_audio_ports`](#configurable-audio-ports-extension) with
[`PortDetails::Surround`], which takes a
channel map.

### The host's side

A plugin tells the host its channel map changed with `clap_host_surround::changed`. The app offers it with
[`Host::with_extensions`] and [`HostExtensions::SURROUND`]; the plugin is deactivated when
it calls. The app's duty is to read the channel maps again when [`Notices::changed`] holds
[`Changed::SURROUND`], and [deactivate](Plugin::deactivate) and activate the plugin if it
uses the new layout.

[`HostExtensions::SURROUND`]: HostExtensions::SURROUND
[`Notices::changed`]: Notices::changed
[`Changed::SURROUND`]: Changed::SURROUND
[`PortType::Surround`]: PortType::Surround

### Examples

```no_run
use tutti_clap::Direction;
use tutti_clap::speaker_arrangement;
use tutti_clap::{Inactive, Plugin};
use tutti_buffers::SpeakerArrangement;

/// The speaker arrangement of the first output port, when the plugin says one.
fn output_arrangement(
    plugin: &mut Plugin<Inactive>,
) -> Result<Option<SpeakerArrangement>, tutti_clap::Error> {
    let Some(surround) = plugin.surround() else {
        return Ok(None);
    };
    let mut map = [0u8; 32];
    let stored = surround.channel_map(Direction::Output, 0, &mut map)?;
    Ok(speaker_arrangement(&map[..stored]))
}
# let _ = output_arrangement;
```

## Tail extension

`tail.h`: how long a plugin goes on sounding after its input stops.

A reverb or a delay rings out after its input goes silent. The host asks the plugin for that tail to know
when it can stop processing a silent plugin. CLAP counts it in frames; [`tail_from_raw`] turns the count into
a [`Tail`](tutti_units::Tail): 0 is [`Tail::None`](tutti_units::Tail::None), a count of `i32::MAX` or more is [`Tail::Unbounded`](tutti_units::Tail::Unbounded), anything else is
[`Tail::Finite`](tutti_units::Tail::Finite).

### Using it

1. [`Plugin::tail`] (an [`Inactive`] or
   [`Active`] plugin, `[main-thread]`) or
   [`AudioThread::tail`] (the [`Audio`] context,
   `[audio-thread]`) gives the view. `None` is a plugin with no tail extension: it says nothing about one,
   and a host that must pick reads that as [`Tail::None`](tutti_units::Tail::None).
2. [`PluginTail::get`] reads the tail, [`Tail::None`](tutti_units::Tail::None) when the plugin has no `get`.

### What the host must do

A host that offers [`HostExtensions::TAIL`] with
[`Host::with_extensions`] promises to read the tail again after
[`Changed::TAIL`] shows in [`Notices::changed`].
The plugin may raise it from `process`, so the notice is taken on the main thread after the block, and
the tail it names is read with [`get`](PluginTail::get) there.

### Examples

```no_run
use tutti_clap::{Active, Plugin};
use tutti_clap::tutti_units::Tail;

fn ringing_out(plugin: &mut Plugin<Active>) -> bool {
    plugin.tail().map_or(false, |tail| tail.get() != Tail::None)
}
```

## Thread pool extension

`thread-pool.h`: the host's threads running a plugin's tasks during `process`.

A plugin that can split its work into independent tasks asks the host to run them on the host's own
threads, so it does not start threads of its own. This extension is host-side only: the app implements
[`HostThreadPool`] and registers it with [`Host::with_thread_pool`].
The plugin's side, `exec`, is called by the binding inside the host's `request_exec`; the crate has no
public view of it.

### Using it

1. Implement [`HostThreadPool::request_exec`]: run `task(i)` for each `i` in `0..tasks`, on any of the app's
   threads, and return when all of them have returned.
2. Register the pool with [`Host::with_thread_pool`] before the plugins
   are made. A plugin that asks for tasks from `process` then calls the pool on the audio thread.

### What the host must do

There is no [`HostExtensions`] flag and nothing to re-read: the duty is the
trait's. The pool runs on the audio thread, so it takes no lock, allocates nothing and waits only on the
hand-off to its own threads (thread-pool.h warns that a pool may break hard real-time rules). The binding
answers the plugin `false`, without calling the pool, when the calling thread does not hold the plugin's
audio-thread role, when another `request_exec` of the plugin is running, or when the call comes from one of
its own tasks.

### Examples

A pool that runs the tasks on the calling thread:

```
use tutti_clap::HostThreadPool;
use tutti_clap::Host;
use tutti_clap::InstanceId;
use tutti_clap::tutti_rt_main_thread::MainThreadMarker;

struct Inline;

impl HostThreadPool for Inline {
    fn request_exec(&self, _plugin: InstanceId, tasks: u32, task: &(dyn Fn(u32) + Sync)) -> bool {
        (0..tasks).for_each(task);
        true
    }
}

// SAFETY: this example's thread stands in for the main thread.
let main = unsafe { MainThreadMarker::new_unchecked() };
let host = Host::new(main, "my-host", "0.1")
    .expect("a host with plain strings")
    .with_thread_pool(Inline);
# let _ = host;
```

## Timer support extension

`timer-support.h`: periodic timers a plugin registers with the host.

The binding keeps the registrations ([`Plugin::timers`]) and raises
[`Changed::TIMERS`] when they change; it never runs a timer. The app
schedules them and calls [`PluginTimerSupport::on_timer`] when one is due.

A plugin that needs periodic work on the main thread (a gui animation, a polling check) asks the host
for a periodic callback. The binding answers the plugin's `register_timer`
with a fresh [`Id`] and stores a [`Timer`]; `unregister_timer` removes it.

### Using it

1. Offer [`HostExtensions::TIMER_SUPPORT`] with
   [`Host::with_extensions`].
2. After [`Changed::TIMERS`] shows in
   [`Notices::changed`], read [`Plugin::timers`]
   and (re)schedule each [`Timer`] on the app's event loop with its period.
3. When a timer is due, call [`PluginTimerSupport::on_timer`] with its id, on the main thread. Get the
   view from [`Plugin::timer_support`]; it exists on an
   [`Inactive`] and an [`Active`] plugin.

### What the host must do

The flag promises the plugin its timers run: the app honors the registered periods (a host may raise a
period it finds too short, which CLAP allows; the binding keeps the period the plugin asked for) and drops
the schedule of a timer that is no longer listed. A registration with a period of 0 is refused when the
plugin makes it.

The [`Timers`] guard holds the table: drop it before calling into the plugin, as the borrow checker
requires. While it lives the plugin's `register_timer` and `unregister_timer` are refused, and so is every
other main-thread host call that needs the same state (`track_info.get`, the mini-curve hints, any
command a plugin queues, the descriptor registrations); each is counted in
[`Counts::busy_calls`].

### Examples

Fire every registered timer once:

```no_run
use tutti_clap::{Inactive, Plugin};

fn fire_all(plugin: &mut Plugin<Inactive>) {
    let due: Vec<_> = plugin.timers().iter().map(|timer| timer.id).collect();
    if let Some(mut support) = plugin.timer_support() {
        for id in due {
            support.on_timer(id);
        }
    }
}
```

[`Id`]: Id

## Track info extension

`track-info.h`: what the host says about the track a plugin is on.

The plugin reads it from the host (`clap_host_track_info::get`), which the binding answers from
the [`TrackInfo`] the app gave: with
[`create_plugin_with_track_info`](PluginFactory::create_plugin_with_track_info) and later
[`Plugin::update_track_info`].

A plugin on a bus, a return or the master initializes differently from one on an instrument track, and a
gui may show the track's name and colour. The host owns that information, so the binding keeps one
[`TrackInfo`] per plugin and answers the plugin's reads with it.

### Using it

1. Build a [`TrackInfo`] with its `with_*` methods: each field is one of CLAP's `HAS_*` flags, so a field
   left unset is a fact the host does not give.
2. Pass it to [`create_plugin_with_track_info`](PluginFactory::create_plugin_with_track_info) when the
   plugin is made; [`create_plugin`](PluginFactory::create_plugin) makes a plugin that has no track.
3. When the track changes (renamed, recoloured, moved to another kind),
   [`Plugin::update_track_info`] stores the new value and then
   tells the plugin ([`PluginTrackInfo::changed`]); the plugin reads the new info from the host. `None`
   says the plugin is on no track.

### What the host must do

The flag [`HostExtensions::TRACK_INFO`] offers
`clap.track-info/1` to the plugin; its promise is that the app keeps the stored info true, by calling
`update_track_info` whenever the track changes. There is nothing to re-read: the plugin's `changed` is
not a notice, since the host is the one who knows.

### Errors

[`ErrorKind::InvalidInput`], and nothing stored, for a name that holds a NUL or is 256 bytes or more, or a
port type that holds a NUL: from
[`create_plugin_with_track_info`](PluginFactory::create_plugin_with_track_info) and from
`update_track_info`.

### Examples

Tell a plugin it moved to a bus track:

```no_run
use tutti_clap::PortType;
use tutti_clap::{TrackFlags, TrackInfo};
use tutti_clap::{Inactive, Plugin};
use tutti_clap::rgb::RGBA8;
use tutti_clap::tutti_buffers::ChannelCount;

fn move_to_bus(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    let bus = TrackInfo::default()
        .with_name("Drum bus")
        .with_color(RGBA8 { r: 200, g: 80, b: 40, a: 255 })
        .with_audio(ChannelCount::STEREO, Some(PortType::Stereo))
        .with_flags(TrackFlags::BUS);
    plugin.update_track_info(Some(bus))
}
```

[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput

## Voice info extension

`voice-info.h`: how many voices a synthesizer has.

A host that maps modulation to a polyphonic synthesizer needs to know how many voices there are and
whether notes may overlap on one key. The plugin reports a [`VoiceInfo`]: the voices the current patch can
use, the voices allocated, and the [`VoiceInfoFlags`].

### Using it

1. [`Plugin::voice_info`] exists on an [`Active`] plugin only
   (`[main-thread & active]`); an inactive plugin has no accessor, so the call does not compile. `None`
   is a plugin without the extension.
2. [`PluginVoiceInfo::get`] reads the [`VoiceInfo`], `None` when the plugin has none to give or gives one
   that breaks `1 <= voice_count <= voice_capacity`.

### What the host must do

A host that offers [`HostExtensions::VOICE_INFO`] with
[`Host::with_extensions`] promises to read the voice info again after
[`Changed::VOICE_INFO`] shows in
[`Notices::changed`], and to use it to send overlapping `NOTE_ON` events
only when [`SUPPORTS_OVERLAPPING_NOTES`](VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES) is set.

### Examples

```no_run
use tutti_clap::VoiceInfoFlags;
use tutti_clap::{Active, Plugin};

fn may_overlap(plugin: &mut Plugin<Active>) -> bool {
    plugin
        .voice_info()
        .and_then(|voices| voices.get())
        .is_some_and(|info| info.flags.contains(VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES))
}
```

[`Active`]: Active

[`ParamId`]: tutti_param::ParamId

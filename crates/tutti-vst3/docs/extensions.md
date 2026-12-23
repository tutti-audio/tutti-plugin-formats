# Reference: the extensions

## Extensions

The plugin's interfaces beyond the component: one section per header, one view type per interface family.

A view is borrowed from a [`Plugin`] (`plugin.params()`, `plugin.state()`,
`plugin.messaging()`), is `!Send` and `!Sync`, and carries the plugin's typestate as its context `C`
([`Inactive`], [`SetUp`] or
[`Active`]). Every controller call is `[UI-thread]` in the headers, and the view
stays on the thread of the plugin it came from.

The headers annotate each controller interface "Initialized", "Connected" or both. A plugin made by
[`Factory::create_plugin`] is initialized and connected, and the
connection persists through activation, so every view is offered in every state.

Three rules hold for every view:

- **A table is an iterator of `Result`s.** A count and an index pair (parameters, units, program lists,
  programs) is read as an iterator that knows its length. Each item is an owned `Result`, asked for when the
  iterator reaches it: an item that breaks a rule or that the plugin declines is that item's `Err` and the
  walk goes on to the next index. A count that is negative or above the cap (1,048,576, 2^20) is one `Err` item
  and the end of the walk.
- **An answer is checked, never repaired.** A value outside its range, a text that is not text or a record that
  breaks the header is [`ErrorKind::Malformed`]; the app's own bad argument is
  [`ErrorKind::InvalidInput`] and the plugin is not called.
- **An object lent to the plugin is parked, never freed.** The streams of a state, a message, an attribute
  list and the lists of a process block are lent for a call and inert afterwards; a plugin may still hold
  one, so it is kept while the module lives ([`Counts::parked_objects`]).

- [`controller`](#controller): `IEditController`, `IEditController2`, `IEditControllerHostEditing`: the parameters;
- [`state`](#state): the component's and the controller's state;
- [`messaging`](#messaging): `IMessage`, `IAttributeList` and `IConnectionPoint`;
- [`gui`](#gui): the editor, `IPlugView` and its frame;
- [`context_menu`](#context-menu): `IContextMenu`, the menu a plugin asks the host for;
- `run_loop` (Linux only): `Linux::IRunLoop`, the timers and descriptors a plugin asks the host to run;
- [`unit`](#unit): `IUnitInfo`, `IProgramListData`, `IUnitData`: the units, the program lists and their data;
- [`note_expression`](#note-expression): `INoteExpressionController`, `IKeyswitchController`,
  `INoteExpressionPhysicalUIMapping`;
- [`midi_mapping`](#midi-mapping): `IMidiMapping`, `IMidiMapping2`, `IMidiLearn`, `IMidiLearn2`;
- [`channel_context`](#channel-context): `IInfoListener`; [`representation`](#representation): `IXmlRepresentationController`;
  [`automation_state`](#automation-state): `IAutomationState`; [`prefetch`](#prefetch): `IPrefetchableSupport`; [`param_names`](#param-names):
  `IParameterFunctionName` and `IRemapParamID`.
- [`data_exchange`](#data-exchange): `IDataExchangeHandler` and `IDataExchangeReceiver`: the blocks a plugin's processor sends its
  controller, and the app's part in delivering them.

## Automation state

`IAutomationState` (`ivstautomationstate.h`): what the host tells the plugin about the automation it is
playing back or recording.

[`PluginAutomationState::set`] tells the plugin whether the host is reading, writing or both (the plugin
may show it).

### Errors

The kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) for an answer other than
`kResultOk`; the error is "set the automation state".

### Examples

```no_run
use tutti_vst3::AutomationState;
use tutti_vst3::{Inactive, Plugin};

fn recording(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
    if let Some(mut state) = plugin.automation_state() {
        state.set(AutomationState::READ | AutomationState::WRITE)?;
    }
    Ok(())
}
# let _ = recording;
```

[`ErrorKind::Refused`]: ErrorKind::Refused

## Channel context

`IInfoListener` (`ivstchannelcontextinfo.h`): the host tells a plugin where it sits: the mixer channel's name,
color and number.

A plugin that implements the interface wants to know, for example, that it is on the channel "Lead Vocal" so
that it can show it in its title. The host calls [`PluginChannelContext::set`] for every change of the
channel (a new name, a new color, a new index), and gives the whole context each time: a field that is `None`
is not in the list.

The list is an `IAttributeList` the binding builds and lends for the call. It owns its data and borrows
nothing from the app, so a plugin that keeps it (the header invites it: "do not forget to call addRef () if
you want to keep this list") goes on reading what the call gave it. A list the plugin holds is parked and
never freed while the module lives (nor taken back or changed); one it let go is parked inert and armed
again by the next context, so a plugin that keeps nothing costs one list.

### Examples

```no_run
use tutti_vst3::ChannelContext;
use tutti_vst3::{Inactive, Plugin};

fn name_the_channel(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
    if let Some(mut context) = plugin.channel_context() {
        context.set(&ChannelContext::new().with_name("Lead Vocal"))?;
    }
    Ok(())
}
# let _ = name_the_channel;
```

### Errors

[`ErrorKind::InvalidInput`], without calling the plugin, for a text with a NUL; for an answer other than
`kResultOk` the kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`; see
[`Error`]). Every error is "give the channel context".

[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Refused`]: ErrorKind::Refused

## Context menu

`ivstcontextmenu.h`: the context menu a plugin asks the host for (`IComponentHandler3::createContextMenu`).

A plugin's editor asks the host for a menu for a parameter (or for the view as a whole), adds its own
items, and asks the host to pop it up where the user clicked. The host's part is the app's: it adds its own
items (a parameter's "learn", "reset"), shows the merged list and runs what the user chose. The app answers
with two traits: a [`HostContextMenu`] that makes a menu for each request, and the [`HostMenu`] it makes,
which holds that one menu's items and shows it. There is no plugin-side view in this module: the plugin
drives the menu from its editor.

### Using it

1. Implement [`HostContextMenu`] and register it with
   [`Host::with_context_menu`], which also offers
   [`HostExtensions::COMPONENT_HANDLER_3`].
2. [`create_menu`](HostContextMenu::create_menu) runs when the plugin calls `createContextMenu`, with the
   plugin's [`InstanceId`] and the parameter the menu is for (`None` for the view as a whole). It answers a
   [`HostMenu`], or `None` for no menu (the plugin is answered null).
3. [`host_items`](HostMenu::host_items) is asked once, when the menu is made: the items the host adds. The
   plugin may add its own with `addItem` and remove them with `removeItem`.
4. When the plugin calls `popup`, [`popup`](HostMenu::popup) gets the host's items followed by the plugin's
   and answers a [`Popup`]: `Chosen` with the index the user chose, `Dismissed`, or `Later`. A host item is run
   with [`run_host_item`](HostMenu::run_host_item); a plugin item is run by the plugin's own
   `IContextMenuTarget::executeMenuItem(tag)`, called after the menu's call has returned.
5. After `Later`, [`Plugin::run_menu_item`] runs the item the user chose, and [`Plugin::dismiss_menu`] ends the
   menu without one.

### Waiting or later

The SDK's example calls `popup` and then `release`, and says nothing of when `popup` returns. A host that can
wait for the user inside the call (a native menu with its own event loop) answers `Chosen` or `Dismissed`.
A host whose own loop draws the menu, or that hosts the plugin for another process, cannot: it opens its menu
and answers `Later`. The plugin's `popup` returns `kResultOk` at once, and the plugin releases the menu; the
binding keeps the items, the plugin's targets and its own reference to the menu until the menu ends:

- [`run_menu_item`](Plugin::run_menu_item) runs one of its items. The index is into the list `popup` was given,
  whatever the plugin adds or removes afterwards.
- [`dismiss_menu`](Plugin::dismiss_menu) ends it.
- A newer menu that answers `Later` replaces it: an instance has one waiting menu. A newer menu that is
  answered at once leaves it waiting, and a waiting menu popped up again stops waiting unless the answer is
  `Later` once more.
- Destroying the view ends it, since a target is called only while the plug view exists ("UI-thread &
  (Initialized | Connected) & plugView"). This holds for a menu asked for with a null view too.
- Dropping or closing the plugin ends it, before the plugin is terminated.

A menu that ends drops its [`HostMenu`], so the app closes what it still shows in `Drop`.

### What the host must do

Registering a [`HostContextMenu`] promises these:

- Answer on the main thread, inside the plugin's call, and never call the plugin that is calling. The
  [`HostMenu`] is dropped on the main thread, when the menu ends.
- [`Popup::Chosen`] holds an index of the list [`popup`](HostMenu::popup) was given; an index outside it, or
  of a disabled item or a separator, is read as a dismissal and nothing runs.
- [`run_host_item`](HostMenu::run_host_item) answers whether the item ran. A host item that is disabled or a
  separator is not run, whoever asks.

### What the binding does

`createContextMenu` is `[UI-thread]`. The binding answers it with a COM menu object that holds the
[`HostMenu`], the host's items and the items the plugin adds, each with the plugin's `IContextMenuTarget`.
`popup` answers the plugin `kResultFalse` when the menu could not be shown (another thread, the menu busy, the
menu ended) and `kResultOk` when it was shown, chosen from, dismissed or left waiting. A selectable item the
plugin adds has a target; a separator or a group item (`getItem`: "target could be not assigned") may have none, and
`addItem` refuses any other item without one (`kInvalidArgument`).

The menu object is lent to the plugin, which may keep it as long as it likes: it is parked, never freed,
while the module lives, and inert once it has ended (every call answers `kResultFalse`): a waiting menu when
its choice is made or given up, every menu when the plugin ends. The binding
lends at most [`MAX_MENUS`] at a time: a menu the plugin has released makes room, and a request that would
exceed the cap answers null. A menu holds [`MAX_ITEMS`] items, the host's and the plugin's together: an
`addItem` past it answers `kOutOfMemory`, and a [`host_items`](HostMenu::host_items) list longer than the cap
is cut to it.

A request answers null (no menu) when no [`HostContextMenu`] is registered (or [`create_menu`] answers
`None`), when the parameter id the plugin names is above `0x7FFFFFFF`, when the view it names is not the view
[`PluginGui`] made (a null view is accepted as "the instance as a whole", though
the header asks for a valid one), when the registered trait is already running (counted in
[`Counts::busy_calls`]), when the call is not on
the main thread (counted in [`Counts::wrong_thread_calls`]), and when the cap
of menus is full.

### Counters

[`Counts::menus_lost`] counts the losses at the caps: a menu refused at
[`MAX_MENUS`], an `addItem` refused at [`MAX_ITEMS`] and each host item cut to the cap. It is cumulative.

### Errors

The plugin is answered with a `tresult` or null, and a panic in the app's trait is caught and counted in
[`Counts::panics`].

[`Plugin::run_menu_item`] fails with "run a context menu item": [`ErrorKind::Gone`] when no menu is waiting,
[`ErrorKind::NotFound`] for an index outside the list and [`ErrorKind::InvalidInput`] for a disabled item, a
separator or a group's start or end (the menu still waits after these two), the kind the `tresult` names when
the item's `executeMenuItem` does not answer `kResultOk` ([`ErrorKind::Refused`] for `kResultFalse`), and
[`ErrorKind::Busy`] from inside one of the plugin's own host callbacks.

### Examples

A host that adds a "Reset" item to every menu and has the user choose the first enabled one:

```no_run
use tutti_vst3::{ContextMenuItem, HostContextMenu, HostMenu, ItemFlags, Popup};
use tutti_vst3::Host;
use tutti_vst3::InstanceId;
use tutti_vst3::tutti_param::ParamId;

struct Menus;
struct Menu;

impl HostContextMenu for Menus {
    fn create_menu(
        &mut self,
        _plugin: InstanceId,
        _param: Option<ParamId>,
    ) -> Option<Box<dyn HostMenu>> {
        Some(Box::new(Menu))
    }
}

impl HostMenu for Menu {
    fn host_items(&mut self) -> Vec<ContextMenuItem> {
        vec![ContextMenuItem::new("Reset", 1)]
    }
    fn run_host_item(&mut self, tag: i32) -> bool {
        tag == 1 // reset the parameter here
    }
    fn popup(&mut self, items: &[ContextMenuItem], _x: i32, _y: i32) -> Popup {
        // A real host shows `items` at (x, y) and answers what the user picked.
        let first = items.iter().position(|item| !item.flags.contains(ItemFlags::DISABLED));
        first.map_or(Popup::Dismissed, Popup::Chosen)
    }
}

# fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
let host = Host::new(main, "my host")?.with_context_menu(Menus);
# let _ = host;
# Ok(()) }
```

[`HostExtensions::COMPONENT_HANDLER_3`]: HostExtensions::COMPONENT_HANDLER_3
[`create_menu`]: HostContextMenu::create_menu
[`Plugin::run_menu_item`]: Plugin::run_menu_item
[`Plugin::dismiss_menu`]: Plugin::dismiss_menu

## Controller

`ivsteditcontroller.h`: the edit controller's parameters, and what the host does to them.

A VST 3 plugin publishes its parameters through its edit controller as a list of [`ParamInfo`]
records addressed by a stable [`ParamId`](tutti_param::ParamId). A value is **normalized**
([`Normalized`](tutti_units::Normalized), `0..=1`) on the wire and *plain* in the plugin's own unit (decibels,
hertz): the controller converts between them ([`to_plain`](PluginParams::to_plain),
[`to_normalized`](PluginParams::to_normalized)) and to and from the text it shows
([`value_to_text`](PluginParams::value_to_text), [`text_to_value`](PluginParams::text_to_value)).

### Using it

1. [`Plugin::params`] gives the view, `None` when the plugin has no edit
   controller. It exists in every state a plugin has after creation ([`Inactive`],
   [`SetUp`] and [`Active`]).
2. [`iter`](PluginParams::iter) lists the parameters in the controller's order; a parameter that breaks a
   rule is an `Err` item and the walk goes on. [`info`](PluginParams::info) looks one up by its id.
3. [`value`](PluginParams::value) reads the controller's current value and
   [`set_value`](PluginParams::set_value) writes one. An app that follows the plugin's own edits reads them
   with [`Plugin::take_edits`].

### What the host must do

The plugin tells the host what its editor does through the component handler, which the binding
implements: a gesture is `beginEdit`, any number of `performEdit` and `endEdit`. The binding records
them (see the [`host`](#host) module): read [`Plugin::host_events`] first, for
[`HostEvent::BeginEdit`] and
[`HostEvent::EndEdit`], then [`Plugin::take_edits`] for the latest value of
each parameter edited. `setParamNormalized` is "never passed back to the host" by the controller
(`ivsteditcontroller.h`): a `performEdit` that arrives while the app's own
[`set_value`](PluginParams::set_value) is running is dropped and counted in
[`Counts::edits_lost`], not recorded as an edit.

When the *host* edits a parameter that is not automatable, not read-only and not hidden, it brackets the
sequence of `set_value` with [`begin_edit`](PluginParams::begin_edit) and
[`end_edit`](PluginParams::end_edit) (`IEditControllerHostEditing`).

### Values from the plugin

A value the plugin hands out is checked and never clamped: a normalized value outside `0..=1` or NaN, a
plain value that is not finite, a text that is not text (an unpaired surrogate), a parameter that breaks a
rule of the header, is [`ErrorKind::Malformed`]: the plugin broke the spec, and the error says so rather
than hide it. A value the app passes is checked first: an id VST 3 reserves for the host (above
`0x7FFFFFFF`) or a text with a NUL is [`ErrorKind::InvalidInput`] and the plugin is not called.

### Errors

Every call fails with one of "read a parameter", "read a parameter's value",
"set a parameter's value", "show a parameter's value as text", "read a parameter's value from text",
"convert a parameter's value" or "edit a parameter from the host". [`ErrorKind::InvalidInput`] is the app's
argument, [`ErrorKind::Malformed`] the plugin breaking a rule. Where a call lists [`ErrorKind::Refused`]
for "an answer but `kResultOk`", the kind follows the answer (the `tresult` stays on the error):
`Refused` for `kResultFalse`, `kInvalidArgument` and `kInternalError`, [`ErrorKind::Unsupported`] for
`kNoInterface` and `kNotImplemented`, [`ErrorKind::WrongState`] for `kNotInitialized`,
[`ErrorKind::OutOfMemory`] for `kOutOfMemory`, and `Malformed` for a code no header defines.

### Examples

List the parameters with their values and their texts:

```no_run
use tutti_units::Normalized;
use tutti_vst3::{Inactive, Plugin};

fn describe(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_vst3::Error> {
    let Some(params) = plugin.params() else { return Ok(Vec::new()) };
    let mut lines = Vec::new();
    for info in params.iter() {
        let info = info?;
        // The controller's answer is unchecked; its text takes a value in `0..=1`.
        let value = Normalized::clamped(params.value(info.id)?);
        let text = params.value_to_text(info.id, value).unwrap_or_default();
        lines.push(format!("{}: {text} {}", info.title, info.units));
    }
    Ok(lines)
}
# let _ = describe;
```

A walk goes on past a parameter that breaks a rule: the bad one is an `Err` item, and `len()` stays the
count. A host that wants every readable parameter skips the errors and may report them:

```no_run
use tutti_vst3::{Inactive, Plugin};

fn readable(plugin: &mut Plugin<Inactive>) -> Vec<String> {
    let Some(params) = plugin.params() else { return Vec::new() };
    let mut titles = Vec::new();
    for item in params.iter() {
        match item {
            Ok(info) => titles.push(info.title),
            Err(error) => eprintln!("a parameter is skipped: {error}"),
        }
    }
    titles
}
# let _ = readable;
```

Set a value and read it back, as the plugin answers it (it may be outside `0..=1`):

```no_run
use tutti_units::Normalized;
use tutti_param::ParamId;
use tutti_vst3::{Inactive, Plugin};

fn half(plugin: &mut Plugin<Inactive>, id: ParamId) -> Result<f64, tutti_vst3::Error> {
    let mut params = plugin.params().expect("the plugin has an edit controller");
    params.set_value(id, Normalized::new(0.5).unwrap())?;
    params.value(id)
}
# let _ = half;
```

[`Plugin::host_events`]: Plugin::host_events
[`Plugin::take_edits`]: Plugin::take_edits
[`ErrorKind::Malformed`]: ErrorKind::Malformed
[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Unsupported`]: ErrorKind::Unsupported
[`ErrorKind::WrongState`]: ErrorKind::WrongState
[`ErrorKind::OutOfMemory`]: ErrorKind::OutOfMemory

## Data exchange

`IDataExchangeHandler` and `IDataExchangeReceiver` (`ivstdataexchange.h`): blocks of data the plugin's
audio processor sends to its edit controller without the main thread in between.

The header makes the host the carrier: the processor *opens a queue* of fixed-size blocks, *locks* a block
in its `process` call, fills it, and *frees* it to send (or discard) it; the host later hands the sent
blocks to the controller's `IDataExchangeReceiver`. The binding is the host of that exchange. The app does
not read the blocks (they are the plugin's own, between its two halves). What the app does is:

1. **offer it**: [`HostExtensions::DATA_EXCHANGE`] (and,
   optionally, [`Host::with_data_exchange_limit`]). Without it the host context does not answer
   `queryInterface` for `IDataExchangeHandler`, which is the signal the SDK's own helper
   (`DataExchangeHandler`) takes to send its blocks as `IMessage`s instead (see below);
2. **drive the delivery**: the binding starts no thread. When a plugin sent a block,
   [`Changed::DATA_BLOCKS`] is raised and the [`with_notify`](Host::with_notify) wake runs: on
   the audio thread that sent the block, so the closure must not allocate, lock or wait, and once per drain
   of [`Plugin::take_notices`] however many blocks were sent. The app then calls [`Plugin::dispatch_data`]
   on the main thread, which hands the waiting blocks of every queue whose receiver asked for the main
   thread to that receiver, and, for a queue whose receiver asked for a background thread,
   [`Plugin::data_job`], whose [`DataJob`] the app runs on a thread of its choice.

### Threads

| Call | Thread | What the binding does |
|---|---|---|
| `openQueue`, `closeQueue` | main thread, plugin not active | anywhere else: `kResultFalse`, counted in [`Counts::wrong_thread_calls`] (a thread) or [`Counts::data_requests_lost`] (an active plugin) |
| `lockBlock`, `freeBlock` | the thread that holds the plugin's audio-thread role | wait-free, no allocation, no lock (a sending `freeBlock` also runs the app's wake); from another thread: `kResultFalse`, counted in [`Counts::wrong_thread_calls`] |
| `queueOpened`, `queueClosed` | main thread | called inside `openQueue` and `closeQueue` |
| `onDataExchangeBlocksReceived` | main thread, or the thread that runs a [`DataJob`] when `queueOpened` asked for it | under the queue's delivery lock |

"Not active" is from the plugin's point of view: the plugin may open a queue anywhere before `setActive(true)`
answered (including inside it, as the SDK's helper does), and close it anywhere after `setActive(false)` was
called (including inside it).

### Queues

`openQueue(processor, blockSize, numBlocks, alignment, userContextID, &id)` is answered `kResultOk` with the
queue's id (never `InvalidDataExchangeQueueID`) when:

- the call is on the main thread and the plugin is not active;
- the plugin's edit controller (the component itself in a single-component plugin) answers
  `IDataExchangeReceiver`; `processor` is not null and is otherwise not compared with anything (this host has
  one plugin per context, and any face of the plugin's processor object is as good as another);
- `blockSize` and `numBlocks` are at least 1, `numBlocks` is at most [`MAX_BLOCKS`], `alignment` is 0 (the
  platform default, [`DEFAULT_ALIGNMENT`]) or a power of two of at most [`MAX_ALIGNMENT`], and `id` is
  not null: otherwise the call is *malformed* (`kInvalidArgument`);
- the app's limit holds: the memory of the queue (each block padded to the alignment, times `numBlocks`)
  at most [`DataExchangeLimit::bytes`] and fewer than [`DataExchangeLimit::queues`] queues open: otherwise
  the call is *refused* (`kOutOfMemory`).

Every block is allocated and zeroed when the queue opens, `alignment`-aligned, and never moves or grows. The
receiver's `queueOpened` is called before the call answers; its answer decides whether the blocks are
delivered on the main thread (the default) or a background thread.

`lockBlock` answers `kResultOk` with a free block or `kOutOfMemory` when every block is locked or waiting
for its delivery (counted in [`Counts::data_blocks_lost`]); `freeBlock(.., true)` queues the block for the
receiver, and `freeBlock(.., false)` discards it. A block id that is not locked (freed twice, never locked,
out of range) is *malformed* (`kResultFalse`); an unknown queue is `kInvalidArgument`. After a block is
delivered it is free again: the receiver's pointer is valid only inside the call.

A queue's id is valid from `openQueue` to `closeQueue`: the first free id is given out, so a queue opened
after another closed may get the same id (as in the SDK's reference host), and a `closeQueue` of an id
the plugin has already closed closes whatever queue has it now.

`closeQueue` calls `queueClosed`, then frees the queue: a block the plugin still holds locked is made
invalid, as the header says. A queue the plugin leaves open when the [`Plugin`] ends is closed by the
binding **without** calling `queueClosed` (the plugin's objects are being terminated).

### Delivery and `deactivate`

The header promises that "all blocks are sent before the plug-in is deactivated". [`Plugin::deactivate`]
therefore delivers every block that is still waiting, of every queue, on the calling thread, **before**
`setActive(false)` and with `onBackgroundThread` false even for a background queue (a job the app has not
run cannot be awaited without a thread; the plugin sees the blocks on the main thread then). A [`DataJob`]
made before the deactivation and run after it finds nothing: the blocks were delivered already.

A job holds the [`Module`] (the library cannot unload under it) and the queues, and
no reference into the plugin: the receiver pointers are released on the main thread, when a queue closes or
the plugin ends, never by a job. A job that runs after its queue closed delivers nothing. A job may hold the
last reference to a queue, and then frees its blocks when it drops, on the thread that drops it: never
drop one on the audio thread.

### When the host does not offer it

A plugin whose host context has no `IDataExchangeHandler` (the SDK's `DataExchangeHandler` helper checks
with `queryInterface`) falls back to `IMessage`: the processor makes `DataExchange` messages with a
`UserContextID` and a `Data` binary attribute, and sends them to its controller through `IConnectionPoint`
from a timer on the main thread, announced by `DataExchangeQueueOpened` and `DataExchangeQueueClosed`
messages. The binding carries those messages between the two halves like any other
([`messaging`](#messaging)): the app **does not see them**, no [`Changed::DATA_BLOCKS`] is
raised, [`Plugin::dispatch_data`] returns nothing and no counter moves. What the app must provide is
what the plugin's timer needs: on Linux, [`RunLoop`] with
[`HostExtensions::RUN_LOOP`]. A message is made on the main thread
only (`createInstance` from another thread is refused and counted in [`Counts::wrong_thread_calls`]), which is why
the SDK's helper sends from a timer.

| Host | The plugin sends | The app sees |
|---|---|---|
| offers `DATA_EXCHANGE` | blocks through `lockBlock`/`freeBlock` | [`Changed::DATA_BLOCKS`], then [`Plugin::dispatch_data`] / [`Plugin::data_job`]; the counters; [`Plugin::data_queues`] |
| does not | `IMessage`s through its connection | nothing; the run loop's timers |

### Counters

All cumulative and never reset: [`Counts::data_requests_lost`] (a well-formed call the binding declined: an
active plugin, the limit, no receiver, or a `closeQueue` from inside its own queue's delivery),
[`Counts::malformed_data_calls`] (a call that broke the header: an unknown queue, a block freed twice, a size of
0, a null out-parameter), [`Counts::data_blocks_lost`] (a `lockBlock` that found no free block) and, for a
call from the wrong thread, [`Counts::wrong_thread_calls`].

### Examples

```no_run
use tutti_vst3::DataExchangeLimit;
use tutti_vst3::{Changed, Host, HostExtensions};
use tutti_vst3::{Inactive, Plugin};

# fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
// Offer the exchange, with room for 4 queues of 1 MiB each.
let host = Host::new(main, "my host")?
    .with_extensions(HostExtensions::DATA_EXCHANGE)
    .with_data_exchange_limit(DataExchangeLimit::new(1 << 20, 4));
# let _ = host;
# Ok(()) }

// On the main thread, when the wake says a plugin raised something:
fn on_wake(plugin: &mut Plugin<Inactive>) {
    if plugin.take_notices().changed.contains(Changed::DATA_BLOCKS) {
        let delivered = plugin.dispatch_data();
        println!("{} blocks in {} queues", delivered.blocks, delivered.queues);
        if let Some(job) = plugin.data_job() {
            // Any thread of the app's choice:
            std::thread::spawn(move || job.run());
        }
    }
}
# let _ = on_wake;
```

[`Changed::DATA_BLOCKS`]: Changed::DATA_BLOCKS
[`Plugin`]: Plugin
[`Plugin::deactivate`]: Plugin::deactivate
[`Plugin::dispatch_data`]: Plugin::dispatch_data
[`Plugin::data_job`]: Plugin::data_job
[`Plugin::data_queues`]: Plugin::data_queues
[`Counts::data_requests_lost`]: Counts::data_requests_lost
[`Counts::malformed_data_calls`]: Counts::malformed_data_calls
[`Counts::data_blocks_lost`]: Counts::data_blocks_lost
[`Counts::wrong_thread_calls`]: Counts::wrong_thread_calls
[`Plugin::take_notices`]: Plugin::take_notices

## Gui

`iplugview.h`, `iplugviewcontentscalesupport.h` and `ivstplugview.h`: a plugin's editor, embedded in a
window of the host's.

The plugin draws its own view and the host gives it a parent window to draw into (`attached`). The plugin
side is [`PluginGui`]; the host side is the `IPlugFrame` the binding gives the view, whose one call,
`resizeView`, answers through the app's [`HostGui`], registered with
[`Host::with_gui`].

### Using it

Every call is `[UI-thread]` (the headers annotate only `setContentScaleFactor`, and the binding reads the
rest the same way: `Plugin` is `!Send`, so a view call cannot leave the thread that built the plugin) and
exists on an [`Inactive`], a [`SetUp`] and an
[`Active`] plugin: an editor is independent of activation.

1. [`Plugin::gui`] gives the view, `None` when the plugin has no controller.
2. [`create_editor`](PluginGui::create_editor) asks the controller for its editor; a plugin with no editor is
   [`ErrorKind::Unsupported`]. The frame is set at once, so the plugin may ask to resize from `attached`.
3. [`is_platform_supported`](PluginGui::is_platform_supported) asks about [`PlatformType::NATIVE`], the
   kind of window this OS embeds. [`set_scale`](PluginGui::set_scale) comes before or after the next step.
4. [`set_parent`](PluginGui::set_parent) attaches the view to a window of the app. The window is taken by
   value, as the CLAP binding takes it: the plugin holds its native handle until the view ends, so the
   binding keeps the window object alive that long and drops it after `removed`.
5. [`size`](PluginGui::size), [`can_resize`](PluginGui::can_resize),
   [`adjust_size`](PluginGui::adjust_size) and [`set_size`](PluginGui::set_size) negotiate the size.
   [`focus`](PluginGui::focus), [`wheel`](PluginGui::wheel), [`key_down`](PluginGui::key_down) and
   [`key_up`](PluginGui::key_up) pass the user's input on, and [`param_at`](PluginGui::param_at) asks
   which parameter is under a point.
6. On Linux, offer [`HostExtensions::RUN_LOOP`] and drive
   [`Plugin::run_loop`]: without it a plugin's editor timers and
   descriptors (every VSTGUI and JUCE editor) do nothing (see [`Linux`](#linux)).
7. [`destroy`](PluginGui::destroy) ends the view; dropping the [`Plugin`] does it
   too, before the controller is released ("life time … never exceed the life time of this controller",
   `ivsteditcontroller.h:534-538`).

### Linux

"On Linux the host has to provide" `IRunLoop` (`iplugview.h:260-266`): the frame answers it, and so does the
host context a plugin gets at `initialize`. Both need
[`HostExtensions::RUN_LOOP`] to be offered; without it every
registration answers `kNotImplemented` and the editor's timers never run. The app drives the registrations
with [Run loop](#run-loop). The run loop of the *factory's* context
(`IPlugFactory3::setHostContext`, `iplugview.h:270-272`) is **missing work**, like Wayland: it is not
served, so a plugin that wants timers before it has an instance finds none.

### The window

The window handle model is the CLAP binding's. [`set_parent`](PluginGui::set_parent) is a safe function
over `impl HasWindowHandle + 'static`: making a handle from a raw pointer is the `unsafe`
(`WindowHandle::borrow_raw`), and it belongs to the app's window type, the code that knows the window is
alive. The handle becomes the platform type and parent pointer the OS embeds:

| OS | handle | platform type | parent |
|---|---|---|---|
| Windows | `Win32` | `"HWND"` | the `HWND` |
| macOS | `AppKit` | `"NSView"` | the `NSView*` |
| other | `Xlib` or `Xcb` | `"X11EmbedWindowID"` | the window id, as a pointer |

A handle of another kind is [`ErrorKind::InvalidInput`]; a Wayland surface is
[`ErrorKind::Unsupported`] (see below).

### Sizes

`getSize` before `onSize` answers the old size, and a plugin that wants a new one calls
`IPlugFrame::resizeView`, whose answer the app gives with [`HostGui::resize_view`]: the binding compares
the size with `getSize` (the same size answers `kResultTrue` without asking the app), calls the trait, and
calls `onSize` itself when the view is still not at the size, in the same call stack, as the header orders it
(`iplugview.h:113-120`). As in the SDK's host (`editorhost.cpp:408-415`) only the app's own resize is
guarded: a `resizeView` from inside `onSize` or `attached` is answered like any other, and one that
arrives while [`HostGui::resize_view`] runs cannot re-enter it and answers `kResultFalse`, counted in
[`Counts::busy_calls`]. A `resizeView` that names
no view, another view or no rect answers `kInvalidArgument`. A `resizeView` from another thread is refused
(`kResultFalse`), counted in [`Counts::wrong_thread_calls`], and the
size it asked for is kept as [`Notices::view_resize`] (the latest one; the
app applies it with [`set_size`](PluginGui::set_size) on the main thread). [`size`](PluginGui::size) is not the
request: until `onSize` it still answers the old size.

### Errors

Every error of this module names its call at the start of its reason ("create the editor's view: ...",
"attach the editor's view: ...", "send the view a key: ...").

- [`ErrorKind::InvalidInput`] is a call the binding refuses without calling the plugin: a view that does not
  exist or exists already, a size, focus, wheel or key call before the view is attached, a window whose
  handle is of the wrong kind for this OS, a rect of the app's with a negative side, a key a `char16` cannot
  hold.
- [`ErrorKind::Unsupported`] is a Wayland window, a platform type the plugin does not support, or a plugin
  answering `kNotImplemented` or `kNoInterface`.
- [`ErrorKind::Refused`] is the plugin declining (`kResultFalse`, `kInvalidArgument`, `kInternalError`);
  `kNotInitialized` is [`ErrorKind::WrongState`] and `kOutOfMemory` is [`ErrorKind::OutOfMemory`].
- [`ErrorKind::Malformed`] is the plugin breaking the spec: a `tresult` outside the set, a rect of
  negative size, a parameter id above `0x7FFFFFFF`.

The answer's raw `tresult` is [`Error::tresult`].

### What the host must do

- Register a [`HostGui`] with [`Host::with_gui`] before the plugin is made, to
  answer `resizeView`. A plugin made with a host that registered none has its `resizeView` answered
  `kResultFalse`.
- On Linux, offer [`HostExtensions::RUN_LOOP`] and drive the run loop.

### Wayland

`kPlatformTypeWaylandSurfaceID` (`iplugview.h:86`) and `IWaylandHost`/`IWaylandFrame` (3.8.0,
`iwaylandframe.h`) are **missing work**, not "not applicable". Until a piece implements both, a Wayland
window is refused ([`ErrorKind::Unsupported`]), the host context answers `kResultFalse` to
`createInstance` of `IWaylandHost`, the frame does not answer `IWaylandFrame`, and X11 embedding covers
Linux editors. `"HIView"` (the legacy Carbon view) and `"UIView"` (iOS) are never produced.

### Examples

Open an editor in a window of the app, size it, and close it:

```no_run
use tutti_vst3::{PlatformType, ViewRect};
use tutti_vst3::{Inactive, Plugin};
use tutti_vst3::raw_window_handle::HasWindowHandle;

fn open(
    plugin: &mut Plugin<Inactive>,
    window: impl HasWindowHandle + 'static,
) -> Result<(), tutti_vst3::Error> {
    let Some(mut gui) = plugin.gui() else { return Ok(()) };
    if gui.create_editor().is_err() || !gui.is_platform_supported(PlatformType::NATIVE) {
        return Ok(());
    }
    gui.set_parent(window)?;
    let _size = gui.size()?;
    if gui.can_resize() {
        let wanted = gui.adjust_size(ViewRect::new(0, 0, 800, 600))?;
        gui.set_size(wanted)?;
    }
    gui.destroy();
    Ok(())
}
```

[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Unsupported`]: ErrorKind::Unsupported
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed
[`ErrorKind::WrongState`]: ErrorKind::WrongState
[`ErrorKind::OutOfMemory`]: ErrorKind::OutOfMemory

## Messaging

`ivstmessage.h` and `ivstattributes.h`: the messages a plugin's two halves send each other, and the
host's part in the connection.

A two-component plugin has an audio component and an edit controller that talk through
`IConnectionPoint::notify`, passing an `IMessage`: an id and an `IAttributeList`. They never talk to each
other directly: [`Factory::create_plugin`] connects them through
a proxy of the binding on each side (the SDK host does the same). A half may answer from inside its own
`connect` or `notify`: the proxy is free during the call, so the reply goes through.

A plugin makes its messages with the host's `IHostApplication::createInstance`, which the binding answers on
the main thread only: a request from another thread (the audio thread, say) is refused and counted in
[`Counts::wrong_thread_calls`]. A half that calls its peer's `notify` (the
proxy) from another thread is answered `kResultFalse`, its message is discarded and the call is counted there
too. The app does not see what the halves say to
each other. What it can do is [`send`](PluginMessaging::send)
a [`Message`] of its own to either half, for a plugin that takes commands that way.

A [`Message`] is plain data: an id and an [`Attributes`] list of [`Value`]s (`setInt`, `setFloat`,
`setString`, `setBinary`). It is turned into the plugin's `IMessage` when it is sent, and that object is
lent for the one call: it is inert afterwards and parked, never freed, while the module lives (see
[`Counts::parked_objects`]).

### Errors

Building a message or an attribute list fails with "build a message" and [`ErrorKind::InvalidInput`]
(an empty or NUL-holding id or key, a string with a NUL). [`send`](PluginMessaging::send) fails with
"send a message": [`ErrorKind::Unsupported`] when the half has no `IConnectionPoint`, and the kind
the plugin's answer names when it does not answer `kResultOk` ([`ErrorKind::Refused`] for `kResultFalse`,
`kInvalidArgument` and `kInternalError`; [`ErrorKind::WrongState`] for `kNotInitialized`;
[`ErrorKind::OutOfMemory`] for `kOutOfMemory`; [`ErrorKind::Malformed`] for a code no header defines).

### Examples

```no_run
use tutti_vst3::{Message, Side};
use tutti_vst3::{Inactive, Plugin};

fn ping(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
    let mut message = Message::new("ping")?;
    message.attributes_mut().set("count", 3_i64)?;
    message.attributes_mut().set("who", "host")?;
    plugin.messaging().send(Side::Controller, &message)
}
# let _ = ping;
```

[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Unsupported`]: ErrorKind::Unsupported
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::WrongState`]: ErrorKind::WrongState
[`ErrorKind::OutOfMemory`]: ErrorKind::OutOfMemory
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Midi mapping

`IMidiMapping`, `IMidiMapping2`, `IMidiLearn` and `IMidiLearn2`: which MIDI controller drives which
parameter, and the live MIDI input a plugin may learn from.

VST 3 has no MIDI controller events: a host turns a controller message into a change of the parameter the
plugin names for it. The plugin names them through [`PluginMidiMapping`]: [`assignment`] asks `IMidiMapping`
for one controller of one channel; [`midi1_assignments`] and [`midi2_assignments`] ask `IMidiMapping2` (VST
3.8.0) to list every assignment (MIDI 1.0 controllers, and MIDI 2.0 registered and assignable controllers).
Each call needs its own interface and is [`ErrorKind::Unsupported`] without it: a MIDI 2.0 capable host asks
for the 3.8.0 interface first and falls back to the old one, and [`kind`] says which the plugin has.

[`PluginMidiLearn`] is the other way: the host tells the plugin about live controller input, so that the plugin
can assign a parameter to it. The plugin answers with
[`RestartFlags::MIDI_CC_ASSIGNMENT_CHANGED`]; the app
then asks for
the assignments again.

### Values from the plugin

A parameter id above `0x7FFFFFFF` is [`ErrorKind::Malformed`] wherever it comes. In an assignment list a
negative bus index, a channel above 15 or (MIDI 1.0) a controller number outside `0..130` is too. The lists
come from one call that fills a buffer the host sized, and each entry is an item of its own: an entry that
breaks a rule is that item's `Err` and the iterator goes on, so a caller that wants every readable
assignment skips the errors. A count above 1,048,576 (2^20) is [`ErrorKind::Malformed`] for the whole call.

### Errors

Calls fail with "read the MIDI mapping" or "send live MIDI input to the plugin". [`ErrorKind::Unsupported`] is a
call whose interface the plugin does not have (it has the other generation), [`ErrorKind::InvalidInput`]
the app's argument (a bus or channel that does not fit the header's `int32` and `int16`), and a plugin's
answer other than `kResultOk` is the kind its `tresult` names ([`ErrorKind::Refused`] for `kInvalidArgument`
and `kInternalError`; see [`Error`]).

### Examples

The parameter a plugin drives with pitch bend, and every readable MIDI 1.0 assignment of a plugin that has
the 3.8.0 interface:

```no_run
use tutti_vst3::Direction;
use tutti_vst3::BusChannel;
use tutti_vst3::CtrlNumber;
use tutti_vst3::{Inactive, Plugin};

fn pitch_bend_param(plugin: &mut Plugin<Inactive>) -> Option<tutti_param::ParamId> {
    let map = plugin.midi_mapping()?;
    map.assignment(0, BusChannel::new(0), CtrlNumber::PITCH_BEND).ok()
}

fn readable(plugin: &mut Plugin<Inactive>) -> Result<usize, tutti_vst3::Error> {
    let Some(map) = plugin.midi_mapping() else { return Ok(0) };
    Ok(map.midi1_assignments(Direction::Input)?.filter_map(Result::ok).count())
}
# let _ = (pitch_bend_param, readable);
```

[`assignment`]: PluginMidiMapping::assignment
[`midi1_assignments`]: PluginMidiMapping::midi1_assignments
[`midi2_assignments`]: PluginMidiMapping::midi2_assignments
[`kind`]: PluginMidiMapping::kind
[`ErrorKind::Malformed`]: ErrorKind::Malformed
[`ErrorKind::Unsupported`]: ErrorKind::Unsupported
[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Refused`]: ErrorKind::Refused

## Note expression

`ivstnoteexpression.h` and `ivstphysicalui.h`: the note expressions of an instrument, its key switches and the
mapping of physical controls to expressions.

A note expression is a value that changes one sounding note (a [`NoteExpression`]
event names the note and the [`NoteExpressionTypeId`]). The plugin describes, for each channel of each event
bus, which expressions it understands, how to show their values as text, which key switches (articulations) it
has, and which physical axis of a key (pressure, sideways movement) a controller should send to which
expression.

### Using it

- [`Plugin::note_expressions`] gives [`PluginNoteExpressions`]:
  [`list`](PluginNoteExpressions::list) the expressions of a channel, [`value_to_text`] and [`text_to_value`]
  convert a value;
- [`Plugin::keyswitches`] gives [`PluginKeyswitches`];
- [`Plugin::physical_ui`] gives [`PluginPhysicalUi`].

Each is `None` when the plugin's controller does not have the interface. A channel is a [`BusChannel`] of an
event bus (a bus is not limited to 16 channels), a bus is its index in the plugin's event buses.

When the plugin changes what a channel has (a preset, say) it tells the host with
[`RestartFlags::NOTE_EXPRESSION_CHANGED`]
(`kNoteExpressionChanged`) or [`RestartFlags::KEYSWITCH_CHANGED`]
(`kKeyswitchChanged`); the app lists them again.

### Walking a table

[`list`](PluginNoteExpressions::list) of the expressions and of the key switches reads the plugin's count once
and gives an iterator over owned items; each item is its own call (`getNoteExpressionInfo(index)`), made when
the iterator reaches it. An item that fails is that item's `Err` and the walk goes on to the next index, so
`len()` stays the count and a caller that wants every readable item skips the errors. A count that is
negative or above 1,048,576 (2^20) is one `Err` item (the count) and the end of the walk. The iterator is fused
and clones.

### Values from the plugin

The headers say: one expression type per channel, an id that is not `kInvalidTypeID`, a unit id that is `-1`
(none) or a unit, and normalized values in `[0, 1]`. An item that breaks one is [`ErrorKind::Malformed`] and
the walk goes on. A key switch has a range of keys in `[0, 127]` and a type the header defines.

### Errors

Calls fail with "read the note expressions", "read the key switches" or "read the physical UI mapping".
[`ErrorKind::InvalidInput`] is the app's argument (a bus that does not fit an `int32`, a channel that does
not fit an `int16`, a text with a NUL), [`ErrorKind::Malformed`] the plugin breaking a rule, and the
plugin's own refusal carries the kind its `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`,
`kInvalidArgument` and `kInternalError`; see [`Error`]).

### Examples

The titles of the expressions of the first channel of the first event bus, skipping an expression the plugin
could not describe:

```no_run
use tutti_vst3::BusChannel;
use tutti_vst3::{Inactive, Plugin};

fn titles(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_vst3::Error> {
    let Some(view) = plugin.note_expressions() else { return Ok(Vec::new()) };
    Ok(view
        .list(0, BusChannel::new(0))?
        .filter_map(|expression| expression.ok())
        .map(|expression| expression.title)
        .collect())
}
# let _ = titles;
```

[`value_to_text`]: PluginNoteExpressions::value_to_text
[`text_to_value`]: PluginNoteExpressions::text_to_value
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Unsupported`]: ErrorKind::Unsupported
[`ErrorKind::Malformed`]: ErrorKind::Malformed
[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput

## Param names

`IParameterFunctionName` (`ivstparameterfunctionname.h`) and `IRemapParamID` (`ivstremapparamid.h`): two ways
to find a parameter without knowing its id.

[`PluginParamFunction::param_for_function`] asks "which parameter is the compressor's gain reduction?" by the
names of [`function_name`](crate::function_name); [`PluginRemapParam::compatible_param`] asks "which parameter of yours replaces
parameter 5 of the plugin I am replacing you for?", so that automation of the old plugin plays on the new.

### Errors

Calls fail with "find a parameter by its function" or "find the compatible parameter". `kResultFalse` is a refusal.

- [`ErrorKind::InvalidInput`], without calling the plugin, for a function name with a NUL
  (`param_for_function` only);
- the kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`)
  for an answer other than `kResultOk`, and [`ErrorKind::Refused`] for `kResultFalse`;
- [`ErrorKind::Malformed`] for a `kResultOk` answer whose parameter id is above `0x7FFFFFFF` or
  `kNoParamId`: `kResultOk` means a parameter was found.

### Examples

The parameter that is a compressor's gain reduction, in the plugin's first unit:

```no_run
use tutti_vst3::{function_name, Inactive, Plugin, UnitId};
use tutti_vst3::tutti_param::ParamId;

fn gain_reduction(plugin: &mut Plugin<Inactive>) -> Option<ParamId> {
    let view = plugin.param_function()?;
    view.param_for_function(UnitId::new(0).unwrap(), function_name::COMP_GAIN_REDUCTION).ok()
}
# let _ = gain_reduction;
```

[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Prefetch

`IPrefetchableSupport` (`ivstprefetchablesupport.h`): whether the plugin can be rendered ahead of time.

[`PluginPrefetchable::get`] asks whether the plugin can be rendered ahead of time (the `kPrefetch` process
mode) now; the plugin tells the host it changed with
[`RestartFlags::PREFETCHABLE_SUPPORT_CHANGED`].

### Errors

The kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) for an answer other than
`kResultOk`; [`ErrorKind::Malformed`] for a prefetch support the header does not define. Every error is
"read the prefetch support".

### Examples

```no_run
use tutti_vst3::Prefetchable;
use tutti_vst3::{Inactive, Plugin};

fn can_render_ahead(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_vst3::Error> {
    Ok(match plugin.prefetchable() {
        Some(support) => support.get()? == Prefetchable::Yes,
        None => false,
    })
}
# let _ = can_render_ahead;
```

[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Representation

`IXmlRepresentationController` (`ivstrepresentation.h`): the plugin's description of how a remote (a hardware
controller, a rack's quick controls) should lay out its parameters.

The description is XML of the "VST Remote" DTD: pages of cells, each cell of layers (a knob, a switch, a
display), each layer bound to a parameter id. The binding does not read it: [`PluginXmlRepresentation::write`]
gives the app the plugin's bytes, through a writer, for the remote to read.

### Errors

Calls fail with "get the XML representation". See [`PluginXmlRepresentation::write`].

### Examples

The representation for a remote, in memory:

```no_run
use std::io::Cursor;
use tutti_vst3::RepresentationInfo;
use tutti_vst3::{Inactive, Plugin};

fn xml_for(plugin: &mut Plugin<Inactive>) -> Option<Vec<u8>> {
    let xml = plugin.xml_representation()?;
    let mut out = Cursor::new(Vec::new());
    let info = RepresentationInfo::new("HardwareCompany").with_name("ProductRemote");
    xml.write(&info, &mut out).ok()?;
    Some(out.into_inner())
}
# let _ = xml_for;
```


## State

`ivstcomponent.h` and `ivsteditcontroller.h` (`setState`, `getState`, `setComponentState`): a plugin's
state, written to any [`Write`](std::io::Write) and read from any [`Read`](std::io::Read).

A VST 3 plugin has **two** state blobs: the component's (`IComponent::getState`/`setState`: what the audio
processor needs to come back) and the edit controller's own (`IEditController::getState`/`setState`: what
the editor needs, a window size for example). A third call, `IEditController::setComponentState`, tells
the controller what the component's state was, so its parameters follow. A host does what the SDK's
preset code does, and [`PluginState`] does it for the app:

1. [`save_component`](PluginState::save_component) and [`save_controller`](PluginState::save_controller)
   write the two blobs;
2. [`load_component`](PluginState::load_component) reads the component's blob once, gives it to the
   component's `setState` and gives the same bytes to the controller's `setComponentState`. There is no public
   way to call `setComponentState` alone: calling it is part of loading a component's state, and a host that
   forgot it would show the old parameters. [`Factory::create_plugin`] makes the same pair of calls with the
   component's own state (`IComponent::getState`, then `setComponentState`), so a new plugin's controller
   shows its component's parameters too. A side that refuses there is no error;
3. [`load_controller`](PluginState::load_controller) then gives the controller's own blob to the controller's
   `setState`. The component comes first, as in the SDK's `PresetFile::loadPreset`: the controller is told the
   component's state and then given its own, so that its own has the last word.

A single-component plugin (its controller is its component, [`Plugin::has_separate_controller`] is
`false`) has one object and one state: [`save_controller`](PluginState::save_controller) and
[`load_controller`](PluginState::load_controller) are [`ErrorKind::InvalidInput`], and `load_component` calls
`IComponent::setState` only, not `setComponentState` as well. The SDK's `PresetFile::loadPreset` also calls
`setComponentState` on a single object passed as the controller (`vstpresetfile.cpp:142-150`), and a
single object has two distinct state methods (`IComponent::setState` and `IEditController::setState`, kept
apart in `vstsinglecomponenteffect.h:22-28,81-82`): the second blob of such a plugin is unreachable here.

### Preset files

[`PresetFile`] reads and writes the `.vstpreset` container (`public.sdk/source/vst/vstpresetfile.{h,cpp}`) VST 3
hosts exchange presets in. Its component and controller chunks are the two blobs above.

### `kNotImplemented`

A plugin built on the SDK's base classes answers `kNotImplemented` from a state call it does not use
(`vstcomponent.cpp`, `vsteditcontroller.cpp`), and the SDK's own preset code accepts it for all four calls.
So it is success with nothing stored: a save that gets it writes whatever the plugin wrote (nothing),
and a load whose blob is empty never calls the plugin for that part. Every other answer but `kResultOk` is an
error whose kind follows the answer (see [Errors](#errors)). A component that stores nothing is not an
error, and an empty blob is a legal state.

### The stream

The plugin writes and reads through an `IBStream` over memory, never over the caller's writer or reader. Its
positions are the blob's own: a plugin that seeks to 0 to patch the header it wrote patches its blob, not the
bytes the writer got before it, and `tell` and `getStreamSize` count from where the blob starts. When the
plugin is done and has accepted, the blob is written out with [`write_all`](std::io::Write::write_all), so a
save needs no `Seek` and a plugin that fails leaves the writer untouched. A [`StateContext`] makes the stream
answer `IStreamAttributes`, so the plugin can tell a project from a preset:
[`in_context`](PluginState::in_context) gives a view that passes one. Every stream is lent to the plugin for
one call: when the call returns it is inert (it answers `kResultFalse`), and it is parked, never freed, while
the module lives (see [`Counts::parked_objects`]).

A load reads its reader to the end, once, before the plugin is called, so a plugin may seek in what it reads
and the reader needs no `Seek`. A reader holding more than one state is consumed whole (hand it a `take(len)`
of the blob).

A blob is [`MAX_BLOB_LEN`] bytes at most, both ways: a reader that holds more is
[`ErrorKind::InvalidInput`] (a reader may be endless, memory is not), and a plugin that writes past it, by one
long write or a seek far out followed by a short one, is [`ErrorKind::Malformed`], with nothing allocated.

An empty component blob never calls the plugin (not even `setComponentState`), where the SDK's
`PresetFile::restoreComponentState` calls `setState` with an empty stream and skips only an empty
controller blob (`vstpresetfile.cpp:475`, `:526`): a load of nothing is a no-op here.

After a load, take [`Plugin::take_notices`]: a plugin that changed
its parameters, latency or tail says so there (`restartComponent`).

### Errors

Every call fails with "save the state" or "load the state": [`ErrorKind::Io`] (with the
`io::Error` as its source) and [`ErrorKind::Panicked`] are the reader or writer, [`ErrorKind::Refused`]
is the plugin's answer `kResultFalse`, `kInvalidArgument` or `kInternalError` ([`ErrorKind::Unsupported`] for
`kNoInterface`, [`ErrorKind::WrongState`] for `kNotInitialized`, [`ErrorKind::OutOfMemory`] for
`kOutOfMemory`, [`ErrorKind::Malformed`] for a code no header defines; the `tresult` stays on the error),
[`ErrorKind::Malformed`] the plugin misusing the stream (a negative count, a
null buffer, a call from another thread, a read of a save stream, a write to a load stream, a write past
[`MAX_BLOB_LEN`]), and [`ErrorKind::InvalidInput`] the caller's argument (the controller's state of a
single-component plugin, a blob over [`MAX_BLOB_LEN`]). A seek before the blob's start is not a failure: the
plugin gets `kInvalidArgument`. The first misuse of the stream is the cause, whatever the plugin answered
after it.

A save whose writer fails or panics may leave part of the blob in it. A load that fails after the component took its blob leaves the plugin with the part that was loaded. A load
whose reader fails, panics or is too long fails before the plugin is called, and leaves it as it was.

### Examples

Save both blobs of a plugin, then load them back:

```no_run
use tutti_vst3::{Inactive, Plugin};

fn roundtrip(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
    let separate = plugin.has_separate_controller();
    let state = plugin.state();
    let mut component = Vec::new();
    state.save_component(&mut component)?;
    let mut controller = Vec::new();
    if separate {
        state.save_controller(&mut controller)?;
    }
    state.load_component(component.as_slice())?;
    if separate {
        state.load_controller(controller.as_slice())?;
    }
    Ok(())
}
```

[`Plugin::has_separate_controller`]: Plugin::has_separate_controller
[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Unsupported`]: ErrorKind::Unsupported
[`ErrorKind::WrongState`]: ErrorKind::WrongState
[`ErrorKind::OutOfMemory`]: ErrorKind::OutOfMemory
[`ErrorKind::Io`]: ErrorKind::Io
[`ErrorKind::Panicked`]: ErrorKind::Panicked
[`ErrorKind::Malformed`]: ErrorKind::Malformed

## Unit

`ivstunits.h`: the units a plugin is built of, the programs it offers and the data they carry.

A plugin with more than one voice, part or section describes its structure as **units**: a tree whose root
is the component itself (id 0). A unit may use a **program list**, a named list of programs, and each
program has a name and optionally attributes and pitch names (a drum kit names its keys). Parameters belong
to units ([`ParamInfo::unit`]), and a parameter flagged as
a program change selects the program of its unit's list.

### Using it

1. [`Plugin::units`] gives [`PluginUnits`], `None` when the plugin's
   controller has no `IUnitInfo`. [`units`](PluginUnits::units) and [`program_lists`](PluginUnits::program_lists)
   list the tree and the lists; [`programs`](PluginUnits::programs) lists the programs of one list.
   A table is an iterator that knows its length. The count is read once, and each item is asked for when the
   iterator reaches it: an item that breaks a rule, or that the plugin declines (its table shrank since it
   counted), is that item's `Err` and the walk goes on to the next index. Only a count that is not a count is
   the end of the walk, after one `Err` item.
2. [`select`](PluginUnits::select) tells the plugin which unit the host shows; [`selected`](PluginUnits::selected)
   asks. [`by_bus`](PluginUnits::by_bus) asks which unit a bus channel belongs to.
3. [`Plugin::program_data`] and
   [`Plugin::unit_data`] save and load the data of one program or unit
   into a writer and from a reader, and [`PluginUnits::set_program_data`] sends a preset to the
   destination its list or unit names.

### What the host must do

The plugin tells the host what changed through `IUnitHandler` and `IUnitHandler2`, which the binding
implements when the app offers [`HostExtensions::UNIT_HANDLER`]:

- `notifyUnitSelection` is [`Notices::unit`], the latest unit the plugin selected;
- `notifyProgramListChange` is [`Changed::PROGRAM_LIST`] and an ordered
  [`HostEvent::ProgramListChange`] naming the list and the program
  (or all of them): read the list again;
- `notifyUnitByBusChange` is [`Changed::UNIT_BY_BUS`]: ask
  [`by_bus`](PluginUnits::by_bus) again.

The host promises, by offering the flag, to act on them.

### Values from the plugin

A record is checked as the SDK's validator checks it (`testsuite/unit/`), and never repaired: an
[`ErrorKind::Malformed`] error says the plugin broke the header. A unit has a non-negative id, no other unit
has it, a parent that is not itself, a program list id not below `-1`, and a name unless it is the root;
the unit without a parent is the root and its id is 0 (the header's `kNoParentUnitId` is "for the root unit";
the SDK's validator does not check this one, the binding does). A table the plugin counts as negative, or the units
as zero (the root is the component itself, so "getUnitCount must return 1 at least"), is one
`Err` item. A program list has a non-negative, unique id, a name and a count that is not negative; a program
has a name.

### Errors

Every call fails with "read or select a unit", "read a program list or a program", "save the data of a program or a unit" or
"load the data of a program or a unit". [`ErrorKind::Refused`] is the plugin's answer `kResultFalse`,
`kInvalidArgument` or `kInternalError` where the call expects `kResultOk`; the kind follows the answer
([`ErrorKind::Unsupported`] for `kNoInterface` and `kNotImplemented`, [`ErrorKind::WrongState`] for
`kNotInitialized`, [`ErrorKind::OutOfMemory`] for `kOutOfMemory`, `Malformed` for a code no header
defines), and the `tresult` stays on the error. [`ErrorKind::Malformed`] is also the plugin breaking a rule,
[`ErrorKind::InvalidInput`] the app's argument (an index that does not fit an `int32`, a text with a NUL, a
blob over [`MAX_BLOB_LEN`]), [`ErrorKind::Io`] and [`ErrorKind::Panicked`] the reader or
writer, and [`ErrorKind::NotFound`] a list the plugin does not have.

### Examples

The programs of every list:

```no_run
use tutti_vst3::{Inactive, Plugin};

fn program_names(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_vst3::Error> {
    let Some(units) = plugin.units() else { return Ok(Vec::new()) };
    let mut names = Vec::new();
    for list in units.program_lists() {
        let list = list?;
        for program in units.programs(list.id)? {
            names.push(format!("{}: {}", list.name, program?.name));
        }
    }
    Ok(names)
}
# let _ = program_names;
```

A unit that breaks a rule is that item's `Err`; the walk goes on and `len()` stays the plugin's count:

```no_run
use tutti_vst3::{Inactive, Plugin};

fn unit_names(plugin: &mut Plugin<Inactive>) -> Vec<String> {
    let Some(units) = plugin.units() else { return Vec::new() };
    units.units().filter_map(Result::ok).map(|unit| unit.name).collect()
}
# let _ = unit_names;
```

[`ErrorKind::Refused`]: ErrorKind::Refused
[`ErrorKind::Malformed`]: ErrorKind::Malformed
[`ErrorKind::InvalidInput`]: ErrorKind::InvalidInput
[`ErrorKind::NotFound`]: ErrorKind::NotFound
[`ErrorKind::Unsupported`]: ErrorKind::Unsupported
[`ErrorKind::WrongState`]: ErrorKind::WrongState
[`ErrorKind::OutOfMemory`]: ErrorKind::OutOfMemory
[`ErrorKind::Io`]: ErrorKind::Io
[`ErrorKind::Panicked`]: ErrorKind::Panicked

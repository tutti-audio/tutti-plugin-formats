# Reference: the modules of the binding

Each part of the binding has one section below. Every item is named from the crate root.

## Factory

The plug-in's factory and its initialization (`ARAFactory`, `initializeARAWithConfiguration`).

A [`Factory`] wraps the `ARAFactory` a plug-in owns: read-only data the glue crates hand over with
[`Factory::from_raw`], together with the owner that keeps it valid. [`Factory::initialize`] is the one
pair of calls ARA wants around everything else ("all calls on a factory may only be made between a single
call to initializeARAWithConfiguration() and another single call to uninitializeARA()"): it picks the
newest [generation](Generation) both sides speak and returns an [`Initialized`], which makes controllers.

### Release order

Strong holds, outermost first: each controller holds an `Initialized`, each kept value holds its
controller, and the app's handle holds the controller. So `uninitializeARA` runs only after the last
controller is gone, and the owner of the factory (the library) is released after it. `Drop` on the thread
that initialized is the clean path ([`Initialized::close`] is the same with an answer); a drop of the last
clone on another thread **leaks** the initialization and the library, as `tutti-clap`'s `Entry` does: the
plug-in's memory stays valid.

## Controller

The document controller: its life and the edit-cycle guard.

### Lifecycle

[`Initialized::create_controller`] makes a [`DocumentController`] on the main thread. It is `!Send`. The
model is changed inside an edit cycle, [`DocumentController::edit`], whose guard [`Edit`] holds the
controller `&mut`: a model change outside a cycle, a second cycle and a `store` while one is open do not
compile.

The controller's core is shared. The handle and every bound plug-in instance (what the format glue stores
in the plug-in it bound, see [`ExtensionInstance`]) hold it, so "rendering the plug-in, accessing its state or
showing its UI is only valid as long as the ARA document controller it has been bound is still alive".
[`close`](DocumentController::close) destroys it when no bound instance lives and gives the controller back
(with [`ErrorKind::Busy`]) while one does; a drop releases the handle's hold, and the **last** hold released
destroys the controller, on the thread it was made on (off it, the controller leaks and is counted).

Objects still in the tables at that point are destroyed by the binding, **leaf-first** (regions,
modifications, sources, sequences, contexts) inside one edit cycle, before `destroyDocumentController`: the
header makes that the host's duty ("The host must delete all objects associated with the document graph
before making this call").

### Forgotten guards

`mem::forget` of an [`Edit`] is safe Rust and leaks: the plug-in stays inside `beginEditing`. The binding
records the open cycle, so [`edit`](DocumentController::edit) and
[`notify_model_updates`](DocumentController::notify_model_updates) answer [`ErrorKind::Busy`] and the plug-in
is never put into an illegal state; [`close`](DocumentController::close) and `Drop` end the pending cycle
before they destroy anything.

## Host services

The interfaces the plug-in calls back (`ARADocumentControllerHostInstance`) and the services the app
chooses.

The C tables are `static`: every host function takes a controller host ref and no context pointer, so it
finds its controller in the registry. A callback runs under the controller's panic
guard; a ref that names nothing answers the C fallback and is counted.

### What is wired

| Interface | This piece |
|---|---|
| model updates | complete: notifications become [`Event`]s and [`Notices`], offered with [`HostServicesBuilder::with_model_updates`] |
| audio access | complete: the app's [`AudioAccess`] opens a reader per plug-in reader; reads run concurrently on the plug-in's threads, a read on a realtime thread answers silence before any lookup |
| archiving | complete: the app's stream is lent to the callbacks for the length of a [`store`](DocumentController::store) or [`restore`](Edit::restore); progress is a level in [`Notices`] |
| content access | complete, optional: [`HostServicesBuilder::with_content_access`]; events are checked before the plug-in sees them |
| playback controller | complete, optional: [`HostServicesBuilder::with_playback_requests`]; a render thread's request is counted and dropped before any lookup |

An absent optional interface tells the plug-in the host does not provide it; the audio access has no
default, because the app alone has the samples.

### Realtime threads

The header forbids these callbacks on a render thread, and the binding refuses one before any lookup, but
it can tell a render thread only by a mark: a thread inside a
[`RealtimeScope`](tutti_rt_scope::RealtimeScope). `tutti-clap`, `tutti-vst3` and `tutti-au` enter one around every
audio-thread call they make into a plug-in; **a thread the app runs a plug-in's processing on outside the
bindings must enter a `RealtimeScope` itself**. A callback from an unmarked render thread takes the registry's and the tables' locks (the header allows
these calls to block, but the plug-in broke the rule and nothing can detect it), and
[`realtime_reads`](Counts::realtime_reads), [`realtime_requests`](Counts::realtime_requests) and
[`wrong_thread_calls`](Counts::wrong_thread_calls) count marked threads only.

## Host content

Content the host gives the plug-in: the song's timeline (tempo map, bar signatures, key signatures, chords
of a musical context) and what the host knows of an audio source (a known tempo or key).

The app implements [`ContentAccess`] and offers it with
[`HostServicesBuilder::with_content_access`]; without it
the plug-in sees a null interface, which the header allows ("plug-in must check").

### Threads

"Its functions may only be called from `create...()` or `update...()` for the object currently
created/updated, or from `endEditing()` for any object": always the model thread. The binding checks the thread and not
the call, as the SDK's test host does: JUCE plug-ins read the song as they paint.
A callback on another thread is refused and counted in
[`off_model_thread`](Counts::off_model_thread); a thread inside a realtime scope is refused
before any lookup and counted in [`wrong_thread_calls`](Counts::wrong_thread_calls). The access is called with no binding lock held other than its own.

### What the binding checks

An event the app gives is checked before the plug-in sees it, and one that is not valid is answered
`NULL` and counted in [`bad_content`](Counts::bad_content): a number that is not finite, a name
with a NUL, a chord interval byte the header does not list (`0`, `1..=13`, `255`), or an event of another
content type than the reader's. (A volume outside `0..=1` and a bar signature with a zero side cannot be
written: the types refuse them.) A tempo map read whole with fewer than two points ("there must always be
at least 2 sync points") or whose first point is not at quarter 0 ("a tempo sync point given at quarter
0") is refused when the reader is made, and counted the same; so is a reader of the bar signatures, key
signatures or chords of a musical context whose tempo map (asked of the app whole) is not valid ("a valid
tempo map must be provided"). An event that is out of order is delivered and counted ("Event sort order is
by ...").

## Model

The model changes of an edit cycle: create, update and destroy of every object the header has.

The binding keeps no model of its own. The plug-in owns what an object means; the app owns identity and
tells the plug-in what changed. What the binding tracks per object is the table entry (the plug-in's ref,
the state) and the dependency counts the header's lifetime rules make mandatory:

* a musical context is destroyed only when no region sequence refers to it, a region sequence when no
  playback region and no renderer membership names it, an audio source when no audio modification
  refers to it, an audio modification when no playback region does, a playback region when no renderer
  names it. A destroy with dependents is [`Busy`](ErrorKind::Busy) and never reaches the plug-in.
* the counts follow `update_*` calls that move an object to another parent.
* an audio source's access is `Disabled`, `Enabled` or `Disabling`; its sample count, rate and channel
  count change only while access is disabled; deactivation for the undo history is ordered (modifications
  before their source, regions before their modification). A deactivated source or modification is not
  updated, and its content is not read, analysed or given an algorithm.

Every refusal happens **before the plug-in is reached**: a duplicate id or persistent id, an unknown id
([`NotFound`](ErrorKind::NotFound)), an argument the header forbids. `create` calls whose plug-in ref is
null or `-1` are [`Malformed`](ErrorKind::Malformed) and leave nothing behind. The calls themselves return
nothing in ARA, so the plug-in gives no refusal.

## Properties

The properties of each model object: plain values the app builds and hands in.

A properties value is borrowed for one call (the plug-in copies what it keeps), is `#[non_exhaustive]`
and is built with `new` and `with_x`. A name that is not set is a null pointer: "NULL if the host cannot
provide a name ... should not make up a dummy name". The ids of the objects a properties value refers to
(the musical context of a region sequence, the region sequence of a playback region) are resolved to the
plug-in's refs when the call is made; an id the controller does not hold is
[`NotFound`](ErrorKind::NotFound).

The binding writes the `structSize` of the part of each struct it implements, never `size_of`: every
field of the generations it speaks.

## Content

The content the plug-in reads and analyses: notes, the tempo map, bar signatures, tuning, key signatures and
chords of an audio source, an audio modification or a playback region.

The calls of a series are the header's: "isAudioSourceContentAvailable(), getAudioSourceContentGrade(),
createAudioSourceContentReader(), getContentReaderEventCount(), n times getContentReaderDataForEvent(),
destroyContentReader()", and "no other call to this document controller may be made in-between". Here

- [`content`](DocumentController::content) answers the first two at once with an [`Availability`], which
  the reader needs ("only be called after availability has been confirmed") and which names the object it
  was confirmed for;
- a [`ContentReader`] borrows the controller **mutably**, so no other call is possible while it lives (the
  borrow is the guarantee; a reader that was forgotten leaves every later call `Busy`), and its event type
  is the content type, so the type of an event is never guessed;
- the **time domain** follows the target: an audio source and an audio modification take a range in
  [`ModificationTime`], a playback region one in [`PlaybackTime`] (the header's "relative to the start of
  the audio source/modification" and "of the song").

## Values

Value types: ids, ranges the spec states as types, time ranges, flags and the channel arrangement.

## Archives

Archiving: [`DocumentController::store`], [`Edit::restore`], the filters, and the host's archiving callbacks.

The plug-in's archive is its state for the document. [`store`](DocumentController::store) writes to any
`Write + Seek + Send` and [`restore`](Edit::restore) reads from any `Read + Seek + Send`, given by value or by
`&mut`. The plug-in may use the archive ref only during that call ("the lifetime is implicitly defined"), so
the stream is lent to the callbacks **for the call** through a `Guarded` slot. A callback that arrives after the
call returned (a stashed ref) finds the slot closed, answers `kARAFalse` without touching the app and is
counted in [`Counts::late_archive_calls`].

### Threads

The header names no thread for the archive callbacks: only "from storeObjectsToArchive()" and
"from restoreObjectsFromArchive()". The plug-in may use a worker thread to compress, so a callback from any
non-realtime thread is served; calls are serialised on the stream with a `try_lock`, and a call that finds
the stream busy answers `kARAFalse` and is counted in
[`Counts::concurrent_archive_calls`].

### Failures

The first failure of the stream (an `io::Error`, or a panic of its `read` or `write`) is kept, every later
callback answers `kARAFalse` without reaching the app, and the operation's [`Error`] carries it as its
source ([`Io`](ErrorKind::Io), [`Panicked`](ErrorKind::Panicked)). A plug-in that answers `false` with no
failure of the stream recorded is [`Refused`](ErrorKind::Refused): it could not decode the archive.

### Reading and writing

A read is zero-filled first, and a read past the end of the archive answers `kARAFalse` (the header calls
it "a programming error (and should thus be asserted by the host)": the binding raises the host's assert
`InvalidArgument`, counted in [`Initialized::assertions`]). A write is
complete (ARA has no partial write); a write past the end of what was written zero-fills the skipped range
("any range of bytes that was skipped when writing should be filled with 0 by the host").

## Audio access

Audio access: the app gives the plug-in the samples of its audio sources.

The app implements [`AudioAccess`] and gives it to [`HostServices::builder`].
When the plug-in asks for a reader of a source, the binding asks the app for an [`AudioReader`]; each read
of the plug-in becomes a call of that reader's [`read`](AudioReader::read).

### Threads

The header lets the plug-in read "from any non-realtime thread (including threads for offline rendering),
but not from more than one thread per reader at the same time". So:

- reads of different readers run concurrently, each on the plug-in's thread; the binding holds no lock
  across an app call except the one reader's own, taken with `try_lock`;
- a second thread inside one reader is refused (the read answers `kARAFalse` with silence) and counted in
  [`concurrent_reads`](Counts::concurrent_reads);
- a read on a thread inside a realtime scope is answered silence before any lookup, and counted in
  [`realtime_reads`](Counts::realtime_reads) (process-wide: a controller cannot be looked up without a lock) and in
  [`thread_realtime_reads`], from which a host tells the plug-in whose `process` it ran. The header allows a read in
  offline rendering, where `tutti-clap`, `tutti-vst3` and `tutti-au` enter no scope;
- a reader is created only on the model thread; a creation on another is refused and counted in
  [`off_model_thread`](Counts::off_model_thread). The header names the "audio source management" calls and `endEditing`,
  but JUCE plug-ins make their playback renderer's reader as they are activated, so the call is not checked.

### Failure

A read that fails answers `kARAFalse` and leaves silence in the buffers (the header: "in case of failing in
this call, the buffers must be filled with silence"); the binding zeroes the buffers before the app's read
and again after a failure, so an app that writes only the samples it has gets silence for the rest, which is
also what the header asks of a read past either end of the source. The app's [`ReadError`] reaches the app
again as a [`ReadFailure`] in [`Notices`]: the header makes the host responsible for
telling the user. A panic in the app's read is caught and counted; the reader answers every later read
`kARAFalse`.

## Processing algorithms

Processing algorithm selection: the algorithms a plug-in offers for its analysis, which one an audio source
uses, and the request to use another.

The header's group (`getProcessingAlgorithmsCount`, `getProcessingAlgorithmProperties`,
`getProcessingAlgorithmForAudioSource`, `requestProcessingAlgorithmForAudioSource`) is optional as a whole:
"If this optional method is not implemented or the call returns 0, then the plug-in does not support
algorithm selection through the host and the other related functions below must not be called", and the
other three "must be implemented if getProcessingAlgorithmsCount() is implemented". So

- a plug-in without the count, or with a count of 0, offers no algorithms: [`processing_algorithms`] is
  empty and the other two calls are [`Unsupported`](ErrorKind::Unsupported) without reaching the plug-in;
- a plug-in that has the count and lacks any of the three is [`Malformed`](ErrorKind::Malformed), whatever
  its count is.

An [`AlgorithmIndex`] comes only from [`processing_algorithms`](DocumentController::processing_algorithms)
or [`algorithm_for`](DocumentController::algorithm_for), so a request names an algorithm the plug-in listed;
the request still checks the index against the count, because an index of another controller's plug-in may
be past it.

[`processing_algorithms`]: DocumentController::processing_algorithms

## Playback

The plug-in asks the host to start, stop or move playback (`ARAPlaybackControllerInterface`).

The header: "The functions in this interface may be called concurrently, but not from render-threads. The
host may choose to ignore any of these requests." So the callback

1. checks for a realtime scope first, before any lookup: such a request is counted in
   [`realtime_requests`](Counts::realtime_requests) (process-wide, since finding the controller takes a lock) and
   dropped, touching neither the registry nor any table;
2. otherwise finds the controller and queues the request in a queue of the capacity the app chose with
   [`with_playback_requests`](HostServicesBuilder::with_playback_requests). A position and a cycle
   range are levels (the latest of each is kept, so the newest is never the one lost); start, stop and
   enabling the cycle are commands, kept in order, and a full queue drops the newest and counts it in
   [`playback_requests_lost`](Counts::playback_requests_lost);
3. the app drains the queue with [`events`](DocumentController::events) as
   [`Event::PlaybackRequest`], and decides what to do: the current state of
   playback travels through the companion API, not through ARA.

## Head and tail times

The head and tail time of a playback region, which the plug-in may be asked for from a render thread.

`getPlaybackRegionHeadAndTailTime` "can be called either from the model thread or from any (realtime or
offline) audio rendering thread" (`ARAInterface.h` line 2864). A [`HeadTailTimes`] is the handle a render
thread holds for one playback region; [`DocumentController::head_tail_times`] makes it on the control side.

### No lock, no allocation, no registry

[`HeadTailTimes::get`] takes no lock, allocates nothing and frees nothing, and never reaches the registry
or the controller's tables: they are mutexes, and the registry lookup clones an `Arc`. It reads only
words the handle's own `Arc` keeps alive (the module's `HeadTailShared`), whose cells are allocated once,
when the controller is made, and never move or shrink; their number is
[`max_regions`](HostServicesBuilder::with_max_regions). A render thread is, as everywhere in this
crate, a thread the app marked with a [`RealtimeScope`](tutti_rt_scope::RealtimeScope):

* **Clone and drop a `HeadTailTimes` on the control side.** A clone bumps an `Arc`, and the last drop frees
  the shared words; a drop inside a realtime scope panics in a debug build ([`ControlDrop`]). Hand the render
  thread a `&HeadTailTimes`.
* The plug-in's call is an `extern "C"` function: a panic of a plug-in written in Rust aborts at its boundary
  and no guard here could catch it, so none is built.

### The protocol

Every region has a **cell** (the slot of its entry in the controller's table): `state` is
`generation:32 | live:1` and `plugin_ref` the plug-in's ref of it. There is one `inflight` count and one
`live` flag for the controller.

* **`get`** adds one to `inflight`, fences (`SeqCst`), and compares the cell's whole `state` word with the
  handle's own `(generation, live)` and reads `live`. A mismatch (a destroyed region, a slot reused by
  another region, a closed controller) gives the count back and answers `None`. Otherwise it reads
  `plugin_ref`, calls the plug-in, and gives the count back with `Release`.
* **`publish`** (a region was created) writes `plugin_ref`, then `state` with `Release`.
* **`retire`** (a region is about to be destroyed) stores `(generation, dead)`, fences (`SeqCst`) and waits
  until `inflight` reads zero (an `Acquire` load), and only then does the control side call
  `destroyPlaybackRegion`. **`close`** does the same with `live`, before `destroyDocumentController`.

The two fences make the store-then-load pairs a total order: either `get` sees the region dead, or the
destroying thread sees `get`'s count and waits for it; the `Release`/`Acquire` on `inflight` orders the plug-in
call before the destroy that follows it. The wait is bounded by the calls already inside the plug-in on
render threads (a call is short and does not block, by the header), takes no lock, and runs on the control
side. One count per controller is coarse (a destroy also waits for a `get` of another region) and simple.

### The loom models

They run the shipped `HeadTailShared` under `cfg(loom)`, with a "plug-in" that is an `extern "C"` function
reading loom cells (its memory), so an access the protocol does not order is a race loom reports. Each starts
the render thread **before** the control side publishes, retires or closes (`thread::spawn` is itself an
ordering edge, so a thread started after would see the writes whatever the orderings are). Loom runs in CI
only; the weakenings below are what each model's cells and assertions are built to catch:

* `loom_head_tail_times_publish`: `publish`'s `Release` store of `state`, or `get`'s `Acquire` load of it,
  weakened: `get` sees the region live and reads an unwritten `plugin_ref` or the plug-in's memory before
  it was written.
* `loom_head_tail_times_retire_and_reuse`: either `SeqCst` fence (in `get`, in the drain), `get`'s
  `Release` count-back, the drain's `Acquire` load, a drain that does not wait, or a compare of the `live`
  bit only (a stale handle answered from the next region of the slot): the plug-in frees and rewrites the
  region's memory while `get` reads it, or `get` answers the next region's value for the old handle.
* `loom_head_tail_times_close`: the same fences and orderings with `close`: the plug-in's code is unloaded
  (a loom cell written) while `get` is inside it, or `get` calls it after the unload (it asserts it is
  loaded).

They do not cover the chunk-free table (there is none: the cells are a fixed slice), the handle's `Arc`
(a count, never freed on a render thread) or the plug-in's own code.

[`DocumentController::head_tail_times`]: DocumentController::head_tail_times
[`ControlDrop`]: tutti_rt_scope::ControlDrop

## Roles

Plug-in instance roles: what a plug-in instance bound to a document controller does for it.

A format glue (the `clap`, `vst3` and `au` modules of the cargo features of those names) binds a plug-in instance to a controller
with the `known` and `assigned` [`Roles`], and gets an [`ExtensionInstance`]: the handle of the instance's role
interfaces. The binding checks what the plug-in answers (see [`Roles`]) before it gives the handle.

### The views

* [`PlaybackRenderer`]: which playback regions the instance renders. The calls "must only be made when the
  plug-in is not in render-state" (`ARAInterface.h` line 3484), which is *not active*, so the view holds the
  `&mut` borrow of the plug-in in its not-active type for as long as it lives: `activate` takes the plug-in
  by value, so it cannot run while a view exists. It is made by the glue's `clap::playback_renderer`, `vst3::playback_renderer` or `au::playback_renderer` function, which refuses a
  plug-in other than the one bound, the companion API included.
* [`EditorRenderer`] (`ExtensionInstance::editor_renderer`): regions or sequences, "may be called while active"
  (line 3542), so it needs no such borrow. Regions and sequences are not mixed on one instance
  ("Hosts should not mix both types of call on a single plug-in instance", line 3537): a mix is refused.
* [`EditorView`] (`ExtensionInstance::editor_view`): the selection and the hidden sequences, for the plug-in's editor.

A region or a sequence an instance names cannot be destroyed (`Busy`) until the instance stops naming it; "the
host is not required to remove the playback regions before destroying the plug-in" (line 3498), so the
memberships are cleared when the kept value drops, which is when the plug-in instance is destroyed.

### Latency

"The plug-in's latency must be read after the bind" (the ARA SDK's documentation, section "Rendering"): the
latency a plug-in reports before it is bound can differ, so read it with the format's own query (`tutti-clap`,
`tutti-vst3` and `tutti-au` say when) after the glue's `bind` and again after the first
[`add_region`](PlaybackRenderer::add_region) of a playback renderer.

## Events

What the plug-in tells the host (§ model updates): levels in [`Notices`] and the coalesced dirty records
in [`Event`]s.

The plug-in sends the notifications only from inside `notifyModelUpdates`, and any number of them. "Plug-ins
must send this notification reliably to avoid data loss when hosts rely on it in order to optimize saving ARA
data only when it has actually changed", so the dirty records **coalesce** (a source, a modification or a
region has one record, whose range is the union of the ranges reported and whose "remains unchanged" flags
are the intersection) and a record is not lost however many arrive.

The one thing that removes a record is the host destroying the object it names: the host made that change
itself, so it already knows its document changed. In short, a dirty record is never lost for a live object,
and an object the host destroyed has no pending record.

## Assertions

The assert function: the one global the plug-in may call from any thread.

`ARAInterfaceConfiguration::assertFunctionAddress` points to a **writable cell**: "Be aware that this is a
pointer to a function pointer ... This indirection is necessary so that plug-ins can inject their debug
code if needed. The pointer must be the same for all instances that use the same API generation." So there
is one cell per generation, a `static` of atomic type, holding this module's handler (or null when the
app turned asserts off). The last `uninitialize` of a generation puts the handler back, so another
plug-in's later assert never calls into a library that is unloaded.

The handler may run on a render thread: it counts with atomics, keeps the first diagnosis in a fixed
buffer of atomic words (no lock: a `Mutex` allocates its OS lock on first use on macOS), and logs only when the thread is not inside a realtime scope. A panic inside it
is caught and counted; nothing unwinds into C. The assert is a **debug facility, never a failure
channel**: "it must never be used for flow control in a shipping product", and a release plug-in does not
call it. This binding never asserts to the plug-in.

## Licensing

The plug-in's licence state for headless use: `isLicensedForCapabilities`.

"If using ARA plug-ins for regular editing, their UI is shown and they can implement all license handling
fully transparent for the host within their regular UI. If however the host is using the plug-in as internal
engine for analysis (e.g. audio-to-MIDI conversion) or for time-stretching, it will typically not open the
plug-in UI, and accordingly must then deal with potentially missing licenses". The call is optional: a
plug-in without it has no licence to check, and both methods answer `true` without a plug-in call.

Two methods, named for what they do: [`is_licensed`](DocumentController::is_licensed) only asks, and
[`is_licensed_with_activation`](DocumentController::is_licensed_with_activation) lets the plug-in run a
modal licensing dialog.

## A plug-in in another process

An app that runs the plug-in in one process and its own document in another keeps the binding on the plug-in's
side and sends it the calls. What this crate gives for that:

- With the `serde` feature, the values that cross implement `Serialize` and `Deserialize`: ids, properties,
  filters, view selections, content events and grades, events and notices, counts, algorithms, assertions,
  archive facts, [`ReaderFormat`], [`FactoryInfo`], [`ServiceFacts`], [`HeadTail`] and [`Error`]. A type with
  an invariant is read back through its check. Properties and [`PersistentId`] borrow their strings from the
  bytes, so the format must be able to lend them.
- [`Edit::suspend`] and [`DocumentController::resume_edit`] keep one edit cycle open between messages.
- [`HostServices::facts`], [`audio_access`](HostServices::audio_access) and
  [`with_content`](HostServices::with_content) let the app's side send what its services offer and answer the
  other side's questions; [`HostServicesBuilder::with_playback_notify`] tells the plug-in's side that a
  playback request waits.
- [`EventQueue`] queues the events and notices that arrived as the controller queues its own.
- [`AudioBuffers::from_f32`] and [`from_f64`](AudioBuffers::from_f64) call an [`AudioReader`] on memory of
  the app's own.
- [`Error::new`] makes the app's own refusals.

## Error details

The crate's error: what sort of failure it was, and why.

[`Error`] is the shape of `tutti-clap`'s: an [`ErrorKind`] (match on it to decide what to do), a reason
(`"<call>: <what happened>"`, a sentence that names the call and the rule it broke) and, when there is
one, a source. `Display` is the reason and omits the source.

A refusal the binding makes itself happens **before** the plug-in is reached and is
[`InvalidInput`](ErrorKind::InvalidInput) (a duplicate id, an argument the header forbids) or
[`Busy`](ErrorKind::Busy) (a destroy with dependents, a close while a kept value lives, a model call
while an edit cycle is left open). [`Malformed`](ErrorKind::Malformed) is the plug-in's fault. ARA's
edit-cycle calls return nothing, so the plug-in gives no refusal: [`Refused`](ErrorKind::Refused) is only
for the two calls that answer a boolean or a null.

```
use tutti_ara::ErrorKind;

// Match on the kind to decide what to do; its text is for people.
fn worth_retrying_after_the_reader_is_closed(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::Busy)
}
assert!(worth_retrying_after_the_reader_is_closed(ErrorKind::Busy));
assert!(!worth_retrying_after_the_reader_is_closed(ErrorKind::NotFound));
assert_eq!(ErrorKind::NotFound.to_string(), "not found");
```





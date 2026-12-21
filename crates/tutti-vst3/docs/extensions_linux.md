# Reference: the extensions of Linux

## Run loop

`Linux::IRunLoop` (`iplugview.h:278-290`): the timers and file descriptors a plugin asks the host to run
(Linux only).

Linux has no global event loop a plugin's editor can join, so the host gives it one: a plugin registers an
`ITimerHandler` with a period (`registerTimer`) or an `IEventHandler` with a descriptor
(`registerEventHandler`), and the host calls them on the main thread. The binding keeps the registrations
and starts no thread and no timer: the app drives them from its own loop with [`RunLoop`], which tells it
when the next timer is due and which descriptors to watch, and which the app calls when the time has come
or a descriptor is readable.

The run loop is reached from two objects of the plugin's instance: the host context passed to
`initialize` (so a plugin without an editor has one, `iplugview.h:270-271`) and the `IPlugFrame` of a view.
Both need [`HostExtensions::RUN_LOOP`] to be offered; without it
every call answers `kNotImplemented`. The run loop of the factory's context (`setHostContext`,
`iplugview.h:270-272`) is **missing work**, like Wayland: a run loop shared by every plugin of a path has
no instance to attribute a timer to, so it needs a design of its own.

### Using it

1. Offer [`HostExtensions::RUN_LOOP`] with
   [`Host::with_extensions`].
2. After [`Changed::TIMERS`] or [`Changed::FDS`]
   shows in [`Notices::changed`], read the [`deadline`](RunLoop::deadline)
   and the [`fds`](RunLoop::fds) of [`Plugin::run_loop`] and set the
   app's own timer and descriptor watches to match.
3. When the deadline has passed, call [`poll`](RunLoop::poll) with the time; when a descriptor is
   readable, call [`fd_ready`](RunLoop::fd_ready) with it. Both are `[main-thread]` and run the
   plugin's handlers inside the call. [`RunLoop`] is `!Send`, so the loop is the thread that made the plugin.

### What the host must do

Offering the flag promises the plugin its timers run until it unregisters them and its descriptors are
watched for readability. A timer is first due one period after the plugin registered it (by the clock, not by
the `now` of [`poll`](RunLoop::poll)). It fires at most once per `poll`, so a loop that falls behind is not
answered with a burst; the next due time is `now` plus the period. The binding `addRef`s
each handler it stores and releases it when the plugin unregisters it, when the view that registered it
ends (a handler registered through the host context ends with the plugin instead), or when the plugin is
dropped, on the main thread; it never closes a descriptor, which is the plugin's.

The registration calls answer as the header allows: a handler registered again replaces its timer's period
(a descriptor registered again for the same handler is one registration), a period of 0 or a negative
descriptor is `kInvalidArgument`, and unregistering a handler that is not registered answers `kResultFalse`.
A registration or unregistration raises [`Changed::TIMERS`] or
[`Changed::FDS`].

A handler may register or unregister handlers (its own, or another's) from inside its callback. Each pass
of [`poll`](RunLoop::poll) and [`fd_ready`](RunLoop::fd_ready) works on a snapshot that holds its own
reference to each handler and the registration it was taken with, and calls a handler only while that
registration is still there: a handler unregistered by an earlier callback of the same pass is not called,
and a handler registered later at the address of one released is a registration of its own.

The [`Timers`] and [`Fds`] guards hold the tables: while one lives, the plugin's registration calls are
refused (they answer `kResultFalse`) and counted in
[`Counts::busy_calls`]. Drop a guard before the
app's event loop runs.

### Errors

No call of this module returns an error: a registration the plugin makes is answered with its `tresult`
(`kNotImplemented` when the run loop is not offered, `kInvalidArgument` for a null handler, a period of 0 or
a negative descriptor, `kResultFalse` while a guard holds the tables, off the main thread and for a handler
that is not registered), and a call made off the main thread is counted in
[`Counts::wrong_thread_calls`].

### Examples

The app's own poll loop: offer the run loop, then each turn wait until the plugin's next deadline or until
one of its descriptors is readable, and hand both to the plugin:

```no_run
use std::os::fd::RawFd;
use std::time::Duration;
use tutti_vst3::{Host, HostExtensions};
use tutti_vst3::{Inactive, Plugin};
use web_time::Instant;

# fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
let host = Host::new(main, "my host")?.with_extensions(HostExtensions::RUN_LOOP);
# let _ = host;
# Ok(()) }

/// What the app's poller waits on: the descriptors, and how long at most.
fn to_watch(plugin: &mut Plugin<Inactive>) -> (Vec<RawFd>, Option<Duration>) {
    let run_loop = plugin.run_loop();
    let timeout = run_loop
        .deadline()
        .map(|due| due.saturating_duration_since(Instant::now()));
    (run_loop.fds().iter().collect(), timeout)
}

/// One turn after the poller woke: `ready` are the descriptors it found readable.
fn turn(plugin: &mut Plugin<Inactive>, ready: &[RawFd]) {
    let mut run_loop = plugin.run_loop();
    for fd in ready {
        run_loop.fd_ready(*fd);
    }
    let called = run_loop.poll(Instant::now());
    # let _ = called;
}
# let _ = (to_watch, turn);
```

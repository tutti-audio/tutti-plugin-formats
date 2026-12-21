# Reference: the extensions of unix

## Posix fd support extension

`posix-fd-support.h`: file descriptors a plugin asks the host to watch (unix).

The binding keeps the registrations ([`Plugin::fds`]) and raises
[`Changed::FDS`] when they change; it never polls. The app watches the
descriptors in its own loop and calls [`PluginPosixFdSupport::on_fd`] when one is ready.

A plugin that waits on a socket or a pipe on the main thread asks the host to watch the descriptor in the
host's own event loop instead of blocking. The module exists on unix only.

### Using it

1. Offer [`HostExtensions::POSIX_FD_SUPPORT`] with
   [`Host::with_extensions`].
2. After [`Changed::FDS`] shows in
   [`Notices::changed`], read [`Plugin::fds`]
   and set the app's watches to match: each entry is a descriptor and the [`PosixFdFlags`] the plugin
   wants (a registration, a modification and an unregistration all raise the same flag).
3. When a descriptor is ready, call [`PluginPosixFdSupport::on_fd`] with it and the flags that happened,
   on the main thread. Get the view from
   [`Plugin::posix_fd_support`] on an
   [`Inactive`] or [`Active`] plugin.

### What the host must do

The flag promises the plugin its descriptors are watched until it unregisters them. The callback is
level-triggered ([`PosixFdFlags`]): a descriptor that stays writable keeps producing `on_fd` until the
plugin modifies its registration to drop [`WRITE`](PosixFdFlags::WRITE). The binding never closes a
descriptor: it belongs to the plugin.

The [`Fds`] guard holds the table: while it lives, the plugin's `register_fd`, `modify_fd` and
`unregister_fd` are refused, and so is every other main-thread host call that needs the same state
(`track_info.get`, the mini-curve hints, any command a plugin queues); each is counted in
[`Counts::busy_calls`].

### Examples

Report every watched descriptor as readable:

```no_run
use tutti_clap::PosixFdFlags;
use tutti_clap::{Inactive, Plugin};

fn ready(plugin: &mut Plugin<Inactive>) {
    let watched: Vec<_> = plugin
        .fds()
        .iter()
        .filter(|(_, wanted)| wanted.contains(PosixFdFlags::READ))
        .map(|&(fd, _)| fd)
        .collect();
    if let Some(mut support) = plugin.posix_fd_support() {
        for fd in watched {
            support.on_fd(fd, PosixFdFlags::READ);
        }
    }
}
```

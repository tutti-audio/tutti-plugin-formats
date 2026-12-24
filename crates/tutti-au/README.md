# tutti-au

A safe Rust binding to Audio Units, versions 2 and 3, for **hosts** on macOS: list the units the system knows, make a
plugin, set its buses, activate it and render blocks of audio, MIDI and parameter changes, and read what the plugin tells
its host. Both versions are used through Apple's `AUAudioUnit`. On other systems the crate is empty.

Audio Units is Apple's plugin format; Apple does not make or endorse this crate.

It follows `tutti-clap`'s design: the plugin's lifecycle is a typestate (`Inactive`, `Active`), activation splits it into
a main-thread `Plugin` and a real-time `Processor`, a call a state or thread forbids does not compile or is refused with
a named error, and the binding holds no policy: it starts no thread and opens no audio device.

```rust,ignore
use tutti_au::Component;

for component in Component::all() {
    println!("{} {}", component.id(), component.name());
}
```

A unit is made in the system's own time: `Component::instantiate` returns at once, and the plugin is there after the main
thread's run loop has turned. The crate documentation has a whole first host, the threads each type belongs to and what
is not offered. See `examples/au_list_plugins.rs`, `examples/au_offline_render.rs` and `examples/au_open_view.rs`.

Not yet on crates.io: depend on the repository by commit, with Rust 1.100 or newer (edition 2024); see "Installing" in
the [repository README](https://github.com/tutti-audio/tutti-plugin-formats#installing).

A version 2 unit runs in your app's process: the binding makes every call checkable from safe Rust, but cannot make a
plugin's own code safe. A version 3 unit usually runs in a process of its own; the system
decides, and `Plugin::is_loaded_in_process` tells.

One Cargo feature, off by default: `serde` (the plain data types).

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

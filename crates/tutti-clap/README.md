# tutti-clap

A safe Rust binding to [CLAP](https://github.com/free-audio/clap) 1.2.10, the CLever Audio Plugin API, for **hosts**:
load a `.clap` library, list its plugins, create, activate and process them, and read what a plugin asks of its host.

It is a plain mirror of CLAP's own design: CLAP's names (minus `clap_` and `get_`), one module per CLAP header, CLAP's
threading rules as types (a call off its thread or state does not compile). It holds no policy: it starts no thread,
scans no directory and opens no audio device.

```rust,no_run
use tutti_clap::entry::Entry;

let entry = Entry::open("/usr/lib/clap/example.clap")?;
let factory = entry.plugin_factory().expect("a plugin factory");
for descriptor in factory.descriptors() {
    println!("{}", descriptor?);
}
# Ok::<(), tutti_clap::Error>(())
```

The crate documentation has an "I want to..." index, the full lifecycle, the threading model, the host-side poll loop,
how to act on a plugin's requests (restart included), the error table and a runnable first host. See
`examples/list_plugins.rs`, `examples/offline_render.rs` and the two-thread `examples/realtime_host.rs`.

Not yet on crates.io: depend on the repository by commit, with Rust 1.100 or newer (edition 2024); see "Installing" in
the [repository README](https://github.com/tutti-audio/tutti-plugin-formats#installing).

Loading a plugin library runs its code: the binding makes every call checkable from safe Rust, but cannot make a
plugin's own code safe.

Cargo features, both off by default: `unstable-drafts` (CLAP's draft extensions, outside semver) and `serde` (the
plain data types).

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

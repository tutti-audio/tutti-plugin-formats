# tutti-au

[![CI](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/Cargo.toml)

Load and play Apple's Audio Unit plugins from a Rust program on macOS.

A plugin is an instrument or an effect that runs inside another program, the host. With this crate
your program can be that host:

- list the Audio Units of the Mac, of versions 2 and 3
- load one, send it audio, notes and parameter changes, and get audio back
- show the plugin's own window
- save its settings and load them again

Audio Units is Apple's plugin format; Apple does not make or endorse this crate.

To host CLAP and VST 3 plugins as well through one API, use
[tutti-plugin](https://github.com/tutti-audio/tutti-plugin), which is built on top of this crate.

## Example

The crate is not on crates.io yet, so depend on it from git:

```toml
[dependencies]
tutti-au = { git = "https://github.com/tutti-audio/tutti-plugin-formats" }
```

To stay on one version of the code, add `rev = "<a commit of main>"`. The repository's
[README](https://github.com/tutti-audio/tutti-plugin-formats#installing) says more.

This lists the units of the Mac:

```rust,no_run
use tutti_au::Component;

fn main() {
    for component in Component::all() {
        let name = component.name().unwrap_or_default();
        println!("{}  {name}", component.id());
    }
}
```

The crate documentation (`cargo doc --open -p tutti-au`) shows how to load one and play audio
through it. The [`examples`](examples) folder renders a sine wave through a unit
(`au_offline_render`) and opens a unit's window (`au_open_view`).

## Good to know

- On other systems the crate is empty.
- Loading a plugin runs its code, so load only plugins you trust. A version 2 unit usually runs
  in your program's process; you can ask for a separate one, which the system may not give. A
  version 3 unit usually runs in a process of its own.
- The window of a unit in another process needs your program to have its `NSApplication`, which
  this crate does not make.
- The `serde` feature (off by default) lets you save the crate's plain data types.
- Needs Rust 1.100 or newer.

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

# tutti-clap

[![license](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue)](#license)
[![rust](https://img.shields.io/badge/rust-1.100%2B-orange)](https://github.com/tutti-audio/tutti-plugin-formats#installing)
[![ci](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml)

Load CLAP audio plugins and run them inside your program.

- List the instruments and effects in a `.clap` file.
- Send a plugin audio and notes, and get its sound back.
- Change its settings, save and restore them, and open its window.

It is a safe Rust binding to the host side of [CLAP](https://github.com/free-audio/clap) 1.2.10, the
CLever Audio Plugin API. A *host* is the program that loads plugins. The binding starts no thread, scans
no folder and opens no audio device: your program does.

## Example

```toml
[dependencies]
tutti-clap = { git = "https://github.com/tutti-audio/tutti-plugin-formats", rev = "<commit>" }
```

```rust,no_run
use tutti_clap::Entry;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let entry = Entry::open("/usr/lib/clap/example.clap")?;
    let factory = entry.plugin_factory().ok_or("no plugins in this file")?;
    for descriptor in factory.descriptors() {
        println!("{}", descriptor?);
    }
    Ok(())
}
```

Loading a plugin runs its code: the binding checks every call you make, but cannot make a plugin's own
code safe.

## More

`cargo doc --open -p tutti-clap` has a complete first host that plays a block of audio, the life of a
plugin, the threading rules and the errors. The `examples/` folder has a plugin lister, an offline
render and a two-thread real-time host.

The crate is not on crates.io yet: depend on the repository by commit, as described under
[Installing](https://github.com/tutti-audio/tutti-plugin-formats#installing). It needs Rust 1.100 or
newer.

Cargo features, both off by default: `unstable-drafts` (CLAP's draft extensions, outside semver) and
`serde` (the plain data types).

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

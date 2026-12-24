# tutti-plugin-formats

Safe Rust bindings to audio plugin formats, for hosts. One crate per format, each a plain mirror of its format's own
design; none shares a type with another, and none holds hosting policy (no threads, no event loop, no plugin scan, no
audio device).

| Crate | Format | Docs |
|---|---|---|
| [`tutti-clap`](crates/tutti-clap) | [CLAP](https://github.com/free-audio/clap) 1.2.10 | [docs.rs](https://docs.rs/tutti-clap) |
| [`tutti-vst3`](crates/tutti-vst3) | VST® 3 (SDK 3.8.0) | [docs.rs](https://docs.rs/tutti-vst3) |
| [`tutti-au`](crates/tutti-au) | Audio Units, versions 2 and 3, on macOS | [docs.rs](https://docs.rs/tutti-au) |
| [`tutti-ara`](crates/tutti-ara) | ARA 2.3 (Audio Random Access), over CLAP, VST 3 or Audio Units | [docs.rs](https://docs.rs/tutti-ara) |

VST is a registered trademark of Steinberg Media Technologies GmbH. ARA Audio Random Access is a registered trademark of
Celemony Software GmbH; `tutti-ara` is not made, endorsed or certified by Celemony.

## Status

Pre-1.0 (`0.1.0`): not yet published to crates.io, and the `tutti-*` dependencies are pinned by git revision until they
are. CLAP's draft extensions are behind the `unstable-drafts` cargo feature and outside `tutti-clap`'s semver promise.
The minimum Rust version is in `Cargo.toml` (`rust-version`) and equals the toolchain in `rust-toolchain.toml`.

## Installing

`tutti-clap`, `tutti-vst3`, `tutti-au` and `tutti-ara` are not on crates.io yet: depend on the repository, pinned to a commit.

```toml
[dependencies]
tutti-clap = { git = "https://github.com/tutti-audio/tutti-plugin-formats", rev = "<a commit of main>" }
# CLAP's draft extensions and serde for the plain data types are cargo features, both off by default:
# tutti-clap = { git = "...", rev = "...", features = ["unstable-drafts", "serde"] }
tutti-vst3 = { git = "https://github.com/tutti-audio/tutti-plugin-formats", rev = "<a commit of main>" }
# `serde` for the plain data types and `moduleinfo` (read a bundle's moduleinfo.json) are cargo features, off by default.
tutti-au = { git = "https://github.com/tutti-audio/tutti-plugin-formats", rev = "<a commit of main>" } # macOS; `serde` too
tutti-ara = { git = "https://github.com/tutti-audio/tutti-plugin-formats", rev = "<a commit of main>" }
```

- **Rust.** Edition 2024, `rust-version = "1.100"` (the pinned development toolchain, `rust-toolchain.toml`). The
  toolchain file applies only inside this repository: an app that depends on it needs a compiler of 1.100 or newer,
  and `rustup` does not pick one for it.
- **Git dependencies.** The crate's own `tutti-*` dependencies (`tutti-units`, `tutti-buffers`, `tutti-events`, the
  MIDI and real-time crates) are git revisions too, until they are on crates.io. Use them through this crate's
  re-exports (`tutti_clap::tutti_units`, `tutti_vst3::tutti_buffers`, ...): the app then gets the revision this
  crate was built against and never two copies of a type.
- **`serde` feature.** It derives the traits on the crate's types and nothing more: an app that names
  `Serialize` or `Deserialize` itself, or picks a format, depends on `serde` (and the format's crate) as well.

## Quick start

```bash
cargo run -p tutti-clap --example clap_list_plugins -- path/to/plugin.clap
cargo run -p tutti-clap --example clap_offline_render -- path/to/plugin.clap [plugin-id] [blocks]
cargo run -p tutti-clap --example clap_realtime_host -- path/to/plugin.clap [plugin-id] [restart]

cargo run -p tutti-vst3 --example vst3_list_plugins -- path/to/Plugin.vst3
cargo run -p tutti-vst3 --example vst3_offline_render -- path/to/Plugin.vst3 [class name] [blocks]
cargo run -p tutti-vst3 --example vst3_realtime_host -- path/to/Plugin.vst3 [class name] [restart]

# On macOS, by the three codes the first one prints:
cargo run -p tutti-au --example au_list_plugins
cargo run -p tutti-au --example au_offline_render -- aufx dely appl [blocks]
cargo run -p tutti-au --example au_open_view -- aufx dely appl [seconds]
```

`list_plugins` prints a library's descriptors; `offline_render` runs a sine wave through a plugin and prints the peak
of its output; `realtime_host` does it on two threads (a main thread that polls and an audio thread), carrying a
parameter change across without allocating, and restarts the plugin when it asks (or when run with `restart`). The `tutti-vst3` examples do the same for a `.vst3`
bundle or library; its `realtime_host` also carries the plugin editor's own parameter edits to the audio thread.
Loading a plugin library runs its code: use only libraries you trust. The crate documentation
(`cargo doc -p tutti-clap --open`, `cargo doc -p tutti-vst3 --open`, `cargo doc -p tutti-au --open` on macOS) has the lifecycle, the threading model, the
host-side poll loop and a first host as a runnable example.

## Testing

The tests and the doctests load a test plugin the workspace builds (`testing/`). Cargo builds only a
dev-dependency's rlib, so build the plugins' libraries first:

```bash
cargo build -p tutti-clap-test-plugin -p tutti-vst3-test-plugin --all-features
cargo build -p tutti-ara-test-shell --lib --examples
cargo nextest run --workspace --all-features   # not `cargo test`: nextest isolates each test
cargo test --workspace --all-features --doc    # nextest does not run doctests
cargo build --workspace --examples
```

A missing plugin library fails the tests; it never skips them. Run the same with and without `--all-features`: the
drafts are absent without it. CI (`.github/workflows/ci.yml`) is the list of what must pass, including the loom
model of the notice protocol (the `loom` job) and clippy for the macOS and Windows targets.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

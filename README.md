# tutti-plugin-formats

Safe Rust bindings to audio plugin formats, for hosts. One crate per format, each a plain mirror of its format's own
design; none shares a type with another, and none holds hosting policy (no threads, no event loop, no plugin scan, no
audio device).

| Crate | Format | Docs |
|---|---|---|
| [`tutti-clap`](crates/tutti-clap) | [CLAP](https://github.com/free-audio/clap) 1.2.10 | [docs.rs](https://docs.rs/tutti-clap) |

## Status

Pre-1.0 (`0.1.0`): not yet published to crates.io, and the `tutti-*` dependencies are pinned by git revision until they
are. CLAP's draft extensions are behind the `unstable-drafts` cargo feature and outside the crate's semver promise.
The minimum Rust version is in `Cargo.toml` (`rust-version`) and equals the toolchain in `rust-toolchain.toml`.

## Quick start

```bash
cargo run -p tutti-clap --example list_plugins -- path/to/plugin.clap
cargo run -p tutti-clap --example offline_render -- path/to/plugin.clap [plugin-id] [blocks]
```

`list_plugins` prints a library's descriptors; `offline_render` runs a sine wave through a plugin and prints the peak
of its output. Loading a plugin library runs its code: use only libraries you trust. The crate documentation
(`cargo doc -p tutti-clap --open`) has the lifecycle, the threading model, the host-side poll loop and a first host
as a runnable example.

## Testing

The tests and the doctests load a test plugin the workspace builds (`testing/`). Cargo builds only a
dev-dependency's rlib, so build the plugin's library first:

```bash
cargo build -p tutti-clap-test-plugin --all-features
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

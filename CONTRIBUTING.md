# Contributing to tutti-plugin-formats

## Layout

- `crates/`: one crate per format (`tutti-clap`, `tutti-vst3`, `tutti-au`, `tutti-ara`). Each is a plain mirror of
  its format's own design. None shares a type with another, and none holds hosting policy: no threads, no event
  loop, no plugin scan, no audio device. What composes several formats is in
  [tutti-plugin](https://github.com/tutti-audio/tutti-plugin).
- `testing/`: the plugins the tests load. They are not published.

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

`ci.yml` also runs `cargo fmt --all --check`, clippy with and without `--all-features`, `cargo doc` with
`-D warnings` and `cargo deny check`. The Audio Unit code is compiled for macOS only: check it from another
system with `--target aarch64-apple-darwin`. Its tests and doctests run on the macOS job.

A README's Rust examples are compiled with the crate's doctests where the crate has a `ReadmeDoctests` item.
The program in the repository README is not compiled by anything: try it by hand when `tutti-clap`'s API changes.

## Versions and releasing

The crates are at `0.1.0`, before 1.0, and not yet published to crates.io. Their `tutti-*` dependencies are pinned
by git revision until those are published. CLAP's draft extensions are behind the `unstable-drafts` cargo feature
and outside `tutti-clap`'s semver promise. The minimum Rust version is in `Cargo.toml` (`rust-version`) and equals
the toolchain in `rust-toolchain.toml`.

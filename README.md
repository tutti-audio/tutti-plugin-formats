# tutti-plugin-formats

Safe Rust bindings to audio plugin formats, for hosts. One crate per format, each a plain mirror of its format's own
design; none shares a type with another, and none holds hosting policy.

| Crate | Format |
|---|---|
| [`tutti-clap`](crates/tutti-clap) | CLAP |

Part of [tutti-audio](https://github.com/tutti-audio).

## Testing

The tests load a test plugin the workspace builds (`testing/`). Cargo builds only a dev-dependency's rlib, so build
the plugin's library first:

```bash
cargo build -p tutti-clap-test-plugin
cargo nextest run --workspace --all-features
```

A missing plugin library fails the tests; it never skips them.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

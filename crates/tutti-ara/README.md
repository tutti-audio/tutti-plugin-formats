# tutti-ara

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)
![rust](https://img.shields.io/badge/rust-1.100%2B-orange)
[![CI](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml)

Lets your Rust application host ARA plug-ins: pitch and timing editors that see a whole recording, not
only the moment that is playing.

"ARA Audio Random Access" is a registered trademark of Celemony Software GmbH. This crate is a binding
to that API: it is not made, endorsed or certified by Celemony Software GmbH, and says nothing about
whether software built on it is compatible with ARA plug-ins.

- Show the plug-in your song: its tracks, its recordings and where each one is heard.
- Hand it the samples when it asks, and tell it the tempo, bars, keys and chords.
- Read back the notes and tempo it found, and save its edits with your project.
- Works with CLAP and VST 3 plug-ins, and with version 2 Audio Units on macOS.

## Example

Not yet on crates.io, so depend on the repository by commit (see
[Installing](https://github.com/tutti-audio/tutti-plugin-formats#installing)):

```toml
[dependencies]
tutti-ara = { git = "https://github.com/tutti-audio/tutti-plugin-formats", rev = "<commit>", features = ["vst3"] }
```

This puts an empty song in front of a plug-in. You supply the plug-in's factory and, through
`AudioAccess`, the samples:

```rust,no_run
use tutti_ara::tutti_rt_main_thread::MainThreadMarker;
use tutti_ara::*;

fn open_song(
    factory: &Factory,
    main: MainThreadMarker,
    audio: impl AudioAccess,
) -> Result<DocumentController, Box<dyn std::error::Error>> {
    let init = factory.initialize(main, Generation::LATEST, AssertMode::Count)?;
    let services = HostServices::builder(audio).with_model_updates().build();
    let document = DocumentProperties::new().with_name("demo song");
    let mut controller = init.create_controller(main, services, &document)?;

    // Changes to the song are made in an edit cycle.
    let mut edit = controller.edit()?;
    edit.create_musical_context(MusicalContextId::new(1), &MusicalContextProperties::new())?;
    edit.finish();
    Ok(controller)
}
fn main() {
    // Call `open_song` with the factory of a loaded plug-in.
}
```

## More

- `cargo doc --open -p tutti-ara` explains the model and builds a whole arrangement step by step.
- The C declarations are in [`tutti-ara-sys`](https://github.com/tutti-audio/tutti-ara-sys), which
  carries the ARA SDK's headers under the SDK's Apache-2.0 licence. This crate contains no SDK text.
- Needs a 64-bit target and Rust 1.100 or newer.

Loading a plug-in runs its code: the binding makes every call checkable from safe Rust, but cannot make
a plug-in's own code safe.

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

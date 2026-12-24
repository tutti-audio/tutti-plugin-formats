# tutti-ara

A safe Rust binding to ARA 2.3 (Audio Random Access) for **hosts**: share the host's document (musical contexts,
region sequences, audio sources, audio modifications, playback regions) with a plug-in's document controller, answer
the plug-in's calls for audio, archives and content, and bind plug-in instances to the controller.

"ARA Audio Random Access" is a registered trademark of Celemony Software GmbH. This crate is a binding to that API:
it is not made, endorsed or certified by Celemony Software GmbH, and says nothing about whether software built on it
is compatible with ARA plug-ins.

It follows `tutti-clap`'s design: the controller is `!Send` and lives on the model thread, the model changes are the
methods of an edit-cycle guard (`DocumentController::edit`), a call the header forbids is refused with a named error
before the plug-in is reached, and the binding holds no policy: it starts no thread, reads no file and opens no audio
device. The app runs the work it asks for and supplies the audio (`AudioAccess`), the archive streams and the
content it offers the plug-in.

```rust,no_run
use tutti_ara::{
    AssertMode, AudioAccess, DocumentProperties, Factory, Generation, HostServices,
    MusicalContextId, MusicalContextProperties,
};

# fn demo(factory: &Factory, main: tutti_ara::tutti_rt_main_thread::MainThreadMarker, audio: impl AudioAccess) -> Result<(), tutti_ara::Error> {
let init = factory.initialize(main, Generation::V2_3Final, AssertMode::Count)?;
let services = HostServices::builder(audio).with_model_updates().build();
let mut controller = init
    .create_controller(main, services, &DocumentProperties::new().with_name("song"))?;
let mut edit = controller.edit()?;
edit.create_musical_context(MusicalContextId::new(1), &MusicalContextProperties::new())?;
edit.finish();
# Ok(())
# }
```

The crate documentation has the path of an app, the threading model, the error kinds, the plug-in instance roles and
the realtime rules. Beyond the model, it covers content readers and analysis requests, the processing algorithms a
plug-in offers, the licence query for headless use, store and restore of archives (and audio file chunks), head and
tail time for render threads, and the host's own content for the plug-in to read.

A plug-in reaches its factory through its format: the `clap`, `vst3` and `au` cargo features add the public modules `tutti_ara::clap`,
`tutti_ara::vst3` and, on macOS, `tutti_ara::au` (each with `factory`, `bind` and `playback_renderer`), each over its one format crate
(`tutti-clap`, `tutti-vst3`, `tutti-au`), to find the ARA factory of a loaded plug-in and bind an instance. `clap` and `vst3` also list a
library's `factories`. Audio Units are version 2 ones: ARA reaches a version 3 unit over a message channel, which is not here. The core depends on no format crate. Cargo features, all off by default: `clap`, `vst3`, `au` and
`serde` (every value
an app sends to a plug-in it runs in another process).

Not yet on crates.io: depend on the repository by commit, with Rust 1.100 or newer (edition 2024); see "Installing" in
the [repository README](https://github.com/tutti-audio/tutti-plugin-formats#installing). The raw layer is
[`tutti-ara-sys`](https://github.com/tutti-audio/tutti-ara-sys), which carries the ARA SDK's headers under the
SDK's Apache-2.0 licence. This crate contains no SDK text.

Loading a plug-in runs its code: the binding makes every call checkable from safe Rust, but cannot make a plug-in's own
code safe.

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

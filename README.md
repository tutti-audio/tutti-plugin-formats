# tutti-plugin-formats

[![CI](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)

Load audio plugins in your Rust app and play sound through them.

A *plugin* is an instrument or an effect that runs inside another program, the *host*. A *plugin format* is
the agreement between the two: how the host loads a plugin, sends it audio and notes, and shows its window.
CLAP, VST 3 and Audio Units are such formats. These crates let your app be the host:

- load a plugin and list what it offers
- send it audio, notes and parameter changes, and get audio back
- show the plugin's own window, and save and restore its settings

There is one crate for each format. Each keeps its format's own design and names, shares no type with the
others, and leaves the choices to your app: it starts no threads, runs no event loop, scans for no plugins and
opens no audio device.

**If you only want to host plugins,** use [tutti-plugin](https://github.com/tutti-audio/tutti-plugin)
instead. It sits on top of these crates, with one API for every format, a plugin scan and a way to keep a
crashing plugin from taking your app with it.

VST is a registered trademark of Steinberg Media Technologies GmbH. ARA Audio Random Access is a registered trademark of
Celemony Software GmbH; `tutti-ara` is not made, endorsed or certified by Celemony.

## Example

This loads an effect in the CLAP format and plays one block (a short run of audio) through it:

```rust,no_run
use tutti_clap::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
use tutti_clap::tutti_units::{SampleRate, Samples};
use tutti_clap::{AudioBufferMut, AudioInput, Entry, EventCapacity, Host, Process, plugin_feature};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Open a `.clap` file and pick the first effect in it. This runs the file's code.
    let path = std::env::args().nth(1).ok_or("give the path of a .clap file")?;
    let entry = Entry::open(path)?;
    let factory = entry.plugin_factory().ok_or("no plugins in this file")?;
    let effect = factory
        .descriptors()
        .filter_map(Result::ok)
        .find(|d| d.has_feature(plugin_feature::AUDIO_EFFECT))
        .ok_or("no effect in this file")?;

    // Load it and get it ready for 48 kHz and blocks of up to 512 frames.
    let main_thread = MainThreadMarker::new().ok_or("not on the main thread")?;
    let host = Host::new(main_thread, "my app", "1.0")?;
    let block = Samples::new(512);
    let (mut plugin, mut processor) = factory.create_plugin(&host, &effect.id)?.activate::<f32>(
        SampleRate::HZ_48000,
        Samples::new(1),
        MaxBlock::new(block).ok_or("block size")?,
        EventCapacity::new(16, 256),
    )?;

    // Play one block through it. This program has one thread, which plays both roles.
    // It assumes the effect has one stereo input and one stereo output.
    let input = vec![0.25_f32; 2 * 512];
    let mut output = vec![0.0_f32; 2 * 512];
    let (mut audio, _plugin) = plugin.enter_on_main_thread(&mut processor)?;
    audio.start_processing()?.process(
        Process::new(block)
            .audio_inputs(&[AudioInput::from(Planes::new(&input, ChannelCount::STEREO)?)])
            .audio_outputs(&mut [AudioBufferMut::from(PlanesMut::new(
                &mut output,
                ChannelCount::STEREO,
            )?)]),
    )?;
    audio.stop_processing();
    println!("first sample out: {}", output[0]);
    Ok(())
}
```

It needs `tutti-clap` as a dependency (see [Installing](#installing)).

## Which crate

| Looking for | Use |
|---|---|
| plugins in the [CLAP](https://github.com/free-audio/clap) format (1.2.10) | [`tutti-clap`](crates/tutti-clap) |
| plugins in the VST® 3 format (SDK 3.8.0) | [`tutti-vst3`](crates/tutti-vst3) |
| Audio Units, versions 2 and 3, on macOS | [`tutti-au`](crates/tutti-au) |
| plugins that read a whole recording, such as pitch editors, through ARA 2.3 (Audio Random Access), over CLAP, VST 3 or Audio Units | [`tutti-ara`](crates/tutti-ara) |
| one API for all formats, scanning, and plugins in a separate process | [tutti-plugin](https://github.com/tutti-audio/tutti-plugin) |

`cargo doc --open -p <crate>`, in a clone of this repository, shows a crate's documentation: a plugin's life,
the threads, the errors and a first host. For `tutti-au`, run it on macOS.

## Examples to run

Each format crate has programs in its `examples` folder:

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

`list_plugins` prints what is in a plugin file (on macOS, the Audio Units the system knows). `offline_render`
runs a sine wave through a plugin and prints the loudest sample that comes out. `realtime_host` does it on two
threads, a main thread and an audio thread: it passes a parameter change across without allocating, and
restarts the plugin when it asks, or when run with `restart`. The VST 3 one also passes on the edits made in
the plugin's own window.

Loading a plugin runs its code: use only plugins you trust.

## Installing

`tutti-clap`, `tutti-vst3`, `tutti-au` and `tutti-ara` are not on crates.io yet (they are at version 0.1.0): depend
on the repository, pinned to a commit.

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
- **Platforms.** `tutti-au` is empty on every system but macOS.
- **Drafts.** CLAP's draft extensions are behind the `unstable-drafts` feature and outside `tutti-clap`'s semver
  promise.

To work on the repository, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

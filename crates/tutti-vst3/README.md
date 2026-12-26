# tutti-vst3

[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/tutti-audio/tutti-plugin-formats#installing)
[![CI](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-plugin-formats/actions/workflows/ci.yml)

Loads VST® 3 audio plugins and runs audio through them, from safe Rust.

A *plugin* is a piece of audio software, such as a reverb or a synthesizer, that other programs can load, and VST 3
is one format for it. The program that loads and runs plugins is the *host*, and this crate is for writing hosts. It
binds the SDK 3.8.0.

The crate does only what you call: it starts no thread, scans no folder, saves nothing to disk and opens no audio
device.

VST is a registered trademark of Steinberg Media Technologies GmbH.

## Example

This program loads the first effect in a module and runs one silent stereo block through it. It expects a plugin
with one stereo input and one stereo output.

```rust,no_run
use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3::tutti_units::{SampleRate, Samples};
use tutti_vst3::{AudioBufferMut, AudioInput, BlockCapacity, Host, Module, Process, ProcessSetup};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: <program> <path to a .vst3>")?;
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;

    // Loading a module runs its code: open only files you trust.
    let module = Module::open(main, path)?;
    let factory = module.factory(main);
    let class = factory
        .class_infos()?
        .filter_map(Result::ok)
        .find(|class| class.is_effect())
        .ok_or("no effect in this module")?;

    let plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    let setup = ProcessSetup::new(
        MaxBlock::new(Samples::new(64)).ok_or("block")?,
        SampleRate::new(48_000.0).ok_or("rate")?,
    );
    let mut plugin = plugin.setup_processing::<f32>(setup)?;
    plugin.activate_default_buses()?;
    let (plugin, mut processor) = plugin.activate(BlockCapacity::default(), BlockCapacity::default())?;

    // One thread is both the main thread and the audio thread here.
    let mut plugin = plugin;
    let (mut audio, _plugin) = plugin.enter_on_main_thread(&mut processor)?;
    let input = [0.0f32; 2 * 64];
    let mut output = [0.0f32; 2 * 64];
    let inputs = [AudioInput::from(Planes::new(&input, ChannelCount::STEREO)?)];
    let mut outputs = [AudioBufferMut::from(PlanesMut::new(&mut output, ChannelCount::STEREO)?)];
    audio.start_processing()?.process(
        Process::<f32>::new(Samples::new(64))
            .audio_inputs(&inputs)
            .audio_outputs(&mut outputs),
    )?;
    println!("{}: first output sample {}", class.name, output[0]);
    Ok(())
}
```

The [`examples/`](https://github.com/tutti-audio/tutti-plugin-formats/tree/main/crates/tutti-vst3/examples) folder has
longer programs: one lists the classes of a module, one renders a sine wave through a plugin, and one is a real-time
host with two threads.

## What it covers

- Loading a module and listing its plugins, also without loading it (feature `moduleinfo`).
- Processing audio, notes and parameter changes.
- Parameters, saved state and `.vstpreset` preset files.
- The plugin's editor window (X11 on Linux; a Wayland window is refused) and context menus.
- Units and programs, note expressions, MIDI mapping, messages between a plugin's two halves, and, on Linux, the
  run loop a plugin's timers need.

A plugin is native code in your process: the crate checks what goes through the VST 3 interface, but cannot make a
faulty plugin safe.

## Installing

The crate is not yet on crates.io. Depend on the repository by commit, with Rust 1.100 or newer (edition 2024). See
["Installing"](https://github.com/tutti-audio/tutti-plugin-formats#installing) in the repository README.

Cargo features, all off by default: `serde` (the plain data types), `moduleinfo` (read a bundle's `moduleinfo.json`
without loading it) and `representation` (read the XML a plugin writes for a remote control).

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

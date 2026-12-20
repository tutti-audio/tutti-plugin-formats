# tutti-vst3

A safe Rust binding to VST® 3 (SDK 3.8.0) for **hosts**: load a `.vst3` module, list its classes, create a plugin,
set it up, activate it and process blocks of audio, events and parameter changes, and read what the plugin asks of
its host.

VST is a registered trademark of Steinberg Media Technologies GmbH.

It follows `tutti-clap`'s design: the plugin's lifecycle is a typestate (`Inactive`, `SetUp`, `Active`), activation
splits it into a main-thread `Plugin` and a real-time `Processor`, a call a state or thread forbids does not compile
or is refused with a named error, and the binding holds no policy: it starts no thread, scans no directory and opens
no audio device.

```rust,no_run
use tutti_vst3::module::Module;

# fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
let factory = module.factory(main);
for class in factory.class_infos()? {
    println!("{}", class?.name);
}
# Ok(())
# }
```

The crate documentation has an "I want to..." index, the full lifecycle, the threading model, the lent-object rule,
the host-side poll loop, how to act on each of a plugin's requests (restart included), the counters, the error table
and a runnable first host. See `examples/list_plugins.rs`, `examples/offline_render.rs` and the two-thread
`examples/realtime_host.rs`.

Beyond the lifecycle and processing, the crate covers the edit controller's parameters (`ext::controller`), the two
state blobs (`ext::state`), messages between a plugin's halves (`ext::messaging`), the editor (`ext::gui`: `IPlugView`
and its frame, keys from `keyboard_types`, windows from `raw_window_handle`), context menus (`ext::context_menu`), units
and programs (`ext::unit`), note expressions and key switches (`ext::note_expression`), MIDI mapping and learn
(`ext::midi_mapping`), the small controller interfaces (`ext::channel_context`, `ext::representation`,
`ext::automation_state`, `ext::prefetch`, `ext::param_names`), the blocks a plugin's processor sends its controller
(`ext::data_exchange`) and, on Linux, the run loop (`ext::run_loop`). Wayland editors are not hosted yet: a Wayland
window is refused, and X11 embedding covers Linux.

Not yet on crates.io: depend on the repository by commit, with Rust 1.100 or newer (edition 2024); see "Installing" in
the [repository README](https://github.com/tutti-audio/tutti-plugin-formats#installing).

Loading a plugin module runs its code: the binding makes every call checkable from safe Rust, but cannot make a
plugin's own code safe.

Cargo features, both off by default: `serde` (the plain data types) and `moduleinfo` (read a bundle's
`moduleinfo.json` without loading it).

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats).

## License

Licensed under either of
[Apache License, Version 2.0](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/LICENSE-MIT) at your option.

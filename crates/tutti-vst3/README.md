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

Covered so far: modules, factory, lifecycle, processing and the host side, and the edit controller's
parameters (`ext::controller`), the two state blobs (`ext::state`) and messages between a plugin's halves
(`ext::messaging`), the editor (`ext::gui`: `IPlugView` and its frame, keys from `keyboard_types`, windows from
`raw_window_handle`), the Linux run loop (`ext::run_loop`), context menus (`ext::context_menu`) and the blocks
a plugin's processor sends its controller (`ext::data_exchange`). Wayland editors are not hosted yet: a Wayland window is refused, and X11 embedding
covers Linux.

Loading a plugin module runs its code: the binding makes every call checkable from safe Rust, but cannot make a
plugin's own code safe.

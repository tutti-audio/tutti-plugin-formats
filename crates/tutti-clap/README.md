# tutti-clap

A safe Rust binding to [CLAP](https://github.com/free-audio/clap), the CLever Audio Plugin API, for hosts: load a
`.clap` library, list its plugins, create, activate and process them, and answer what a plugin asks of its host.

It is a plain mirror of CLAP's own design, usable standalone like std's sockets: CLAP's names (minus `clap_` and
`get_`), one module per CLAP header, CLAP's threading rules as types. It holds no policy and no type shared with other
plugin formats.

Part of [tutti-plugin-formats](https://github.com/tutti-audio/tutti-plugin-formats): one binding crate per plugin
format.

## Draft extensions

CLAP's draft extensions and draft factories (CLAP 1.2.10's `ext/draft` and `factory/draft`) are behind the
`unstable-drafts` cargo feature, off by default: a draft's header can change before it is final, and so can the
binding's items for it. With the feature on, the plugin side of each draft extension, the host side the app serves,
the two draft factories and background activation and state jobs (which the app runs on a thread of its own; the
binding starts none) are available.

## Serde

The `serde` cargo feature, off by default, implements `Serialize` and `Deserialize` for the plain data types: ids,
units, versions, timestamps, flags, closed enums and the records a plugin describes itself with (`Descriptor`,
`AudioPortInfo`, `AudioPortsConfig`, `NotePortInfo`, `VoiceInfo`, ...) or an app declares (`TrackInfo`,
`Transport`, the preset-discovery declarations, ...). A range-checked value deserializes through its `new`, so a
document cannot carry one the type refuses. A parameter's or trigger's cookie is a pointer the plugin issued for one
activation: `ParamInfo` and `TriggerInfo` do not write it and read it back as `None`, and no type that holds a
cookie otherwise (`ParamValue`, `ParamMod`, `TriggerEvent`, `HostEvent`) is serializable. A `PortType` or
`WindowApi` is written as its name. A path serializes only when it is UTF-8.

## License

Licensed under either of [Apache License, Version 2.0](../../LICENSE-APACHE) or [MIT license](../../LICENSE-MIT) at
your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

//! A small CLAP plugin that records what its host sent, as an independent witness for `tutti-clap`'s tests.
//!
//! It depends on `clap-sys` and std only. The plugin exports `clap_entry` with three descriptors (an
//! instrument with one stereo output, an effect with stereo in and out, and a third, valid unless the path asks
//! otherwise), and
//! a handful of C functions the test calls on the same image the host loaded:
//!
//! - [`tutti_test_take_record`] pops the oldest [`Record`] of what the host did;
//! - [`tutti_test_counts`] reads how often the entry's `init` and `deinit` ran;
//! - [`tutti_test_init_path`] reads the path `init` was given;
//! - a library whose path holds `refuse-init` refuses `init`; one whose path holds `bad-name` lists a third
//!   descriptor whose name is not UTF-8 (with neither, the third is valid);
//! - [`tutti_test_set_mode`], [`tutti_test_set_status`] and [`tutti_test_set_fail_activate`] script the plugin;
//! - [`tutti_test_set_exts`] and [`tutti_test_set_fault`] choose which extensions it exposes (and under which
//!   id) and which of its answers are malformed;
//! - [`tutti_test_host_call`] makes an instance call the host from the calling thread;
//! - [`discovery::tutti_test_set_discovery`] chooses which preset discovery factory ids it answers.
//!
//! Its extensions answer fixed data (see each `*_ext` function) and record what the host sent. In particular its
//! parameters' values do not follow what the host sets: `params.get_value` answers a constant per parameter
//! (id 7 `Gain` 0.25, id 9 `Mode` 2.0, id 11 `Hidden` -3.0), whatever a `ParamValue` event or a state load
//! said. A test that checks a parameter event arrived reads what the plugin recorded (the test calls
//! [`tutti_test_take_record`]) or the state it saved, never `params.value`.
//!
//! Each test copies the library to a path of its own and loads the copy, so every test has an image, and so
//! the globals below, to itself.
#![allow(
    missing_docs,
    reason = "a test witness: the records and kinds are named for what they hold"
)]
#![allow(
    clippy::undocumented_unsafe_blocks,
    clippy::missing_safety_doc,
    clippy::missing_panics_doc,
    reason = "the plugin stands in for a third party's: every function is the C ABI of CLAP, which is its contract"
)]

/// The path of the built test plugin library, for a program that does not sit beside it in the target
/// directory (a doctest, which cargo runs from a temporary directory).
///
/// It looks above the running executable first (a test or an example is built under the library's profile
/// directory), then above the directory this crate was built in, which is the profile directory too. Build
/// the library first (`cargo build -p tutti-clap-test-plugin`).
///
/// # Panics
///
/// When the library is in neither place.
pub fn library_path() -> std::path::PathBuf {
    let name = format!(
        "{}tutti_clap_test_plugin{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let exe = std::env::current_exe().expect("the running executable's path");
    let built_in = std::path::Path::new(env!("OUT_DIR"));
    exe.ancestors()
        .skip(1)
        .chain(built_in.ancestors())
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!("{name} was not found: build the workspace (`cargo build -p tutti-clap-test-plugin`) first")
        })
}

pub mod discovery;
pub mod drafts;
pub mod more;
pub mod ui;

use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::{
    CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI, CLAP_EVENT_MIDI_SYSEX, CLAP_EVENT_MIDI2,
    CLAP_EVENT_NOTE_END, CLAP_EVENT_NOTE_EXPRESSION, CLAP_EVENT_NOTE_ON,
    CLAP_EVENT_PARAM_GESTURE_BEGIN, CLAP_EVENT_PARAM_GESTURE_END, CLAP_EVENT_PARAM_MOD,
    CLAP_EVENT_PARAM_VALUE, CLAP_EVENT_TRANSPORT, clap_event_header, clap_event_midi,
    clap_event_midi_sysex, clap_event_midi2, clap_event_note, clap_event_note_expression,
    clap_event_param_gesture, clap_event_param_mod, clap_event_param_value, clap_event_transport,
    clap_input_events, clap_output_events,
};
use clap_sys::ext::ambisonic::{
    CLAP_EXT_AMBISONIC, CLAP_EXT_AMBISONIC_COMPAT, CLAP_PORT_AMBISONIC, clap_ambisonic_config,
    clap_host_ambisonic, clap_plugin_ambisonic,
};
use clap_sys::ext::audio_ports::clap_host_audio_ports;
use clap_sys::ext::audio_ports::{
    CLAP_AUDIO_PORT_IS_MAIN, CLAP_AUDIO_PORT_SUPPORTS_64BITS, CLAP_EXT_AUDIO_PORTS, CLAP_PORT_MONO,
    CLAP_PORT_STEREO, clap_audio_port_info, clap_plugin_audio_ports,
};
use clap_sys::ext::audio_ports_activation::{
    CLAP_EXT_AUDIO_PORTS_ACTIVATION, CLAP_EXT_AUDIO_PORTS_ACTIVATION_COMPAT,
    clap_plugin_audio_ports_activation,
};
use clap_sys::ext::audio_ports_config::{
    CLAP_EXT_AUDIO_PORTS_CONFIG, CLAP_EXT_AUDIO_PORTS_CONFIG_INFO,
    CLAP_EXT_AUDIO_PORTS_CONFIG_INFO_COMPAT, clap_audio_ports_config, clap_host_audio_ports_config,
    clap_plugin_audio_ports_config, clap_plugin_audio_ports_config_info,
};
use clap_sys::ext::configurable_audio_ports::{
    CLAP_EXT_CONFIGURABLE_AUDIO_PORTS, CLAP_EXT_CONFIGURABLE_AUDIO_PORTS_COMPAT,
    clap_audio_port_configuration_request, clap_plugin_configurable_audio_ports,
};
use clap_sys::ext::log::{CLAP_EXT_LOG, CLAP_LOG_WARNING, clap_host_log};
use clap_sys::ext::note_ports::{
    CLAP_EXT_NOTE_PORTS, CLAP_NOTE_DIALECT_CLAP, CLAP_NOTE_DIALECT_MIDI, clap_host_note_ports,
    clap_note_port_info, clap_plugin_note_ports,
};
use clap_sys::ext::params::{
    CLAP_EXT_PARAMS, CLAP_PARAM_CLEAR_ALL, CLAP_PARAM_IS_AUTOMATABLE, CLAP_PARAM_IS_ENUM,
    CLAP_PARAM_IS_HIDDEN, CLAP_PARAM_IS_MODULATABLE, CLAP_PARAM_IS_STEPPED, clap_host_params,
    clap_param_info, clap_plugin_params,
};
use clap_sys::ext::surround::{
    CLAP_EXT_SURROUND, CLAP_EXT_SURROUND_COMPAT, CLAP_PORT_SURROUND, CLAP_SURROUND_FL,
    CLAP_SURROUND_FR, clap_host_surround, clap_plugin_surround,
};
use clap_sys::ext::thread_check::{CLAP_EXT_THREAD_CHECK, clap_host_thread_check};
use clap_sys::ext::track_info::{
    CLAP_EXT_TRACK_INFO, CLAP_EXT_TRACK_INFO_COMPAT, clap_host_track_info, clap_plugin_track_info,
    clap_track_info,
};
use clap_sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use clap_sys::factory::preset_discovery::{
    CLAP_PRESET_DISCOVERY_FACTORY_ID, CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT,
};
use clap_sys::host::clap_host;
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::{CLAP_PROCESS_CONTINUE, clap_process, clap_process_status};
use clap_sys::version::CLAP_VERSION;

/// One thing the host did, or the plugin saw. Fixed-size so a test reads it across the C ABI.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Record {
    /// What happened: one of the `kind` constants.
    pub kind: u32,
    /// The serial of the instance it happened to (1-based), or 0 for the entry.
    pub instance: u32,
    /// Integers, by kind.
    pub i: [i64; 10],
    /// Floats, by kind.
    pub f: [f64; 2],
}

/// The values of [`Record::kind`].
pub mod kind {
    /// The entry's `init`: `i[0]` is 1 if it returned true.
    pub const ENTRY_INIT: u32 = 1;
    /// The entry's `deinit`.
    pub const ENTRY_DEINIT: u32 = 2;
    /// The entry's `get_factory`.
    pub const GET_FACTORY: u32 = 3;
    /// The factory's `create_plugin`: `i[0]` the descriptor index (-1: no such id).
    pub const CREATE: u32 = 4;
    /// A plugin's `init`: `i[0]` thread-check present, `i[1]` its `is_main_thread`, `i[2]` log present.
    pub const PLUGIN_INIT: u32 = 5;
    /// A plugin's `destroy`.
    pub const DESTROY: u32 = 6;
    /// `activate`: `f[0]` the rate, `i[0]` min and `i[1]` max frames.
    pub const ACTIVATE: u32 = 7;
    /// `deactivate`.
    pub const DEACTIVATE: u32 = 8;
    /// `start_processing`.
    pub const START: u32 = 9;
    /// `stop_processing`.
    pub const STOP: u32 = 10;
    /// `reset`.
    pub const RESET: u32 = 11;
    /// `process`: `i[0]` frames, `i[1]` steady time, `i[2]` input buffers, `i[3]` output buffers, `i[4]`
    /// transport non-null, `i[5]` the host's `is_audio_thread`, `i[6]` its `is_main_thread`, `i[7]` the
    /// input event count, `i[8]` out events non-null.
    pub const PROCESS: u32 = 12;
    /// An audio buffer: `i[0]` is-input, `i[1]` port, `i[2]` channels, `i[3]` latency, `i[4]` constant mask,
    /// `i[5]` `data32`, `i[6]` `data64`.
    pub const BUFFER: u32 = 13;
    /// One channel of a buffer: `i[0]` is-input, `i[1]` port, `i[2]` channel, `i[3]` its pointer, `i[4]` 1 if
    /// 64-bit; `f[0]` its first sample, `f[1]` its last, as on entry.
    pub const CHANNEL: u32 = 14;
    /// An input event: `i[0]` type, `i[1]` time, `i[2]` flags, `i[3]` space, `i[4]` size, then by type.
    pub const EVENT: u32 = 15;
    /// The `process.transport` struct: `i[0]` flags, `i[1]` song pos beats, `i[2]` song pos seconds, `i[3]`
    /// loop start beats, `i[4]` bar start, `i[5]` bar number, `i[6]` `num << 16 | denom`; `f[0]` tempo.
    pub const TRANSPORT: u32 = 16;
    /// `on_main_thread`.
    pub const ON_MAIN_THREAD: u32 = 17;
    /// The result of one `try_push` the plugin made: `i[0]` accepted, `i[1]` its ordinal.
    pub const PUSH_RESULT: u32 = 18;
    /// `process` returned (after any blocking): the last record of a block.
    pub const PROCESS_DONE: u32 = 19;
    /// `params.flush`: `i[0]` the input event count, `i[1]` the output list non-null.
    pub const FLUSH: u32 = 20;
    /// `audio_ports_activation.set_active`: `i[0]` is-input, `i[1]` port, `i[2]` is-active, `i[3]` sample size.
    pub const SET_ACTIVE: u32 = 21;
    /// `audio_ports_config.select`: `i[0]` the config id.
    pub const SELECT_CONFIG: u32 = 22;
    /// One configurable-audio-ports request: `i[0]` is-input, `i[1]` port, `i[2]` channels, `i[3]` the port
    /// type's first eight bytes, `i[4]` the details' (a surround map's first eight bytes, or an ambisonic
    /// config as `ordering << 32 | normalization`), `i[5]` 0 for `can_apply`, 1 for `apply`.
    pub const CONFIG_REQUEST: u32 = 23;
    /// `surround.get_channel_map` was called: `i[0]` is-input, `i[1]` port, `i[2]` the capacity.
    pub const SURROUND_MAP: u32 = 24;
    /// `track_info.changed`.
    pub const TRACK_INFO_CHANGED: u32 = 25;
    /// What `track_info.get` answered the plugin: `i[0]` the result, `i[1]` flags, `i[2]` channel count, `i[3]`
    /// colour as `argb`, `i[4]` the name's first eight bytes, `i[5]` the port type's first eight bytes.
    pub const TRACK_INFO_GOT: u32 = 26;
    /// What a host call the plugin made from `process` answered: `i[0]` the operation, `i[1]` the answer.
    pub const HOST_ANSWER: u32 = 27;
    /// `state.save` or `state_context.save` finished: `i[0]` the `write` calls, `i[1]` the context (0 for
    /// `state`), `i[2]` 1 for `state_context`.
    pub const STATE_SAVED: u32 = 28;
    /// `state.load` or `state_context.load` finished: `i[0]` the `read` calls, `i[1]` the bytes read, `i[2]`
    /// the context (0 for `state`), `i[3]` what a `read` after the end answered (-2: not asked), `i[4]` 1 for
    /// `state_context`.
    pub const STATE_LOADED: u32 = 29;
    /// `render.set`: `i[0]` the mode.
    pub const RENDER_SET: u32 = 30;
    /// `preset_load.from_location`: `i[0]` the kind, `i[1]` the location is non-null, `i[2]` its first eight
    /// bytes, `i[3]` the key is non-null, `i[4]` its first eight bytes.
    pub const PRESET_LOAD: u32 = 31;
    /// `param_indication.set_mapping`: `i[0]` the param, `i[1]` has-mapping, `i[2]` the colour as `argb` (-1
    /// for null), `i[3]` the label's first eight bytes (-1 for null), `i[4]` the description's.
    pub const PARAM_MAPPING: u32 = 32;
    /// `param_indication.set_automation`: `i[0]` the param, `i[1]` the state, `i[2]` the colour as `argb`
    /// (-1 for null).
    pub const PARAM_AUTOMATION: u32 = 33;
    /// A gui call: `i[0]` the operation (`ui::gui_op`), `i[1..4)` its arguments (an api's first eight bytes, a
    /// size, a window handle), `i[4]` the result, `f[0]` a scale; for `create`, `i[5]` what the host's
    /// `request_resize` answered from inside it (-1: not asked).
    pub const GUI: u32 = 34;
    /// `context_menu.populate` finished: `i[0]` the target's kind (-1 for null), `i[1]` its id, `i[2]` which of
    /// the seven `add_item` calls the builder accepted (bit n), `i[3]` which of the six kinds it supports, `i[4]` what an `add_item` from another thread answered (-1: not
    /// made).
    pub const MENU_POPULATED: u32 = 35;
    /// `context_menu.perform`: `i[0]` the target's kind (-1 for null), `i[1]` its id, `i[2]` the action,
    /// `i[3]` the answer.
    pub const MENU_PERFORMED: u32 = 36;
    /// An item the host added to the plugin's builder: `i[0]` the kind, `i[1]` the label's first eight bytes,
    /// `i[2]` is-enabled, `i[3]` is-checked, `i[4]` the action, `i[5]` for a kind with no data, 1 if the data
    /// pointer was non-null.
    pub const MENU_ITEM: u32 = 37;
    /// `timer_support.on_timer`: `i[0]` the id.
    pub const TIMER: u32 = 38;
    /// `posix_fd_support.on_fd`: `i[0]` the descriptor, `i[1]` the flags.
    pub const FD: u32 = 39;
    /// The preset discovery factory's `create`: `i[0]` the provider index (-1: no such id), `i[1..4)` the
    /// indexer's `clap_version`, `i[4]` its name's first eight bytes, `i[5]`, `i[6]` and `i[7]` whether it
    /// has a vendor, a url and a version.
    pub const DISCOVERY_CREATE: u32 = 40;
    /// A provider's `init` began: `i[0]` the provider, `i[1]` the indexer's `get_extension` answered null,
    /// `i[2]` the indexer's `clap_version.major`.
    pub const DISCOVERY_INIT: u32 = 41;
    /// What a `declare_*` answered: `i[0]` the provider, `i[1]` 0 filetype, 1 location or 2 soundpack,
    /// `i[2]` the answer, `i[3]` 1 when it was made outside `init`.
    pub const DISCOVERY_DECLARE: u32 = 42;
    /// A provider's `destroy`: `i[0]` the provider.
    pub const DISCOVERY_DESTROY: u32 = 43;
    /// A provider's `get_extension`: `i[0]` the provider, `i[1]` the id's first eight bytes, `i[2]` the
    /// answer is non-null.
    pub const DISCOVERY_EXTENSION: u32 = 44;
    /// A provider's `get_metadata` returned: `i[0]` the provider, `i[1]` the location kind, `i[2]` the
    /// location is non-null, `i[3]` its first eight bytes, `i[4]` which `begin_preset` calls answered
    /// true (bit n), `i[5]` the `begin_preset` calls, `i[6]` what it returned.
    pub const DISCOVERY_METADATA: u32 = 45;
    /// What the host answered a `begin_preset` the provider made from a thread of its own: `i[0]` the answer.
    pub const DISCOVERY_THREAD: u32 = 46;
    /// What the indexer's `get_extension` answered after `init`: `i[0]` 1 when it was null.
    pub const DISCOVERY_INDEXER_EXTENSION: u32 = 47;
}

/// Bits of [`tutti_test_set_exts`]: the plugin's extensions.
pub mod ext {
    pub const AUDIO_PORTS: u32 = 1;
    pub const AUDIO_PORTS_CONFIG: u32 = 2;
    pub const AUDIO_PORTS_CONFIG_INFO: u32 = 4;
    pub const AUDIO_PORTS_ACTIVATION: u32 = 8;
    pub const CONFIGURABLE_AUDIO_PORTS: u32 = 16;
    pub const NOTE_PORTS: u32 = 32;
    pub const SURROUND: u32 = 64;
    pub const AMBISONIC: u32 = 128;
    pub const PARAMS: u32 = 256;
    pub const TRACK_INFO: u32 = 512;
    pub const LATENCY: u32 = 1 << 10;
    pub const TAIL: u32 = 1 << 11;
    pub const RENDER: u32 = 1 << 12;
    pub const STATE: u32 = 1 << 13;
    pub const STATE_CONTEXT: u32 = 1 << 14;
    pub const NOTE_NAME: u32 = 1 << 15;
    pub const VOICE_INFO: u32 = 1 << 16;
    pub const REMOTE_CONTROLS: u32 = 1 << 17;
    pub const PRESET_LOAD: u32 = 1 << 18;
    pub const PARAM_INDICATION: u32 = 1 << 19;
    pub const GUI: u32 = 1 << 20;
    pub const CONTEXT_MENU: u32 = 1 << 21;
    pub const THREAD_POOL: u32 = 1 << 22;
    pub const TIMER_SUPPORT: u32 = 1 << 23;
    pub const POSIX_FD_SUPPORT: u32 = 1 << 24;
    pub const ALL: u32 = (1 << 25) - 1;
}

/// Bits of [`tutti_test_set_fault`]: answers that break a rule.
pub mod fault {
    /// Audio port 0's name is not UTF-8.
    pub const BAD_PORT_NAME: u32 = 1;
    /// Param index 1's default is above its maximum.
    pub const PARAM_BAD_DEFAULT: u32 = 2;
    /// Param index 2's maximum is infinite.
    pub const PARAM_INFINITE_MAX: u32 = 4;
    /// Param index 2's name is not UTF-8.
    pub const PARAM_BAD_NAME: u32 = 8;
    /// `get_channel_map` says it stored one more channel than the capacity.
    pub const SURROUND_OVERCOUNT: u32 = 16;
    /// Note port 0's preferred dialect is two dialects.
    pub const BAD_PREFERRED_DIALECT: u32 = 32;
    /// The ambisonic config's ordering is not one CLAP defines.
    pub const BAD_AMBISONIC_ORDERING: u32 = 64;
    /// `can_activate_while_processing` answers true (it answers false otherwise).
    pub const CAN_ACTIVATE_WHILE_PROCESSING: u32 = 128;
    /// `surround.get_channel_map` stores one channel fewer than the port has.
    pub const SURROUND_SHORT: u32 = 256;
    /// The compat id of `surround` answers a different vtable than the stable id (it supports no mask).
    pub const COMPAT_DIFFERS: u32 = 512;
    /// A `-1` from a state stream is ignored: the plugin goes on writing and says it saved.
    pub const STATE_IGNORE_ERRORS: u32 = 1 << 10;
    /// `state.save` and `state_context.save` return false after writing.
    pub const STATE_REFUSES: u32 = 1 << 11;
    /// `render.has_hard_realtime_requirement` answers true.
    pub const RENDER_HARD_REALTIME: u32 = 1 << 12;
    /// `render.set` returns false.
    pub const RENDER_REFUSES: u32 = 1 << 13;
    /// Note name 1's key is 200.
    pub const NOTE_NAME_BAD_KEY: u32 = 1 << 14;
    /// `voice_info.get` answers a `voice_count` of 0.
    pub const VOICE_COUNT_ZERO: u32 = 1 << 15;
    /// `voice_info.get` answers a `voice_count` above its capacity.
    pub const VOICE_COUNT_ABOVE_CAPACITY: u32 = 1 << 16;
    /// Remote-controls page 1's id is `CLAP_INVALID_ID`.
    pub const REMOTE_BAD_PAGE_ID: u32 = 1 << 17;
    /// `preset_load.from_location` returns false.
    pub const PRESET_REFUSES: u32 = 1 << 18;
    /// A state stream is first used with a null buffer (and the answer ignored).
    pub const STATE_NULL_BUFFER: u32 = 1 << 19;
    /// A state stream is first used from another thread, inside `save` or `load` (and the answer ignored).
    pub const STATE_FROM_THREAD: u32 = 1 << 20;
    /// The param-indication extension has neither function.
    pub const PARAM_INDICATION_EMPTY: u32 = 1 << 21;
    /// `activate` calls the host's `latency.changed`.
    pub const LATENCY_IN_ACTIVATE: u32 = 1 << 22;
    /// `gui.create` asks the host's `request_resize` from inside the call.
    pub const GUI_RESIZE_IN_CREATE: u32 = 1 << 23;
    /// `gui.show` and `gui.hide` return false.
    pub const GUI_REFUSES: u32 = 1 << 24;
    /// The context-menu entry's label is not UTF-8.
    pub const MENU_BAD_LABEL: u32 = 1 << 25;
    /// `context_menu.populate` also calls `add_item` from a thread of its own (the answer is `i[4]` of the
    /// populated record).
    pub const MENU_ADD_FROM_THREAD: u32 = 1 << 26;
    /// The factory's descriptor 0 has a blank name (spaces only).
    pub const DESCRIPTOR_BLANK_NAME: u32 = 1 << 27;
    /// The factory's descriptor 0 has a blank id (an empty string).
    pub const DESCRIPTOR_BLANK_ID: u32 = 1 << 28;
    /// The factory's descriptor 0 has the `clap_version` 0.9.0.
    pub const DESCRIPTOR_OLD_VERSION: u32 = 1 << 29;
    /// A plugin made while this is set has no `start_processing` function.
    pub const NO_START_PROCESSING: u32 = 1 << 30;
    /// A plugin made while this is set has no `process` function.
    pub const NO_PROCESS: u32 = 1 << 31;
}

/// Event fields in [`kind::EVENT`] records, by type.
pub mod slot {
    /// `note_id` (or `param_id` for a param event).
    pub const ID: usize = 5;
    /// `port_index`.
    pub const PORT: usize = 6;
    /// `channel`.
    pub const CHANNEL: usize = 7;
    /// `key`.
    pub const KEY: usize = 8;
    /// A param event's cookie, or a note expression's id.
    pub const EXTRA: usize = 9;
}

/// Modes of [`tutti_test_set_mode`].
pub mod mode {
    /// The plugin pushes valid output events in `process`.
    pub const PUSH_OUT: u32 = 1;
    /// The plugin pushes events the host must refuse (a velocity of 2, an event before the last).
    pub const PUSH_BAD: u32 = 2;
    /// The plugin calls the host's `log` in `process`.
    pub const LOG_IN_PROCESS: u32 = 4;
    /// The plugin sets the constant mask of its output in its first block only, and leaves it alone after.
    pub const MASK_ONCE: u32 = 8;
    /// The plugin records nothing and allocates nothing in `process`.
    pub const QUIET: u32 = 16;
    /// The plugin calls the host's `request_callback` in `process`.
    pub const CALLBACK_IN_PROCESS: u32 = 32;
    /// `process` signals the gate and blocks until it is released (see [`super::tutti_test_gate`]).
    pub const BLOCK: u32 = 64;
    /// The plugin asks the host's `track_info.get` in `process` and records the answer.
    pub const TRACK_INFO_IN_PROCESS: u32 = 128;
    /// The plugin calls the host's `params.clear` in `process`.
    pub const CLEAR_IN_PROCESS: u32 = 256;
    /// The plugin calls the host's `tail.changed` in `process`.
    pub const TAIL_CHANGED_IN_PROCESS: u32 = 512;
    /// The plugin asks the host's `thread_pool.request_exec` in `process` (for the tasks of
    /// `tutti_test_set_exec_tasks`).
    pub const EXEC_IN_PROCESS: u32 = 1024;
    /// A task asks `request_exec` again from inside `exec`.
    pub const EXEC_NESTED: u32 = 2048;
    /// A task calls the host's `log` from inside `exec`.
    pub const EXEC_LOGS: u32 = 4096;
    /// The plugin pushes note ends at times that do not fit the block: a first one at 40, a note on at 5, a
    /// note end at 2 (before the last event), one at 1000 (past the block), a note on at 7 and a note on
    /// with a wildcard channel at 8.
    pub const PUSH_NOTE_ENDS: u32 = 8192;
    /// The plugin pushes events that break events.h's layout rules, each in a heap block of exactly its
    /// `size`: see `push_malformed`.
    pub const PUSH_MALFORMED: u32 = 16384;
    /// `stop_processing` signals the gate and blocks until it is released.
    pub const BLOCK_STOP: u32 = 32768;
    /// `deactivate` signals the gate and blocks until it is released.
    pub const BLOCK_DEACTIVATE: u32 = 65536;
    /// The params extension has no `flush`.
    pub const NULL_FLUSH: u32 = 131072;
    /// The plugin calls the host's `log` in `init`.
    pub const LOG_IN_INIT: u32 = 262_144;
    /// The plugin calls the host's `log` in `destroy`.
    pub const LOG_IN_DESTROY: u32 = 524_288;
    /// `init` returns false.
    pub const FAIL_INIT: u32 = 1_048_576;
    /// `on_timer` unregisters the timer whose id is one more.
    pub const TIMER_ENDS_NEXT: u32 = 2_097_152;
    /// `on_main_thread` calls the host's `request_callback`.
    pub const CALLBACK_IN_ON_MAIN_THREAD: u32 = 4_194_304;
    /// The plugin calls the host's `params.clear` in the calls that are the audio thread's in an active plugin and
    /// are not `process`: `params.flush`, `tail.get`, `audio_ports_activation.set_active`, `flush_events.flush` and
    /// `gain_adjustment_metering.get`.
    pub const CLEAR_IN_AUDIO_CALLS: u32 = 8_388_608;
    /// `params.flush` pushes one value at time 0, as a flush has no other time.
    pub const PUSH_IN_FLUSH: u32 = 16_777_216;
}

/// Operations of [`tutti_test_host_call`].
pub mod op {
    pub const REQUEST_RESTART: u32 = 1;
    pub const REQUEST_PROCESS: u32 = 2;
    pub const REQUEST_CALLBACK: u32 = 3;
    pub const IS_MAIN_THREAD: u32 = 4;
    pub const IS_AUDIO_THREAD: u32 = 5;
    pub const LOG: u32 = 6;
    /// `get_extension("clap.params")` is non-null.
    pub const HAS_PARAMS_EXT: u32 = 7;
    /// `get_extension("clap.thread-check")` is non-null.
    pub const HAS_THREAD_CHECK_EXT: u32 = 8;
    /// `get_extension(HOST_EXTS[arg])` is non-null.
    pub const HAS_EXT: u32 = 20;
    /// `params.rescan(arg)`.
    pub const PARAMS_RESCAN: u32 = 21;
    /// `params.clear(arg >> 32, arg & 0xffff_ffff)`.
    pub const PARAMS_CLEAR: u32 = 22;
    /// `params.request_flush()`.
    pub const PARAMS_REQUEST_FLUSH: u32 = 23;
    /// `audio_ports.is_rescan_flag_supported(arg)`.
    pub const AUDIO_PORTS_IS_RESCAN_FLAG_SUPPORTED: u32 = 24;
    /// `audio_ports.rescan(arg)`.
    pub const AUDIO_PORTS_RESCAN: u32 = 25;
    /// `note_ports.supported_dialects()`; returns the bits.
    pub const NOTE_PORTS_SUPPORTED_DIALECTS: u32 = 26;
    /// `note_ports.rescan(arg)`.
    pub const NOTE_PORTS_RESCAN: u32 = 27;
    /// `audio_ports_config.rescan()`.
    pub const AUDIO_PORTS_CONFIG_RESCAN: u32 = 28;
    /// `surround.changed()`.
    pub const SURROUND_CHANGED: u32 = 29;
    /// `ambisonic.changed()`.
    pub const AMBISONIC_CHANGED: u32 = 30;
    /// `track_info.get()`: records `kind::TRACK_INFO_GOT` and returns the result.
    pub const TRACK_INFO_GET: u32 = 31;
    /// `latency.changed()`.
    pub const LATENCY_CHANGED: u32 = 32;
    /// `tail.changed()`.
    pub const TAIL_CHANGED: u32 = 33;
    /// `state.mark_dirty()`.
    pub const STATE_MARK_DIRTY: u32 = 34;
    /// `note_name.changed()`.
    pub const NOTE_NAME_CHANGED: u32 = 35;
    /// `voice_info.changed()`.
    pub const VOICE_INFO_CHANGED: u32 = 36;
    /// `remote_controls.changed()`.
    pub const REMOTE_CONTROLS_CHANGED: u32 = 37;
    /// `remote_controls.suggest_page(arg)`.
    pub const SUGGEST_PAGE: u32 = 38;
    /// `preset_load.on_error(..)`; `arg` picks the scenario (see `more::host_call`).
    pub const PRESET_ON_ERROR: u32 = 39;
    /// `preset_load.loaded(..)`; `arg` picks the scenario.
    pub const PRESET_LOADED: u32 = 40;
    /// `gui.resize_hints_changed()`.
    pub const GUI_RESIZE_HINTS_CHANGED: u32 = 41;
    /// `gui.request_resize(arg >> 32, arg & 0xffff_ffff)`; returns the answer.
    pub const GUI_REQUEST_RESIZE: u32 = 42;
    /// `gui.request_show()`; returns the answer.
    pub const GUI_REQUEST_SHOW: u32 = 43;
    /// `gui.request_hide()`; returns the answer.
    pub const GUI_REQUEST_HIDE: u32 = 44;
    /// `gui.closed(arg != 0)`.
    pub const GUI_CLOSED: u32 = 45;
    /// `context_menu.populate(target(arg), builder)` with a builder that records the items as
    /// `kind::MENU_ITEM`; returns the answer. The target is `arg`'s low byte: 0 null, 1 global, 2 param 7.
    pub const MENU_POPULATE: u32 = 46;
    /// `context_menu.perform(target(arg & 0xff), arg >> 8)`; returns the answer.
    pub const MENU_PERFORM: u32 = 47;
    /// `context_menu.can_popup()`; returns the answer.
    pub const MENU_CAN_POPUP: u32 = 48;
    /// `context_menu.popup(target(arg), 2, 30, 40)`; returns the answer.
    pub const MENU_POPUP: u32 = 49;
    /// `thread_pool.request_exec(arg)`; returns the answer.
    pub const REQUEST_EXEC: u32 = 50;
    /// `timer_support.register_timer(arg)`; returns the id, or -2 if refused.
    pub const TIMER_REGISTER: u32 = 51;
    /// `timer_support.unregister_timer(arg)`; returns the answer.
    pub const TIMER_UNREGISTER: u32 = 52;
    /// `posix_fd_support.register_fd(arg >> 8, arg & 0xff)`; returns the answer.
    pub const FD_REGISTER: u32 = 53;
    /// `posix_fd_support.modify_fd(arg >> 8, arg & 0xff)`; returns the answer.
    pub const FD_MODIFY: u32 = 54;
    /// `posix_fd_support.unregister_fd(arg >> 8)`; returns the answer.
    pub const FD_UNREGISTER: u32 = 55;
    /// `event_registry.query(name(arg), &mut id)`: the name is `"clap.core"` for 0, an unknown one for 1, null
    /// for 2. Returns the answer in bit 0 and the space id (0x1234 if the host left it) above it.
    pub const EVENT_REGISTRY_QUERY: u32 = 56;
    /// Reads the `audio_port_type` string the first `track_info.get` returned a pointer to, now, without asking
    /// the host again (a plugin may keep the pointer): its first 8 bytes packed, or -1 if it had none.
    pub const TRACK_INFO_CACHED_PORT_TYPE: u32 = 57;
}

/// The host extension ids [`op::HAS_EXT`] indexes.
pub const HOST_EXTS: [&CStr; 19] = [
    c"clap.params",
    c"clap.audio-ports",
    c"clap.audio-ports-config",
    c"clap.note-ports",
    c"clap.surround/4",
    c"clap.surround.draft/4",
    c"clap.ambisonic/3",
    c"clap.ambisonic.draft/3",
    c"clap.track-info/1",
    c"clap.track-info.draft/1",
    c"clap.latency",
    c"clap.tail",
    c"clap.state",
    c"clap.note-name",
    c"clap.voice-info",
    c"clap.remote-controls/2",
    c"clap.remote-controls.draft/2",
    c"clap.preset-load/2",
    c"clap.preset-load.draft/2",
];

/// The cookie the plugin puts on the param events it pushes.
pub const PLUGIN_COOKIE: usize = 0xC00C_1E00;
/// The text of the plugin's own log call.
pub const LOG_TEXT: &CStr = c"hello from the plugin";

/// The length of the long log message (kind 3); kind 4 is one byte longer.
pub const LONG_LOG: usize = 1024;
static LONG: [u8; LONG_LOG + 2] = {
    let mut bytes = [b'a'; LONG_LOG + 2];
    bytes[LONG_LOG + 1] = 0;
    bytes
};

static LOG_SEVERITY: AtomicU32 = AtomicU32::new(CLAP_LOG_WARNING as u32);
static LOG_KIND: AtomicU32 = AtomicU32::new(0);

/// Sets what `mode::LOG_IN_PROCESS` logs: the severity (any `i32`) and the message, `kind` 0 the text
/// [`LOG_TEXT`], 1 a null message, 2 a message that is not UTF-8 (`ab\xFFcd`), 3 [`LONG_LOG`] bytes of `a`,
/// 4 one byte more. `op::LOG` takes its severity from its argument and its message from `kind`.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_log(severity: i32, kind: u32) {
    LOG_SEVERITY.store(severity as u32, Ordering::SeqCst);
    LOG_KIND.store(kind, Ordering::SeqCst);
}

/// Calls the `log` of `host`, if it has one, as `tutti_test_set_log` chose, when the mode holds `when`.
unsafe fn log_when(host: *const clap_host, when: u32) {
    if MODE.load(Ordering::SeqCst) & when == 0 {
        return;
    }
    let ext = unsafe { ((*host).get_extension.unwrap())(host, CLAP_EXT_LOG.as_ptr()) };
    if let Some(log) = unsafe { ext.cast::<clap_host_log>().as_ref() } {
        unsafe { log_to_host(log, host, LOG_SEVERITY.load(Ordering::SeqCst) as i32) };
    }
}

/// Calls the host's `log` with the message `tutti_test_set_log` chose.
unsafe fn log_to_host(log: &clap_host_log, host: *const clap_host, severity: i32) {
    let message = match LOG_KIND.load(Ordering::SeqCst) {
        0 => LOG_TEXT.as_ptr(),
        1 => ptr::null(),
        3 => LONG[1..].as_ptr().cast(),
        4 => LONG.as_ptr().cast(),
        _ => c"ab\xFFcd".as_ptr(),
    };
    unsafe { (log.log.unwrap())(host, severity, message) };
}

static LOG: Mutex<VecDeque<Record>> = Mutex::new(VecDeque::new());
static HOSTS: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());
static INITS: AtomicU32 = AtomicU32::new(0);
/// The path the entry's `init` was last given, as bytes.
static INIT_PATH: Mutex<Vec<u8>> = Mutex::new(Vec::new());
/// Set by `init` when the path names "bad-name": the third descriptor then carries a name that is not UTF-8.
static BAD_NAME: AtomicBool = AtomicBool::new(false);
static DEINITS: AtomicU32 = AtomicU32::new(0);
static SERIAL: AtomicU32 = AtomicU32::new(0);
static MODE: AtomicU32 = AtomicU32::new(0);
static STATUS: AtomicI32 = AtomicI32::new(CLAP_PROCESS_CONTINUE);
static FAIL_ACTIVATE: AtomicBool = AtomicBool::new(false);
static FAIL_START: AtomicBool = AtomicBool::new(false);
static MASK_USED: AtomicBool = AtomicBool::new(false);
/// Whether `process` has entered, and whether it may go on.
static GATE: Mutex<(bool, bool)> = Mutex::new((false, false));
static GATE_CHANGED: Condvar = Condvar::new();

/// Waits on the gate until `done` holds. A gate no one opens fails after a minute, naming the wait and the
/// gate's state `(entered, released)`, so a deadlocked test is a named failure and not a hung job.
fn wait_gate<'a>(
    gate: std::sync::MutexGuard<'a, (bool, bool)>,
    what: &str,
    done: fn(&(bool, bool)) -> bool,
) -> std::sync::MutexGuard<'a, (bool, bool)> {
    let (gate, timeout) = GATE_CHANGED
        .wait_timeout_while(gate, std::time::Duration::from_secs(60), |g| !done(g))
        .unwrap();
    assert!(
        !timeout.timed_out(),
        "the gate was not opened within 60 s while waiting for {what}: (entered, released) = {:?}",
        *gate
    );
    gate
}
/// Which extensions `get_extension` gives, and which of those only under their compat id.
static EXTS: AtomicU32 = AtomicU32::new(ext::ALL);
static COMPAT_ONLY: AtomicU32 = AtomicU32::new(0);
static FAULTS: AtomicU32 = AtomicU32::new(0);
/// The id of the selected ports configuration.
static CURRENT_CONFIG: AtomicU32 = AtomicU32::new(100);

fn record(r: Record) {
    if MODE.load(Ordering::SeqCst) & mode::QUIET != 0 {
        return;
    }
    LOG.lock().unwrap().push_back(r);
}

fn rec(kind: u32, instance: u32) -> Record {
    Record {
        kind,
        instance,
        ..Record::default()
    }
}

/// Pops the oldest record into `out`; false when there is none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_take_record(out: *mut Record) -> bool {
    match LOG.lock().unwrap().pop_front() {
        Some(r) => {
            unsafe { out.write(r) };
            true
        }
        None => false,
    }
}

/// Writes how often the entry's `init` and `deinit` ran.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_counts(inits: *mut u32, deinits: *mut u32) {
    unsafe {
        inits.write(INITS.load(Ordering::SeqCst));
        deinits.write(DEINITS.load(Ordering::SeqCst));
    }
}

/// Writes the path the entry's `init` was last given into `out` (at most `cap` bytes, no NUL) and returns
/// its full length in bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_init_path(out: *mut u8, cap: usize) -> usize {
    let path = INIT_PATH.lock().unwrap();
    let n = path.len().min(cap);
    unsafe { ptr::copy_nonoverlapping(path.as_ptr(), out, n) };
    path.len()
}

/// Sets the [`mode`] bits the plugin acts on in `process`.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_mode(m: u32) {
    MODE.store(m, Ordering::SeqCst);
}

/// Sets the status `process` returns.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_status(s: i32) {
    STATUS.store(s, Ordering::SeqCst);
}

/// Makes `start_processing` return false (or true again).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_fail_start(fail: bool) {
    FAIL_START.store(fail, Ordering::SeqCst);
}

/// The gate of [`mode::BLOCK`]: 0 closes it and forgets that `process` entered, 1 waits until `process` has
/// entered, 2 lets it go on.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_gate(operation: u32) {
    let mut gate = GATE.lock().unwrap();
    match operation {
        0 => *gate = (false, false),
        1 => {
            drop(wait_gate(gate, "a call to enter", |g| g.0));
        }
        _ => {
            gate.1 = true;
            GATE_CHANGED.notify_all();
        }
    }
}

/// Signals the gate that a call entered and blocks until the gate is released.
fn block_on_gate() {
    let mut gate = GATE.lock().unwrap();
    gate.0 = true;
    GATE_CHANGED.notify_all();
    let _gate = wait_gate(gate, "the test to release the gate", |g| g.1);
}

/// Chooses the extensions `get_extension` gives (`present`, [`ext`] bits) and which of them it gives only
/// under their `_COMPAT` id (`compat_only`).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_exts(present: u32, compat_only: u32) {
    EXTS.store(present, Ordering::SeqCst);
    COMPAT_ONLY.store(compat_only, Ordering::SeqCst);
}

/// Sets the [`fault`] bits: which of the plugin's answers break a rule.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_fault(bits: u32) {
    FAULTS.store(bits, Ordering::SeqCst);
}

static UNTERMINATED: AtomicBool = AtomicBool::new(false);

/// While set, every fixed-size text the plugin writes (`set_text`: a port, param, note or remote-controls
/// name, a module path) fills its whole array with `a` and has no NUL.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_unterminated_names(on: bool) {
    UNTERMINATED.store(on, Ordering::SeqCst);
}

/// The channel count of every audio port the plugin declares (2 by default).
static PORT_CHANNELS: AtomicU32 = AtomicU32::new(2);
/// The `in_place_pair` the effect's input port declares; `u64::MAX` is its output's id.
static PORT_INPUT_PAIR: AtomicU64 = AtomicU64::new(u64::MAX);
/// Bits of [`tutti_test_set_ports_fault`].
static PORTS_FAULT: AtomicU32 = AtomicU32::new(0);

/// What `audio_ports.get` refuses (bit 0), whether the extension has no `get` (bit 1) and whether it
/// declares two main outputs (bit 2).
pub mod ports_fault {
    /// `audio_ports.get` returns false for every port it counted.
    pub const GET_REFUSES: u32 = 1;
    /// The audio-ports extension has a `count` and no `get`.
    pub const NO_GET: u32 = 2;
    /// The plugin declares a second output port flagged main (audio-ports.h allows one per direction).
    pub const TWO_MAINS: u32 = 4;
    /// The effect's output port takes 64-bit audio (its input still does not).
    pub const WIDE_OUTPUT: u32 = 8;
}

/// Sets the channel count every audio port declares, and the `in_place_pair` the effect's input declares
/// (`u64::MAX`: its output's id).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_port_shape(channels: u32, input_pair: u64) {
    PORT_CHANNELS.store(channels, Ordering::SeqCst);
    PORT_INPUT_PAIR.store(input_pair, Ordering::SeqCst);
}

/// The port type every audio port declares: 0 stereo, 1 mono, 2 surround, 3 ambisonic, 4 none.
static PORT_TYPE: AtomicU32 = AtomicU32::new(0);

/// Sets the port type every audio port declares: 0 stereo (the default), 1 mono, 2 surround, 3 ambisonic, 4 none.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_port_type(port_type: u32) {
    PORT_TYPE.store(port_type, Ordering::SeqCst);
}

/// Sets the [`ports_fault`] bits.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_ports_fault(bits: u32) {
    PORTS_FAULT.store(bits, Ordering::SeqCst);
}

/// Bits of [`tutti_test_set_ids_fault`]: what breaks a parameter's or a plugin's identity.
pub mod ids_fault {
    /// Param index 2 has index 0's id.
    pub const DUPLICATE_PARAM: u32 = 1;
    /// The factory's `create_plugin` answers null for every id, listed or not.
    pub const CREATE_NULL: u32 = 2;
}

static IDS_FAULT: AtomicU32 = AtomicU32::new(0);

/// Sets the [`ids_fault`] bits.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_ids_fault(bits: u32) {
    IDS_FAULT.store(bits, Ordering::SeqCst);
}

fn faulty(bit: u32) -> bool {
    FAULTS.load(Ordering::SeqCst) & bit != 0
}

/// Makes `activate` return false (or true again).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_fail_activate(fail: bool) {
    FAIL_ACTIVATE.store(fail, Ordering::SeqCst);
}

/// Calls the host as instance `serial`, on the calling thread. Returns the call's answer (0 or 1 for a
/// question), or -1 when there is no such instance or extension.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_host_call(serial: u32, operation: u32, arg: i64) -> i64 {
    let host = HOSTS
        .lock()
        .unwrap()
        .iter()
        .find(|(s, _)| *s == serial)
        .map(|(_, h)| *h as *const clap_host);
    let Some(host) = host else { return -1 };
    unsafe {
        let h = &*host;
        let thread_check = || {
            let ext = (h.get_extension.unwrap())(host, CLAP_EXT_THREAD_CHECK.as_ptr())
                as *const clap_host_thread_check;
            ext.as_ref()
        };
        match operation {
            op::REQUEST_RESTART => (h.request_restart.unwrap())(host),
            op::REQUEST_PROCESS => (h.request_process.unwrap())(host),
            op::REQUEST_CALLBACK => (h.request_callback.unwrap())(host),
            op::IS_MAIN_THREAD => {
                return thread_check().map_or(-1, |t| i64::from((t.is_main_thread.unwrap())(host)));
            }
            op::IS_AUDIO_THREAD => {
                return thread_check()
                    .map_or(-1, |t| i64::from((t.is_audio_thread.unwrap())(host)));
            }
            op::LOG => {
                let ext =
                    (h.get_extension.unwrap())(host, CLAP_EXT_LOG.as_ptr()) as *const clap_host_log;
                let Some(ext) = ext.as_ref() else { return -1 };
                log_to_host(ext, host, arg as i32);
            }
            op::HAS_PARAMS_EXT => {
                return i64::from(
                    !(h.get_extension.unwrap())(host, c"clap.params".as_ptr()).is_null(),
                );
            }
            op::HAS_THREAD_CHECK_EXT => return i64::from(thread_check().is_some()),
            op::HAS_EXT => {
                let Some(id) = HOST_EXTS.get(arg as usize) else {
                    return -1;
                };
                return i64::from(!(h.get_extension.unwrap())(host, id.as_ptr()).is_null());
            }
            op::PARAMS_RESCAN | op::PARAMS_CLEAR | op::PARAMS_REQUEST_FLUSH => {
                let Some(ext) = host_ext::<clap_host_params>(host, CLAP_EXT_PARAMS) else {
                    return -1;
                };
                match operation {
                    op::PARAMS_RESCAN => (ext.rescan.unwrap())(host, arg as u32),
                    op::PARAMS_CLEAR => (ext.clear.unwrap())(host, (arg >> 32) as u32, arg as u32),
                    _ => (ext.request_flush.unwrap())(host),
                }
            }
            op::AUDIO_PORTS_IS_RESCAN_FLAG_SUPPORTED | op::AUDIO_PORTS_RESCAN => {
                let Some(ext) = host_ext::<clap_host_audio_ports>(host, c"clap.audio-ports") else {
                    return -1;
                };
                if operation == op::AUDIO_PORTS_RESCAN {
                    (ext.rescan.unwrap())(host, arg as u32);
                } else {
                    return i64::from((ext.is_rescan_flag_supported.unwrap())(host, arg as u32));
                }
            }
            op::NOTE_PORTS_SUPPORTED_DIALECTS | op::NOTE_PORTS_RESCAN => {
                let Some(ext) = host_ext::<clap_host_note_ports>(host, CLAP_EXT_NOTE_PORTS) else {
                    return -1;
                };
                if operation == op::NOTE_PORTS_RESCAN {
                    (ext.rescan.unwrap())(host, arg as u32);
                } else {
                    return i64::from((ext.supported_dialects.unwrap())(host));
                }
            }
            op::AUDIO_PORTS_CONFIG_RESCAN => {
                let Some(ext) =
                    host_ext::<clap_host_audio_ports_config>(host, CLAP_EXT_AUDIO_PORTS_CONFIG)
                else {
                    return -1;
                };
                (ext.rescan.unwrap())(host);
            }
            op::SURROUND_CHANGED => {
                let Some(ext) = host_ext::<clap_host_surround>(host, CLAP_EXT_SURROUND) else {
                    return -1;
                };
                (ext.changed.unwrap())(host);
            }
            op::AMBISONIC_CHANGED => {
                let Some(ext) = host_ext::<clap_host_ambisonic>(host, CLAP_EXT_AMBISONIC) else {
                    return -1;
                };
                (ext.changed.unwrap())(host);
            }
            op::TRACK_INFO_GET => return read_track_info(host, serial),
            op::TRACK_INFO_CACHED_PORT_TYPE => {
                let cached = CACHED_PORT_TYPE.load(Ordering::SeqCst);
                if cached.is_null() {
                    return -1;
                }
                return pack(CStr::from_ptr(cached).to_bytes());
            }
            other => return more::host_call(host, other, arg).unwrap_or(-1),
        }
    }
    0
}

/// The host's extension `id`, or `None` when it has none (the stable id, then its compat id are the
/// caller's to try).
unsafe fn host_ext<'a, T>(host: *const clap_host, id: &CStr) -> Option<&'a T> {
    unsafe {
        let ext = ((*host).get_extension.unwrap())(host, id.as_ptr()).cast::<T>();
        ext.as_ref()
    }
}

/// The `audio_port_type` pointer the first `track_info.get` gave, which a plugin may keep.
static CACHED_PORT_TYPE: std::sync::atomic::AtomicPtr<c_char> =
    std::sync::atomic::AtomicPtr::new(ptr::null_mut());

/// Asks the host's `track_info.get` and records the answer (stable id, then compat); returns the result, or
/// -1 when the host has no `track-info`.
unsafe fn read_track_info(host: *const clap_host, serial: u32) -> i64 {
    unsafe {
        let ext = host_ext::<clap_host_track_info>(host, CLAP_EXT_TRACK_INFO)
            .or_else(|| host_ext::<clap_host_track_info>(host, CLAP_EXT_TRACK_INFO_COMPAT));
        let Some(ext) = ext else { return -1 };
        let mut info = clap_track_info {
            flags: 0,
            name: [0; 256],
            color: clap_sys::color::CLAP_COLOR_TRANSPARENT,
            audio_channel_count: 0,
            audio_port_type: ptr::null(),
        };
        let ok = (ext.get.unwrap())(host, &raw mut info);
        let mut r = rec(kind::TRACK_INFO_GOT, serial);
        r.i[0] = i64::from(ok);
        if ok {
            r.i[1] = info.flags as i64;
            r.i[2] = i64::from(info.audio_channel_count);
            r.i[3] = i64::from(info.color.alpha) << 24
                | i64::from(info.color.red) << 16
                | i64::from(info.color.green) << 8
                | i64::from(info.color.blue);
            let name: Vec<u8> = info
                .name
                .iter()
                .map(|&c| c as u8)
                .take_while(|&b| b != 0)
                .collect();
            r.i[4] = pack(&name);
            if !info.audio_port_type.is_null() {
                r.i[5] = pack(CStr::from_ptr(info.audio_port_type).to_bytes());
            }
            // The first pointer is kept, as a plugin that caches it keeps the first.
            let _ = CACHED_PORT_TYPE.compare_exchange(
                ptr::null_mut(),
                info.audio_port_type.cast_mut(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
        record(r);
        i64::from(ok)
    }
}

#[repr(C)]
struct Features([*const c_char; 3]);
// SAFETY: the pointers name `'static` C string literals.
unsafe impl Sync for Features {}

static INSTRUMENT_FEATURES: Features =
    Features([c"instrument".as_ptr(), c"stereo".as_ptr(), ptr::null()]);
static EFFECT_FEATURES: Features =
    Features([c"audio-effect".as_ptr(), c"stereo".as_ptr(), ptr::null()]);
static NO_FEATURES: Features = Features([ptr::null(), ptr::null(), ptr::null()]);

/// The id of the instrument descriptor.
pub const INSTRUMENT_ID: &CStr = c"tutti.test.instrument";
/// The id of the effect descriptor.
pub const EFFECT_ID: &CStr = c"tutti.test.effect";

static DESCRIPTORS: [clap_plugin_descriptor; 3] = [
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: INSTRUMENT_ID.as_ptr(),
        name: c"Test Instrument".as_ptr(),
        vendor: c"tutti".as_ptr(),
        url: ptr::null(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        version: c"1.0".as_ptr(),
        description: c"records what the host does".as_ptr(),
        features: INSTRUMENT_FEATURES.0.as_ptr(),
    },
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: EFFECT_ID.as_ptr(),
        name: c"Test Effect".as_ptr(),
        vendor: ptr::null(),
        url: c"https://example.invalid/effect".as_ptr(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        version: ptr::null(),
        description: ptr::null(),
        features: EFFECT_FEATURES.0.as_ptr(),
    },
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: c"tutti.test.third".as_ptr(),
        name: c"Test Third".as_ptr(),
        vendor: ptr::null(),
        url: ptr::null(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        version: ptr::null(),
        description: ptr::null(),
        features: NO_FEATURES.0.as_ptr(),
    },
];

static FACTORY: clap_plugin_factory = clap_plugin_factory {
    get_plugin_count: Some(factory_count),
    get_plugin_descriptor: Some(factory_descriptor),
    create_plugin: Some(factory_create),
};

/// What every count of a list answers instead of its own when not 0 (`tutti_test_set_count`).
static COUNT: AtomicU32 = AtomicU32::new(0);

/// Makes every count of a list (descriptors, ports, configs, params, names, pages, and the drafts' and preset
/// discovery's) answer `count`; 0 gives each its own again.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_count(count: u32) {
    COUNT.store(count, Ordering::SeqCst);
}

pub(crate) fn counted(own: u32) -> u32 {
    match COUNT.load(Ordering::SeqCst) {
        0 => own,
        count => count,
    }
}

unsafe extern "C" fn factory_count(_: *const clap_plugin_factory) -> u32 {
    counted(DESCRIPTORS.len() as u32)
}

/// A descriptor whose `id`, `name` or version is broken, as `fault::DESCRIPTOR_*` asks for.
const fn broken(
    version: clap_sys::version::clap_version,
    id: &'static CStr,
    name: &'static CStr,
) -> clap_plugin_descriptor {
    clap_plugin_descriptor {
        clap_version: version,
        id: id.as_ptr(),
        name: name.as_ptr(),
        vendor: ptr::null(),
        url: ptr::null(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        version: ptr::null(),
        description: ptr::null(),
        features: NO_FEATURES.0.as_ptr(),
    }
}

/// The third descriptor when the library's path names "bad-name": 0xFF is never UTF-8.
static NOT_UTF8_NAME: clap_plugin_descriptor =
    broken(CLAP_VERSION, c"tutti.test.bad-name", c"bad\xFFname");
static BLANK_NAME: clap_plugin_descriptor = broken(CLAP_VERSION, INSTRUMENT_ID, c"   ");
static BLANK_ID: clap_plugin_descriptor = broken(CLAP_VERSION, c"", c"Blank id");
static OLD_VERSION: clap_plugin_descriptor = broken(
    clap_sys::version::clap_version {
        major: 0,
        minor: 9,
        revision: 0,
    },
    INSTRUMENT_ID,
    c"Old version",
);

unsafe extern "C" fn factory_descriptor(
    _: *const clap_plugin_factory,
    index: u32,
) -> *const clap_plugin_descriptor {
    if index == 0 {
        for (bit, descriptor) in [
            (fault::DESCRIPTOR_BLANK_NAME, &BLANK_NAME),
            (fault::DESCRIPTOR_BLANK_ID, &BLANK_ID),
            (fault::DESCRIPTOR_OLD_VERSION, &OLD_VERSION),
        ] {
            if faulty(bit) {
                return descriptor;
            }
        }
    }
    if index == 2 && BAD_NAME.load(Ordering::SeqCst) {
        return &NOT_UTF8_NAME;
    }
    DESCRIPTORS
        .get(index as usize)
        .map_or(ptr::null(), |d| d as *const _)
}

/// `clap_entry`: the object a host loads.
#[unsafe(no_mangle)]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry {
    clap_version: CLAP_VERSION,
    init: Some(entry_init),
    deinit: Some(entry_deinit),
    get_factory: Some(entry_get_factory),
};

unsafe extern "C" fn entry_init(path: *const c_char) -> bool {
    // The path names what the plugin does, so a test asks for it by the library's name (a copy with its
    // bytes patched would break a macOS code signature):
    // - "refuse-init": the entry refuses;
    // - "bad-name": the third descriptor's name is not UTF-8.
    let given = unsafe { CStr::from_ptr(path) };
    *INIT_PATH.lock().unwrap() = given.to_bytes().to_vec();
    let text = given.to_string_lossy();
    let refuse = text.contains("refuse-init");
    BAD_NAME.store(text.contains("bad-name"), Ordering::SeqCst);
    let mut r = rec(kind::ENTRY_INIT, 0);
    r.i[0] = i64::from(!refuse);
    record(r);
    if !refuse {
        INITS.fetch_add(1, Ordering::SeqCst);
    }
    !refuse
}

unsafe extern "C" fn entry_deinit() {
    DEINITS.fetch_add(1, Ordering::SeqCst);
    record(rec(kind::ENTRY_DEINIT, 0));
}

unsafe extern "C" fn entry_get_factory(id: *const c_char) -> *const c_void {
    let id = unsafe { CStr::from_ptr(id) };
    // `i[0]`: which factory was asked for, 1 plugin, 2 preset discovery, 3 its compat id, 0 another.
    let mut r = rec(kind::GET_FACTORY, 0);
    r.i[0] = match id {
        _ if id == CLAP_PLUGIN_FACTORY_ID => 1,
        _ if id == CLAP_PRESET_DISCOVERY_FACTORY_ID => 2,
        _ if id == CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT => 3,
        _ => 0,
    };
    record(r);
    if id == CLAP_PLUGIN_FACTORY_ID {
        (&raw const FACTORY).cast()
    } else if (id == CLAP_PRESET_DISCOVERY_FACTORY_ID
        && discovery::answers(discovery::FACTORY_STABLE))
        || (id == CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT
            && discovery::answers(discovery::FACTORY_COMPAT))
    {
        (&raw const discovery::FACTORY).cast()
    } else {
        drafts::factory(id)
    }
}

#[repr(C)]
struct Instance {
    clap: clap_plugin,
    host: *const clap_host,
    serial: u32,
    is_effect: bool,
}

unsafe extern "C" fn factory_create(
    _: *const clap_plugin_factory,
    host: *const clap_host,
    id: *const c_char,
) -> *const clap_plugin {
    let id = unsafe { CStr::from_ptr(id) };
    let index = if id == INSTRUMENT_ID {
        0
    } else if id == EFFECT_ID {
        1
    } else {
        -1
    };
    let mut r = rec(kind::CREATE, 0);
    r.i[0] = index;
    record(r);
    if index < 0 || IDS_FAULT.load(Ordering::SeqCst) & ids_fault::CREATE_NULL != 0 {
        return ptr::null();
    }
    let serial = SERIAL.fetch_add(1, Ordering::SeqCst) + 1;
    HOSTS.lock().unwrap().push((serial, host as usize));
    let instance = Box::new(Instance {
        clap: clap_plugin {
            desc: &DESCRIPTORS[index as usize],
            plugin_data: ptr::null_mut(),
            init: Some(plugin_init),
            destroy: Some(plugin_destroy),
            activate: Some(plugin_activate),
            deactivate: Some(plugin_deactivate),
            start_processing: (!faulty(fault::NO_START_PROCESSING)).then_some(plugin_start as _),
            stop_processing: Some(plugin_stop),
            reset: Some(plugin_reset),
            process: (!faulty(fault::NO_PROCESS)).then_some(plugin_process as _),
            get_extension: Some(plugin_extension),
            on_main_thread: Some(plugin_on_main_thread),
        },
        host,
        serial,
        is_effect: index == 1,
    });
    let raw = Box::into_raw(instance);
    unsafe { (*raw).clap.plugin_data = raw.cast() };
    raw.cast()
}

unsafe fn instance<'a>(plugin: *const clap_plugin) -> &'a Instance {
    unsafe { &*(*plugin).plugin_data.cast::<Instance>() }
}

unsafe extern "C" fn plugin_init(plugin: *const clap_plugin) -> bool {
    let me = unsafe { instance(plugin) };
    let host = unsafe { &*me.host };
    let mut r = rec(kind::PLUGIN_INIT, me.serial);
    unsafe {
        let tc = (host.get_extension.unwrap())(me.host, CLAP_EXT_THREAD_CHECK.as_ptr())
            as *const clap_host_thread_check;
        if let Some(tc) = tc.as_ref() {
            r.i[0] = 1;
            r.i[1] = i64::from((tc.is_main_thread.unwrap())(me.host));
        }
        r.i[2] =
            i64::from(!(host.get_extension.unwrap())(me.host, CLAP_EXT_LOG.as_ptr()).is_null());
    }
    record(r);
    // A plugin reads the track "when the plugin is created".
    unsafe { read_track_info(me.host, me.serial) };
    unsafe { log_when(me.host, mode::LOG_IN_INIT) };
    MODE.load(Ordering::SeqCst) & mode::FAIL_INIT == 0
}

unsafe extern "C" fn plugin_destroy(plugin: *const clap_plugin) {
    let serial = unsafe { instance(plugin) }.serial;
    drafts::in_destroy(serial);
    unsafe { log_when(instance(plugin).host, mode::LOG_IN_DESTROY) };
    record(rec(kind::DESTROY, serial));
    HOSTS.lock().unwrap().retain(|(s, _)| *s != serial);
    drop(unsafe { Box::from_raw(plugin.cast_mut().cast::<Instance>()) });
}

unsafe extern "C" fn plugin_activate(
    plugin: *const clap_plugin,
    rate: f64,
    min: u32,
    max: u32,
) -> bool {
    let me = unsafe { instance(plugin) };
    let mut r = rec(kind::ACTIVATE, me.serial);
    r.f[0] = rate;
    r.i[0] = i64::from(min);
    r.i[1] = i64::from(max);
    record(r);
    if faulty(fault::LATENCY_IN_ACTIVATE) {
        unsafe { more::host_call(me.host, op::LATENCY_CHANGED, 0) };
    }
    unsafe { drafts::in_activate(me.host, me.serial) };
    !FAIL_ACTIVATE.load(Ordering::SeqCst)
}

unsafe extern "C" fn plugin_deactivate(plugin: *const clap_plugin) {
    let me = unsafe { instance(plugin) };
    let mut r = rec(kind::DEACTIVATE, me.serial);
    // What the host's thread-check says about this call: CLAP makes `deactivate` `[main-thread]`.
    let host = unsafe { &*me.host };
    let tc = unsafe { (host.get_extension.unwrap())(me.host, CLAP_EXT_THREAD_CHECK.as_ptr()) }
        as *const clap_host_thread_check;
    r.i[0] = unsafe { tc.as_ref() }.map_or(-1, |t| {
        i64::from(unsafe { (t.is_audio_thread.unwrap())(me.host) })
    });
    r.i[1] = i64::from(IN_PROCESS.load(Ordering::SeqCst));
    record(r);
    if MODE.load(Ordering::SeqCst) & mode::BLOCK_DEACTIVATE != 0 {
        block_on_gate();
    }
}

unsafe extern "C" fn plugin_start(plugin: *const clap_plugin) -> bool {
    record(rec(kind::START, unsafe { instance(plugin) }.serial));
    !FAIL_START.load(Ordering::SeqCst)
}

unsafe extern "C" fn plugin_stop(plugin: *const clap_plugin) {
    let mut r = rec(kind::STOP, unsafe { instance(plugin) }.serial);
    r.i[1] = i64::from(IN_PROCESS.load(Ordering::SeqCst));
    record(r);
    if MODE.load(Ordering::SeqCst) & mode::BLOCK_STOP != 0 {
        block_on_gate();
    }
}

unsafe extern "C" fn plugin_reset(plugin: *const clap_plugin) {
    record(rec(kind::RESET, unsafe { instance(plugin) }.serial));
}

unsafe extern "C" fn plugin_on_main_thread(plugin: *const clap_plugin) {
    record(rec(
        kind::ON_MAIN_THREAD,
        unsafe { instance(plugin) }.serial,
    ));
    if MODE.load(Ordering::SeqCst) & mode::CALLBACK_IN_ON_MAIN_THREAD != 0 {
        let host = unsafe { instance(plugin) }.host;
        unsafe { ((*host).request_callback.unwrap())(host) };
    }
}

fn port_info(id: u32, flags: u32, pair: u32, info: &mut clap_audio_port_info) {
    info.id = id;
    info.name = [0; 256];
    info.name[0] = if faulty(fault::BAD_PORT_NAME) {
        0xFFu8 as c_char
    } else {
        b'p' as c_char
    };
    if UNTERMINATED.load(Ordering::SeqCst) {
        info.name.fill(b'a' as c_char);
    }
    info.flags = flags;
    info.channel_count = PORT_CHANNELS.load(Ordering::SeqCst);
    info.port_type = match PORT_TYPE.load(Ordering::SeqCst) {
        1 => CLAP_PORT_MONO.as_ptr(),
        2 => CLAP_PORT_SURROUND.as_ptr(),
        3 => CLAP_PORT_AMBISONIC.as_ptr(),
        4 => ptr::null(),
        _ => CLAP_PORT_STEREO.as_ptr(),
    };
    info.in_place_pair = pair;
}

static AUDIO_PORTS: clap_plugin_audio_ports = clap_plugin_audio_ports {
    count: Some(ports_count),
    get: Some(ports_get),
};

static AUDIO_PORTS_WITHOUT_GET: clap_plugin_audio_ports = clap_plugin_audio_ports {
    count: Some(ports_count),
    get: None,
};

unsafe extern "C" fn ports_count(plugin: *const clap_plugin, is_input: bool) -> u32 {
    let me = unsafe { instance(plugin) };
    let second_main = !is_input && PORTS_FAULT.load(Ordering::SeqCst) & ports_fault::TWO_MAINS != 0;
    crate::counted(u32::from(me.is_effect || !is_input) + u32::from(second_main))
}

unsafe extern "C" fn ports_get(
    plugin: *const clap_plugin,
    index: u32,
    is_input: bool,
    info: *mut clap_audio_port_info,
) -> bool {
    let me = unsafe { instance(plugin) };
    if !is_input && index == 1 && PORTS_FAULT.load(Ordering::SeqCst) & ports_fault::TWO_MAINS != 0 {
        // A second main output, under an id of its own.
        port_info(21, CLAP_AUDIO_PORT_IS_MAIN, CLAP_INVALID_ID, unsafe {
            &mut *info
        });
        return true;
    }
    if index != 0
        || (is_input && !me.is_effect)
        || PORTS_FAULT.load(Ordering::SeqCst) & ports_fault::GET_REFUSES != 0
    {
        return false;
    }
    let info = unsafe { &mut *info };
    if me.is_effect {
        // The effect pairs its input 10 with its output 20 and takes 32-bit audio only.
        let (id, pair) = if is_input { (10, 20) } else { (20, 10) };
        let input_pair = PORT_INPUT_PAIR.load(Ordering::SeqCst);
        let pair = if is_input && input_pair != u64::MAX {
            input_pair as u32
        } else {
            pair
        };
        let wide = !is_input && PORTS_FAULT.load(Ordering::SeqCst) & ports_fault::WIDE_OUTPUT != 0;
        let flags = if wide {
            CLAP_AUDIO_PORT_IS_MAIN | CLAP_AUDIO_PORT_SUPPORTS_64BITS
        } else {
            CLAP_AUDIO_PORT_IS_MAIN
        };
        port_info(id, flags, pair, info);
    } else {
        port_info(
            20,
            CLAP_AUDIO_PORT_IS_MAIN | CLAP_AUDIO_PORT_SUPPORTS_64BITS,
            CLAP_INVALID_ID,
            info,
        );
    }
    true
}

/// The extension `id` names, if the plugin exposes it as `EXTS` and `COMPAT_ONLY` say: an extension in
/// `COMPAT_ONLY` answers its compat id alone.
fn extension_for(id: &CStr) -> *const c_void {
    let present = EXTS.load(Ordering::SeqCst);
    let compat_only = COMPAT_ONLY.load(Ordering::SeqCst);
    let table: [(u32, &CStr, Option<&CStr>, *const c_void); 25] = [
        (
            ext::AUDIO_PORTS,
            CLAP_EXT_AUDIO_PORTS,
            None,
            if PORTS_FAULT.load(Ordering::SeqCst) & ports_fault::NO_GET != 0 {
                (&raw const AUDIO_PORTS_WITHOUT_GET).cast()
            } else {
                (&raw const AUDIO_PORTS).cast()
            },
        ),
        (
            ext::AUDIO_PORTS_CONFIG,
            CLAP_EXT_AUDIO_PORTS_CONFIG,
            None,
            (&raw const AUDIO_PORTS_CONFIG).cast(),
        ),
        (
            ext::AUDIO_PORTS_CONFIG_INFO,
            CLAP_EXT_AUDIO_PORTS_CONFIG_INFO,
            Some(CLAP_EXT_AUDIO_PORTS_CONFIG_INFO_COMPAT),
            (&raw const AUDIO_PORTS_CONFIG_INFO).cast(),
        ),
        (
            ext::AUDIO_PORTS_ACTIVATION,
            CLAP_EXT_AUDIO_PORTS_ACTIVATION,
            Some(CLAP_EXT_AUDIO_PORTS_ACTIVATION_COMPAT),
            (&raw const AUDIO_PORTS_ACTIVATION).cast(),
        ),
        (
            ext::CONFIGURABLE_AUDIO_PORTS,
            CLAP_EXT_CONFIGURABLE_AUDIO_PORTS,
            Some(CLAP_EXT_CONFIGURABLE_AUDIO_PORTS_COMPAT),
            (&raw const CONFIGURABLE).cast(),
        ),
        (
            ext::NOTE_PORTS,
            CLAP_EXT_NOTE_PORTS,
            None,
            (&raw const NOTE_PORTS).cast(),
        ),
        (
            ext::SURROUND,
            CLAP_EXT_SURROUND,
            Some(CLAP_EXT_SURROUND_COMPAT),
            (&raw const SURROUND).cast(),
        ),
        (
            ext::AMBISONIC,
            CLAP_EXT_AMBISONIC,
            Some(CLAP_EXT_AMBISONIC_COMPAT),
            (&raw const AMBISONIC).cast(),
        ),
        (
            ext::PARAMS,
            CLAP_EXT_PARAMS,
            None,
            if MODE.load(Ordering::SeqCst) & mode::NULL_FLUSH == 0 {
                (&raw const PARAMS).cast()
            } else {
                (&raw const PARAMS_NO_FLUSH).cast()
            },
        ),
        (
            ext::TRACK_INFO,
            CLAP_EXT_TRACK_INFO,
            Some(CLAP_EXT_TRACK_INFO_COMPAT),
            (&raw const TRACK_INFO).cast(),
        ),
        (
            ext::LATENCY,
            clap_sys::ext::latency::CLAP_EXT_LATENCY,
            None,
            (&raw const more::LATENCY_EXT).cast(),
        ),
        (
            ext::TAIL,
            clap_sys::ext::tail::CLAP_EXT_TAIL,
            None,
            (&raw const more::TAIL_EXT).cast(),
        ),
        (
            ext::RENDER,
            clap_sys::ext::render::CLAP_EXT_RENDER,
            None,
            (&raw const more::RENDER_EXT).cast(),
        ),
        (
            ext::STATE,
            clap_sys::ext::state::CLAP_EXT_STATE,
            None,
            (&raw const more::STATE_EXT).cast(),
        ),
        (
            ext::STATE_CONTEXT,
            clap_sys::ext::state_context::CLAP_EXT_STATE_CONTEXT,
            None,
            (&raw const more::STATE_CONTEXT_EXT).cast(),
        ),
        (
            ext::NOTE_NAME,
            clap_sys::ext::note_name::CLAP_EXT_NOTE_NAME,
            None,
            (&raw const more::NOTE_NAME_EXT).cast(),
        ),
        (
            ext::VOICE_INFO,
            clap_sys::ext::voice_info::CLAP_EXT_VOICE_INFO,
            None,
            (&raw const more::VOICE_INFO_EXT).cast(),
        ),
        (
            ext::REMOTE_CONTROLS,
            clap_sys::ext::remote_controls::CLAP_EXT_REMOTE_CONTROLS,
            Some(clap_sys::ext::remote_controls::CLAP_EXT_REMOTE_CONTROLS_COMPAT),
            (&raw const more::REMOTE_CONTROLS_EXT).cast(),
        ),
        (
            ext::PRESET_LOAD,
            clap_sys::ext::preset_load::CLAP_EXT_PRESET_LOAD,
            Some(clap_sys::ext::preset_load::CLAP_EXT_PRESET_LOAD_COMPAT),
            (&raw const more::PRESET_LOAD_EXT).cast(),
        ),
        (
            ext::PARAM_INDICATION,
            clap_sys::ext::param_indication::CLAP_EXT_PARAM_INDICATION,
            Some(clap_sys::ext::param_indication::CLAP_EXT_PARAM_INDICATION_COMPAT),
            (&raw const more::PARAM_INDICATION_EXT).cast(),
        ),
        (
            ext::GUI,
            clap_sys::ext::gui::CLAP_EXT_GUI,
            None,
            (&raw const ui::GUI_EXT).cast(),
        ),
        (
            ext::CONTEXT_MENU,
            clap_sys::ext::context_menu::CLAP_EXT_CONTEXT_MENU,
            Some(clap_sys::ext::context_menu::CLAP_EXT_CONTEXT_MENU_COMPAT),
            (&raw const ui::CONTEXT_MENU_EXT).cast(),
        ),
        (
            ext::THREAD_POOL,
            clap_sys::ext::thread_pool::CLAP_EXT_THREAD_POOL,
            None,
            (&raw const ui::THREAD_POOL_EXT).cast(),
        ),
        (
            ext::TIMER_SUPPORT,
            clap_sys::ext::timer_support::CLAP_EXT_TIMER_SUPPORT,
            None,
            (&raw const ui::TIMER_SUPPORT_EXT).cast(),
        ),
        (
            ext::POSIX_FD_SUPPORT,
            clap_sys::ext::posix_fd_support::CLAP_EXT_POSIX_FD_SUPPORT,
            None,
            (&raw const ui::POSIX_FD_SUPPORT_EXT).cast(),
        ),
    ];
    for (bit, stable, compat, vtable) in table {
        if present & bit == 0 {
            continue;
        }
        if id == stable && compat_only & bit == 0 {
            if bit == ext::PARAM_INDICATION && faulty(fault::PARAM_INDICATION_EMPTY) {
                return (&raw const more::PARAM_INDICATION_EMPTY).cast();
            }
            return vtable;
        }
        if compat == Some(id) {
            if bit == ext::PARAM_INDICATION && faulty(fault::PARAM_INDICATION_EMPTY) {
                return (&raw const more::PARAM_INDICATION_EMPTY).cast();
            }
            if bit == ext::SURROUND && faulty(fault::COMPAT_DIFFERS) {
                return (&raw const SURROUND_ALT).cast();
            }
            return vtable;
        }
    }
    drafts::extension(id)
}

unsafe extern "C" fn plugin_extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
    extension_for(unsafe { CStr::from_ptr(id) })
}

// ---- audio-ports-config -------------------------------------------------------------------------

static AUDIO_PORTS_CONFIG: clap_plugin_audio_ports_config = clap_plugin_audio_ports_config {
    count: Some(config_count),
    get: Some(config_get),
    select: Some(config_select),
};

static AUDIO_PORTS_CONFIG_INFO: clap_plugin_audio_ports_config_info =
    clap_plugin_audio_ports_config_info {
        current_config: Some(config_current),
        get: Some(config_info_get),
    };

/// The two configurations: 100 "Stereo" (one stereo input and output, both main) and 200 "Mono out" (no
/// input, one mono output that is main).
unsafe extern "C" fn config_count(_: *const clap_plugin) -> u32 {
    crate::counted(2)
}

unsafe extern "C" fn config_get(
    _: *const clap_plugin,
    index: u32,
    config: *mut clap_audio_ports_config,
) -> bool {
    let c = unsafe { &mut *config };
    c.name = [0; 256];
    match index {
        0 => {
            c.id = 100;
            c.name[..6].copy_from_slice(&[
                b'S' as c_char,
                b't' as _,
                b'e' as _,
                b'r' as _,
                b'e' as _,
                b'o' as _,
            ]);
            c.input_port_count = 1;
            c.output_port_count = 1;
            c.has_main_input = true;
            c.main_input_channel_count = PORT_CHANNELS.load(Ordering::SeqCst);
            c.main_input_port_type = CLAP_PORT_STEREO.as_ptr();
            c.has_main_output = true;
            c.main_output_channel_count = PORT_CHANNELS.load(Ordering::SeqCst);
            c.main_output_port_type = CLAP_PORT_STEREO.as_ptr();
        }
        1 => {
            c.id = 200;
            c.name[..8].copy_from_slice(&[
                b'M' as c_char,
                b'o' as _,
                b'n' as _,
                b'o' as _,
                b' ' as _,
                b'o' as _,
                b'u' as _,
                b't' as _,
            ]);
            c.input_port_count = 0;
            c.output_port_count = 1;
            c.has_main_input = false;
            c.main_input_channel_count = 0;
            c.main_input_port_type = ptr::null();
            c.has_main_output = true;
            c.main_output_channel_count = 1;
            c.main_output_port_type = clap_sys::ext::audio_ports::CLAP_PORT_MONO.as_ptr();
        }
        _ => return false,
    }
    true
}

unsafe extern "C" fn config_select(plugin: *const clap_plugin, id: u32) -> bool {
    let mut r = rec(kind::SELECT_CONFIG, unsafe { instance(plugin) }.serial);
    r.i[0] = i64::from(id);
    record(r);
    if id == 100 || id == 200 {
        CURRENT_CONFIG.store(id, Ordering::SeqCst);
        true
    } else {
        false
    }
}

unsafe extern "C" fn config_current(_: *const clap_plugin) -> u32 {
    CURRENT_CONFIG.load(Ordering::SeqCst)
}

unsafe extern "C" fn config_info_get(
    _: *const clap_plugin,
    config_id: u32,
    port_index: u32,
    is_input: bool,
    info: *mut clap_audio_port_info,
) -> bool {
    let info = unsafe { &mut *info };
    match (config_id, is_input, port_index) {
        (100, _, 0) => port_info(1, CLAP_AUDIO_PORT_IS_MAIN, CLAP_INVALID_ID, info),
        (200, false, 0) => {
            port_info(2, CLAP_AUDIO_PORT_IS_MAIN, CLAP_INVALID_ID, info);
            info.channel_count = 1;
            info.port_type = clap_sys::ext::audio_ports::CLAP_PORT_MONO.as_ptr();
        }
        _ => return false,
    }
    true
}

// ---- audio-ports-activation ---------------------------------------------------------------------

static AUDIO_PORTS_ACTIVATION: clap_plugin_audio_ports_activation =
    clap_plugin_audio_ports_activation {
        can_activate_while_processing: Some(can_activate_while_processing),
        set_active: Some(set_active),
    };

unsafe extern "C" fn can_activate_while_processing(_: *const clap_plugin) -> bool {
    faulty(fault::CAN_ACTIVATE_WHILE_PROCESSING)
}

/// Records the call; only port 0 exists.
unsafe extern "C" fn set_active(
    plugin: *const clap_plugin,
    is_input: bool,
    port_index: u32,
    is_active: bool,
    sample_size: u32,
) -> bool {
    unsafe { clear_in_audio_call(plugin) };
    let mut r = rec(kind::SET_ACTIVE, unsafe { instance(plugin) }.serial);
    r.i[0] = i64::from(is_input);
    r.i[1] = i64::from(port_index);
    r.i[2] = i64::from(is_active);
    r.i[3] = i64::from(sample_size);
    record(r);
    port_index == 0
}

// ---- configurable-audio-ports -------------------------------------------------------------------

static CONFIGURABLE: clap_plugin_configurable_audio_ports = clap_plugin_configurable_audio_ports {
    can_apply_configuration: Some(can_apply_configuration),
    apply_configuration: Some(apply_configuration),
};

/// The plugin takes requests of at most two channels, and records each one it was given.
unsafe fn configuration(
    plugin: *const clap_plugin,
    requests: *const clap_audio_port_configuration_request,
    count: u32,
    applying: bool,
) -> bool {
    unsafe {
        let serial = instance(plugin).serial;
        let mut all_fit = true;
        for k in 0..count as usize {
            let q = &*requests.add(k);
            let mut r = rec(kind::CONFIG_REQUEST, serial);
            r.i[0] = i64::from(q.is_input);
            r.i[1] = i64::from(q.port_index);
            r.i[2] = i64::from(q.channel_count);
            let port_type = if q.port_type.is_null() {
                None
            } else {
                Some(CStr::from_ptr(q.port_type))
            };
            r.i[3] = port_type.map_or(0, |t| pack(t.to_bytes()));
            r.i[4] = match port_type {
                Some(t) if t == CLAP_PORT_SURROUND => {
                    let map = std::slice::from_raw_parts(
                        q.port_details.cast::<u8>(),
                        q.channel_count as usize,
                    );
                    pack(map)
                }
                Some(t) if t == CLAP_PORT_AMBISONIC => {
                    let c = &*q.port_details.cast::<clap_ambisonic_config>();
                    i64::from(c.ordering) << 32 | i64::from(c.normalization)
                }
                _ => 0,
            };
            r.i[5] = i64::from(applying);
            record(r);
            all_fit &= q.channel_count <= 2 || port_type == Some(CLAP_PORT_AMBISONIC);
        }
        all_fit
    }
}

unsafe extern "C" fn can_apply_configuration(
    plugin: *const clap_plugin,
    requests: *const clap_audio_port_configuration_request,
    count: u32,
) -> bool {
    unsafe { configuration(plugin, requests, count, false) }
}

unsafe extern "C" fn apply_configuration(
    plugin: *const clap_plugin,
    requests: *const clap_audio_port_configuration_request,
    count: u32,
) -> bool {
    unsafe { configuration(plugin, requests, count, true) }
}

// ---- note-ports ---------------------------------------------------------------------------------

static NOTE_PORTS: clap_plugin_note_ports = clap_plugin_note_ports {
    count: Some(note_ports_count),
    get: Some(note_ports_get),
};

/// One note input (id 5, "notes in") and one note output (id 6, "notes out"), each speaking CLAP and MIDI and
/// preferring CLAP.
unsafe extern "C" fn note_ports_count(_: *const clap_plugin, _: bool) -> u32 {
    crate::counted(1)
}

unsafe extern "C" fn note_ports_get(
    _: *const clap_plugin,
    index: u32,
    is_input: bool,
    info: *mut clap_note_port_info,
) -> bool {
    if index != 0 {
        return false;
    }
    let info = unsafe { &mut *info };
    info.id = if is_input { 5 } else { 6 };
    info.supported_dialects = CLAP_NOTE_DIALECT_CLAP | CLAP_NOTE_DIALECT_MIDI;
    info.preferred_dialect = if faulty(fault::BAD_PREFERRED_DIALECT) {
        CLAP_NOTE_DIALECT_CLAP | CLAP_NOTE_DIALECT_MIDI
    } else {
        CLAP_NOTE_DIALECT_CLAP
    };
    info.name = [0; 256];
    let name: &[u8] = if is_input { b"notes in" } else { b"notes out" };
    for (slot, b) in info.name.iter_mut().zip(name) {
        *slot = *b as c_char;
    }
    true
}

// ---- surround -----------------------------------------------------------------------------------

static SURROUND: clap_plugin_surround = clap_plugin_surround {
    is_channel_mask_supported: Some(is_channel_mask_supported),
    get_channel_map: Some(get_channel_map),
};

/// Only front left and front right.
unsafe extern "C" fn is_channel_mask_supported(_: *const clap_plugin, mask: u64) -> bool {
    mask == (1 << CLAP_SURROUND_FL) | (1 << CLAP_SURROUND_FR)
}

/// What the compat id answers under [`fault::COMPAT_DIFFERS`]: no mask is supported.
static SURROUND_ALT: clap_plugin_surround = clap_plugin_surround {
    is_channel_mask_supported: Some(no_mask_supported),
    get_channel_map: Some(get_channel_map),
};

unsafe extern "C" fn no_mask_supported(_: *const clap_plugin, _: u64) -> bool {
    false
}

/// Records the call and stores FL, FR (as many as fit); the plugin's one stereo port is port 0.
unsafe extern "C" fn get_channel_map(
    plugin: *const clap_plugin,
    is_input: bool,
    port_index: u32,
    map: *mut u8,
    capacity: u32,
) -> u32 {
    unsafe {
        let me = instance(plugin);
        let mut r = rec(kind::SURROUND_MAP, me.serial);
        r.i[0] = i64::from(is_input);
        r.i[1] = i64::from(port_index);
        r.i[2] = i64::from(capacity);
        record(r);
        if port_index != 0 || (is_input && !me.is_effect) {
            return 0;
        }
        for (k, id) in [CLAP_SURROUND_FL, CLAP_SURROUND_FR].into_iter().enumerate() {
            if (k as u32) < capacity {
                map.add(k).write(id as u8);
            }
        }
        if faulty(fault::SURROUND_OVERCOUNT) {
            capacity + 1
        } else if faulty(fault::SURROUND_SHORT) {
            1
        } else {
            2
        }
    }
}

// ---- ambisonic ----------------------------------------------------------------------------------

static AMBISONIC: clap_plugin_ambisonic = clap_plugin_ambisonic {
    is_config_supported: Some(is_config_supported),
    get_config: Some(get_config),
};

/// ACN ordering with SN3D scaling (ordering 1, normalization 1) is the only supported config.
unsafe extern "C" fn is_config_supported(
    _: *const clap_plugin,
    config: *const clap_ambisonic_config,
) -> bool {
    let c = unsafe { &*config };
    c.ordering == 1 && c.normalization == 1
}

unsafe extern "C" fn get_config(
    _: *const clap_plugin,
    _: bool,
    port_index: u32,
    config: *mut clap_ambisonic_config,
) -> bool {
    if port_index != 0 {
        return false;
    }
    let c = unsafe { &mut *config };
    c.ordering = if faulty(fault::BAD_AMBISONIC_ORDERING) {
        9
    } else {
        1
    };
    c.normalization = 1;
    true
}

// ---- params -------------------------------------------------------------------------------------

static PARAMS: clap_plugin_params = clap_plugin_params {
    count: Some(params_count),
    get_info: Some(params_get_info),
    get_value: Some(params_get_value),
    value_to_text: Some(params_value_to_text),
    text_to_value: Some(params_text_to_value),
    flush: Some(params_flush),
};

/// [`mode::NULL_FLUSH`]'s params: the same, without `flush`.
static PARAMS_NO_FLUSH: clap_plugin_params = clap_plugin_params {
    flush: None,
    ..PARAMS
};

unsafe extern "C" fn params_count(_: *const clap_plugin) -> u32 {
    crate::counted(3)
}

fn set_text(out: &mut [c_char], text: &[u8]) {
    if UNTERMINATED.load(Ordering::SeqCst) {
        out.fill(b'a' as c_char);
        return;
    }
    for (slot, b) in out.iter_mut().zip(text.iter().chain(&[0])) {
        *slot = *b as c_char;
    }
}

/// Three parameters: 7 "Gain" in "Mix/Main" (0 to 1, default 0.5, automatable and modulatable, with
/// [`PLUGIN_COOKIE`]), 9 "Mode" in "Mix" (a stepped enum, 0 to 3, default 1) and 11 "Hidden" (hidden, -12
/// to 12, default 0, a cookie one word on).
unsafe extern "C" fn params_get_info(
    _: *const clap_plugin,
    index: u32,
    info: *mut clap_param_info,
) -> bool {
    let info = unsafe { &mut *info };
    info.name = [0; 256];
    info.module = [0; 1024];
    match index {
        0 => {
            info.id = 7;
            info.flags = CLAP_PARAM_IS_AUTOMATABLE | CLAP_PARAM_IS_MODULATABLE;
            info.cookie = PLUGIN_COOKIE as *mut c_void;
            set_text(&mut info.name, b"Gain");
            set_text(&mut info.module, b"Mix/Main");
            (info.min_value, info.max_value, info.default_value) = (0.0, 1.0, 0.5);
        }
        1 => {
            info.id = 9;
            info.flags = CLAP_PARAM_IS_STEPPED | CLAP_PARAM_IS_ENUM;
            info.cookie = ptr::null_mut();
            set_text(&mut info.name, b"Mode");
            set_text(&mut info.module, b"Mix");
            let default = if faulty(fault::PARAM_BAD_DEFAULT) {
                5.0
            } else {
                1.0
            };
            (info.min_value, info.max_value, info.default_value) = (0.0, 3.0, default);
        }
        2 => {
            info.id = if IDS_FAULT.load(Ordering::SeqCst) & ids_fault::DUPLICATE_PARAM != 0 {
                7
            } else {
                11
            };
            info.flags = CLAP_PARAM_IS_HIDDEN;
            info.cookie = (PLUGIN_COOKIE + 8) as *mut c_void;
            if faulty(fault::PARAM_BAD_NAME) {
                set_text(&mut info.name, b"bad\xFFname");
            } else {
                set_text(&mut info.name, b"Hidden");
            }
            set_text(&mut info.module, b"");
            let max = if faulty(fault::PARAM_INFINITE_MAX) {
                f64::INFINITY
            } else {
                12.0
            };
            (info.min_value, info.max_value, info.default_value) = (-12.0, max, 0.0);
        }
        _ => return false,
    }
    true
}

unsafe extern "C" fn params_get_value(_: *const clap_plugin, id: u32, out: *mut f64) -> bool {
    let value = match id {
        7 => 0.25,
        9 => 2.0,
        11 => -3.0,
        _ => return false,
    };
    unsafe { out.write(value) };
    true
}

/// Gain's text is the value with two decimals and " dB"; the text must fit the buffer with its NUL.
unsafe extern "C" fn params_value_to_text(
    _: *const clap_plugin,
    id: u32,
    value: f64,
    out: *mut c_char,
    capacity: u32,
) -> bool {
    if id != 7 {
        return false;
    }
    let text = format!("{value:.2} dB");
    if text.len() + 1 > capacity as usize {
        return false;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(out, capacity as usize) };
    set_text(out, text.as_bytes());
    true
}

unsafe extern "C" fn params_text_to_value(
    _: *const clap_plugin,
    id: u32,
    text: *const c_char,
    out: *mut f64,
) -> bool {
    if id != 7 {
        return false;
    }
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    match text.trim_end_matches(" dB").parse::<f64>() {
        Ok(v) => {
            unsafe { out.write(v) };
            true
        }
        Err(_) => false,
    }
}

/// Records the flush and every input event, and pushes its valid events when [`mode::PUSH_OUT`] is on.
unsafe extern "C" fn params_flush(
    plugin: *const clap_plugin,
    input: *const clap_input_events,
    out: *const clap_output_events,
) {
    unsafe {
        clear_in_audio_call(plugin);
        let me = instance(plugin);
        let input = &*input;
        let count = (input.size.unwrap())(input);
        let mut r = rec(kind::FLUSH, me.serial);
        r.i[0] = i64::from(count);
        r.i[1] = i64::from(!out.is_null());
        record(r);
        for index in 0..count {
            record_event((input.get.unwrap())(input, index), me.serial);
        }
        if MODE.load(Ordering::SeqCst) & mode::PUSH_OUT != 0
            && let Some(out) = out.as_ref()
        {
            push_events(out, false, me.serial);
        }
        if MODE.load(Ordering::SeqCst) & mode::PUSH_IN_FLUSH != 0
            && let Some(out) = out.as_ref()
        {
            let e = clap_event_param_value {
                header: header(
                    size_of::<clap_event_param_value>(),
                    0,
                    CLAP_EVENT_PARAM_VALUE,
                    0,
                ),
                param_id: 7,
                cookie: ptr::null_mut(),
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value: 0.25,
            };
            push(out, &e.header, 0, me.serial);
        }
    }
}

/// [`mode::CLEAR_IN_AUDIO_CALLS`]'s callback: a `[main-thread]` one, made from where it is called.
unsafe fn clear_in_audio_call(plugin: *const clap_plugin) {
    unsafe {
        let me = instance(plugin);
        if MODE.load(Ordering::SeqCst) & mode::CLEAR_IN_AUDIO_CALLS != 0
            && let Some(ext) = host_ext::<clap_host_params>(me.host, CLAP_EXT_PARAMS)
        {
            (ext.clear.unwrap())(me.host, 7, CLAP_PARAM_CLEAR_ALL);
        }
    }
}

// ---- track-info ---------------------------------------------------------------------------------

static TRACK_INFO: clap_plugin_track_info = clap_plugin_track_info {
    changed: Some(track_info_changed),
};

/// Records the call, then reads the new info from the host: what it reads is what `update_track_info` stored.
unsafe extern "C" fn track_info_changed(plugin: *const clap_plugin) {
    unsafe {
        let me = instance(plugin);
        record(rec(kind::TRACK_INFO_CHANGED, me.serial));
        read_track_info(me.host, me.serial);
    }
}

/// A channel's address, width, first and last sample.
unsafe fn ends(buffer: &clap_audio_buffer, channel: usize, frames: usize) -> (i64, bool, f64, f64) {
    unsafe {
        if frames == 0 {
            return (0, false, 0.0, 0.0);
        }
        if buffer.data32.is_null() {
            let p = *buffer.data64.add(channel);
            (p as i64, true, *p, *p.add(frames - 1))
        } else {
            let p = *buffer.data32.add(channel);
            (
                p as i64,
                false,
                f64::from(*p),
                f64::from(*p.add(frames - 1)),
            )
        }
    }
}

fn header_record(h: &clap_event_header, serial: u32) -> Record {
    let mut r = rec(kind::EVENT, serial);
    r.i[0] = i64::from(h.type_);
    r.i[1] = i64::from(h.time);
    r.i[2] = i64::from(h.flags);
    r.i[3] = i64::from(h.space_id);
    r.i[4] = i64::from(h.size);
    r
}

fn pack(bytes: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    for (w, b) in word.iter_mut().zip(bytes) {
        *w = *b;
    }
    i64::from_le_bytes(word)
}

unsafe fn record_event(h: *const clap_event_header, serial: u32) {
    unsafe {
        if drafts::record_event(h, serial) {
            return;
        }
        let mut r = header_record(&*h, serial);
        if (*h).space_id == CLAP_CORE_EVENT_SPACE_ID {
            match (*h).type_ {
                0..=3 => {
                    let e = &*h.cast::<clap_event_note>();
                    r.i[slot::ID] = i64::from(e.note_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.f[0] = e.velocity;
                }
                CLAP_EVENT_NOTE_EXPRESSION => {
                    let e = &*h.cast::<clap_event_note_expression>();
                    r.i[slot::ID] = i64::from(e.note_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.i[slot::EXTRA] = i64::from(e.expression_id);
                    r.f[0] = e.value;
                }
                CLAP_EVENT_PARAM_VALUE => {
                    let e = &*h.cast::<clap_event_param_value>();
                    r.i[slot::ID] = i64::from(e.param_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.i[slot::EXTRA] = e.cookie as i64;
                    r.f[0] = e.value;
                }
                CLAP_EVENT_PARAM_MOD => {
                    let e = &*h.cast::<clap_event_param_mod>();
                    r.i[slot::ID] = i64::from(e.param_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.i[slot::EXTRA] = e.cookie as i64;
                    r.f[0] = e.amount;
                }
                CLAP_EVENT_PARAM_GESTURE_BEGIN | CLAP_EVENT_PARAM_GESTURE_END => {
                    r.i[slot::ID] = i64::from((*h.cast::<clap_event_param_gesture>()).param_id);
                }
                CLAP_EVENT_TRANSPORT => {
                    let e = &*h.cast::<clap_event_transport>();
                    r.i[5] = i64::from(e.flags);
                    r.i[6] = e.song_pos_beats;
                    r.i[7] = i64::from(e.bar_number);
                    r.i[8] = i64::from(e.tsig_num) << 16 | i64::from(e.tsig_denom);
                    r.f[0] = e.tempo;
                }
                CLAP_EVENT_MIDI => {
                    let e = &*h.cast::<clap_event_midi>();
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[7] = pack(&e.data);
                }
                CLAP_EVENT_MIDI_SYSEX => {
                    let e = &*h.cast::<clap_event_midi_sysex>();
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[5] = i64::from(e.size);
                    let bytes = std::slice::from_raw_parts(e.buffer, e.size as usize);
                    r.i[7] = pack(bytes);
                    r.i[8] = e.buffer as i64;
                }
                CLAP_EVENT_MIDI2 => {
                    let e = &*h.cast::<clap_event_midi2>();
                    r.i[slot::PORT] = i64::from(e.port_index);
                    for (place, word) in r.i[5..9].iter_mut().zip(e.data) {
                        *place = i64::from(word);
                    }
                }
                _ => {}
            }
        } else {
            // Another space: the payload after the header, its first eight bytes.
            let size = (*h).size as usize;
            let payload =
                std::slice::from_raw_parts(h.cast::<u8>().add(16), size.saturating_sub(16));
            r.i[5] = payload.len() as i64;
            r.i[7] = pack(payload);
        }
        record(r);
    }
}

fn header(size: usize, time: u32, type_: u16, space_id: u16) -> clap_event_header {
    clap_event_header {
        size: size as u32,
        time,
        space_id,
        type_,
        flags: 0,
    }
}

unsafe fn push(
    out: &clap_output_events,
    event: *const clap_event_header,
    ordinal: i64,
    serial: u32,
) {
    let ok = unsafe { (out.try_push.unwrap())(out, event) };
    let mut r = rec(kind::PUSH_RESULT, serial);
    r.i[0] = i64::from(ok);
    r.i[1] = ordinal;
    record(r);
}

/// The events `PUSH_MALFORMED` pushes, by their ordinal in `PUSH_RESULT`: the header's `size` below 16 (0),
/// a core note-on with only a header (1), one a byte short of its struct (2), a SysEx with a null buffer and
/// a size (3), then a valid note at time 1 (4), an event of an unknown space (5), a core event of an unknown
/// type (6), a valid note at time 3 carrying flag bits events.h does not define (7) and a SysEx of size 0
/// with a null buffer (8).
unsafe fn push_malformed(out: &clap_output_events, serial: u32) {
    // An event in a heap block of exactly `size` bytes, so a host that reads past `size` reads past the
    // allocation.
    unsafe fn exact(head: clap_event_header, size: usize, body: &[u8]) -> Box<[u8]> {
        let mut bytes = vec![0u8; size].into_boxed_slice();
        let head_bytes = unsafe {
            std::slice::from_raw_parts(
                (&raw const head).cast::<u8>(),
                size_of::<clap_event_header>(),
            )
        };
        let n = size.min(head_bytes.len());
        bytes[..n].copy_from_slice(&head_bytes[..n]);
        let room = size.saturating_sub(head_bytes.len()).min(body.len());
        bytes[head_bytes.len()..head_bytes.len() + room].copy_from_slice(&body[..room]);
        bytes
    }
    unsafe {
        let head = size_of::<clap_event_header>();
        let note = size_of::<clap_event_note>();
        let note_head = |size: usize, time, flags| {
            let mut h = header(size, time, CLAP_EVENT_NOTE_ON, 0);
            h.flags = flags;
            h
        };
        let valid_note = clap_event_note {
            header: header(note, 1, CLAP_EVENT_NOTE_ON, 0),
            note_id: 1,
            port_index: 0,
            channel: 0,
            key: 60,
            velocity: 0.5,
        };
        let body =
            std::slice::from_raw_parts((&raw const valid_note).cast::<u8>().add(head), note - head);
        let events = [
            // The header's own size field is below the header: the 16 bytes exist, the size says 8.
            exact(note_head(8, 1, 0), head, &[]),
            exact(note_head(head, 1, 0), head, &[]),
            exact(note_head(note - 1, 1, 0), note - 1, body),
        ];
        for (ordinal, event) in events.iter().enumerate() {
            push(out, event.as_ptr().cast(), ordinal as i64, serial);
        }
        let e = clap_event_midi_sysex {
            header: header(
                size_of::<clap_event_midi_sysex>(),
                1,
                CLAP_EVENT_MIDI_SYSEX,
                0,
            ),
            port_index: 0,
            buffer: ptr::null(),
            size: 4,
        };
        push(out, &e.header, 3, serial);
        push(out, &valid_note.header, 4, serial);
        // Unknown space, then an unknown type of the core space: each a header and four payload bytes.
        let unknown = exact(header(head + 4, 2, 5, 0x7777), head + 4, &[1, 2, 3, 4]);
        push(out, unknown.as_ptr().cast(), 5, serial);
        let unknown = exact(header(head, 2, 999, 0), head, &[]);
        push(out, unknown.as_ptr().cast(), 6, serial);
        let mut flagged = valid_note;
        flagged.header.time = 3;
        flagged.header.flags = 0x8000_0003;
        push(out, &flagged.header, 7, serial);
        let e = clap_event_midi_sysex {
            header: header(
                size_of::<clap_event_midi_sysex>(),
                3,
                CLAP_EVENT_MIDI_SYSEX,
                0,
            ),
            port_index: 0,
            buffer: ptr::null(),
            size: 0,
        };
        push(out, &e.header, 8, serial);
    }
}

unsafe fn push_note_ends(out: &clap_output_events, serial: u32) {
    unsafe {
        let note = |time, type_| clap_event_note {
            header: header(size_of::<clap_event_note>(), time, type_, 0),
            note_id: 1,
            port_index: 0,
            channel: 0,
            key: 60,
            velocity: 0.5,
        };
        for (index, (time, type_)) in [
            (40, CLAP_EVENT_NOTE_END),
            (5, CLAP_EVENT_NOTE_ON),
            (2, CLAP_EVENT_NOTE_END),
            (1000, CLAP_EVENT_NOTE_END),
            (7, CLAP_EVENT_NOTE_ON),
        ]
        .into_iter()
        .enumerate()
        {
            push(out, &note(time, type_).header, index as i64, serial);
        }
        // A note on with a wildcard channel is invalid (events.h) and refused.
        let mut wild = note(8, CLAP_EVENT_NOTE_ON);
        wild.channel = -1;
        push(out, &wild.header, 5, serial);
    }
}

unsafe fn push_events(out: &clap_output_events, bad: bool, serial: u32) {
    unsafe {
        if bad {
            // A velocity above 1 (refused), a note at time 5, then one at time 3 (before the last: refused).
            let note = |time, velocity| clap_event_note {
                header: header(size_of::<clap_event_note>(), time, CLAP_EVENT_NOTE_ON, 0),
                note_id: 1,
                port_index: 0,
                channel: 0,
                key: 60,
                velocity,
            };
            let e = note(0, 2.0);
            push(out, &e.header, 0, serial);
            let e = note(5, 0.5);
            push(out, &e.header, 1, serial);
            let e = note(3, 0.5);
            push(out, &e.header, 2, serial);
            // A port index above `i16::MAX` is no note port index: a MIDI, a SysEx and a MIDI 2 event on
            // port 40000 (refused).
            let e = clap_event_midi {
                header: header(size_of::<clap_event_midi>(), 6, CLAP_EVENT_MIDI, 0),
                port_index: 40000,
                data: [0x90, 60, 100],
            };
            push(out, &e.header, 3, serial);
            let sysex = [0xF0u8, 0x7D, 0x01, 0xF7];
            let e = clap_event_midi_sysex {
                header: header(
                    size_of::<clap_event_midi_sysex>(),
                    6,
                    CLAP_EVENT_MIDI_SYSEX,
                    0,
                ),
                port_index: 40000,
                buffer: sysex.as_ptr(),
                size: sysex.len() as u32,
            };
            push(out, &e.header, 4, serial);
            let e = clap_event_midi2 {
                header: header(size_of::<clap_event_midi2>(), 6, CLAP_EVENT_MIDI2, 0),
                port_index: 40000,
                data: [0x4090_3C00, 0xC000_0000, 0, 0],
            };
            push(out, &e.header, 5, serial);
            return;
        }
        let e = clap_event_param_value {
            header: header(
                size_of::<clap_event_param_value>(),
                1,
                CLAP_EVENT_PARAM_VALUE,
                0,
            ),
            param_id: 7,
            cookie: PLUGIN_COOKIE as *mut c_void,
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value: 0.5,
        };
        push(out, &e.header, 0, serial);
        let e = clap_event_midi {
            header: header(size_of::<clap_event_midi>(), 2, CLAP_EVENT_MIDI, 0),
            port_index: 0,
            data: [0x90, 60, 100],
        };
        push(out, &e.header, 1, serial);
        let sysex = [0xF0u8, 0x7D, 0x01, 0xF7];
        let e = clap_event_midi_sysex {
            header: header(
                size_of::<clap_event_midi_sysex>(),
                3,
                CLAP_EVENT_MIDI_SYSEX,
                0,
            ),
            port_index: 1,
            buffer: sysex.as_ptr(),
            size: sysex.len() as u32,
        };
        push(out, &e.header, 2, serial);
        let e = clap_event_midi2 {
            header: header(size_of::<clap_event_midi2>(), 4, CLAP_EVENT_MIDI2, 0),
            port_index: 2,
            data: [0x4090_3C00, 0xC000_0000, 0, 0],
        };
        push(out, &e.header, 3, serial);
        // A raw event of space 7, type 99, whose payload is four bytes after the header.
        #[repr(C)]
        struct Raw {
            header: clap_event_header,
            payload: [u8; 4],
        }
        let e = Raw {
            header: header(size_of::<Raw>(), 5, 99, 7),
            payload: [1, 2, 3, 4],
        };
        push(out, &e.header, 4, serial);
    }
}

static IN_PROCESS: AtomicU32 = AtomicU32::new(0);

/// How many `process` calls are inside the plugin: `stop_processing` and `deactivate` record it in `i[1]`,
/// and a host that waits for the block in flight makes it 0.
unsafe extern "C" fn plugin_process(
    plugin: *const clap_plugin,
    process: *const clap_process,
) -> clap_process_status {
    struct InFlight;
    impl Drop for InFlight {
        fn drop(&mut self) {
            IN_PROCESS.fetch_sub(1, Ordering::SeqCst);
        }
    }
    IN_PROCESS.fetch_add(1, Ordering::SeqCst);
    let _in_flight = InFlight;
    unsafe { process_body(plugin, process) }
}

unsafe fn process_body(
    plugin: *const clap_plugin,
    process: *const clap_process,
) -> clap_process_status {
    unsafe {
        let me = instance(plugin);
        let p = &*process;
        let host = &*me.host;
        let tc = (host.get_extension.unwrap())(me.host, CLAP_EXT_THREAD_CHECK.as_ptr())
            as *const clap_host_thread_check;
        let (is_audio, is_main) = tc.as_ref().map_or((-1, -1), |t| {
            (
                i64::from((t.is_audio_thread.unwrap())(me.host)),
                i64::from((t.is_main_thread.unwrap())(me.host)),
            )
        });
        let events = &*p.in_events;
        let count = (events.size.unwrap())(events);
        let mut r = rec(kind::PROCESS, me.serial);
        r.i[0] = i64::from(p.frames_count);
        r.i[1] = p.steady_time;
        r.i[2] = i64::from(p.audio_inputs_count);
        r.i[3] = i64::from(p.audio_outputs_count);
        r.i[4] = i64::from(!p.transport.is_null());
        r.i[5] = is_audio;
        r.i[6] = is_main;
        r.i[7] = i64::from(count);
        r.i[8] = i64::from(!p.out_events.is_null());
        record(r);
        let mode = MODE.load(Ordering::SeqCst);
        if mode & mode::BLOCK != 0 {
            let mut gate = GATE.lock().unwrap();
            gate.0 = true;
            GATE_CHANGED.notify_all();
            let _gate = wait_gate(gate, "the test to release the gate", |g| g.1);
        }
        if let Some(t) = p.transport.as_ref() {
            let mut r = rec(kind::TRANSPORT, me.serial);
            r.i[0] = i64::from(t.flags);
            r.i[1] = t.song_pos_beats;
            r.i[2] = t.song_pos_seconds;
            r.i[3] = t.loop_start_beats;
            r.i[4] = t.bar_start;
            r.i[5] = i64::from(t.bar_number);
            r.i[6] = i64::from(t.tsig_num) << 16 | i64::from(t.tsig_denom);
            r.f[0] = t.tempo;
            record(r);
        }
        let frames = p.frames_count as usize;
        for (is_input, buffers, n) in [
            (1, p.audio_inputs, p.audio_inputs_count),
            (0, p.audio_outputs.cast_const(), p.audio_outputs_count),
        ] {
            for port in 0..n as usize {
                let b = &*buffers.add(port);
                let mut r = rec(kind::BUFFER, me.serial);
                r.i[0] = is_input;
                r.i[1] = port as i64;
                r.i[2] = i64::from(b.channel_count);
                r.i[3] = i64::from(b.latency);
                r.i[4] = b.constant_mask as i64;
                r.i[5] = b.data32 as i64;
                r.i[6] = b.data64 as i64;
                record(r);
                for channel in 0..b.channel_count as usize {
                    let (address, is64, first, last) = ends(b, channel, frames);
                    let mut r = rec(kind::CHANNEL, me.serial);
                    r.i[0] = is_input;
                    r.i[1] = port as i64;
                    r.i[2] = channel as i64;
                    r.i[3] = address;
                    r.i[4] = i64::from(is64);
                    r.f = [first, last];
                    record(r);
                }
            }
        }
        for index in 0..count {
            record_event((events.get.unwrap())(events, index), me.serial);
        }
        // The audio: the instrument writes 0.25 * (channel + 1); the effect doubles its input.
        if p.audio_outputs_count > 0 {
            let out = &mut *p.audio_outputs;
            for channel in 0..out.channel_count as usize {
                for frame in 0..frames {
                    let value = if me.is_effect && p.audio_inputs_count > 0 {
                        let input = &*p.audio_inputs;
                        let sample = if input.data32.is_null() {
                            *(*input.data64.add(channel)).add(frame)
                        } else {
                            f64::from(*(*input.data32.add(channel)).add(frame))
                        };
                        sample * 2.0
                    } else {
                        0.25 * (channel + 1) as f64
                    };
                    if out.data32.is_null() {
                        *(*out.data64.add(channel)).add(frame) = value;
                    } else {
                        *(*out.data32.add(channel)).add(frame) = value as f32;
                    }
                }
            }
            // The instrument's channels are constant, and says so.
            if me.is_effect {
                out.constant_mask = 0;
            } else if mode & mode::MASK_ONCE == 0 || !MASK_USED.swap(true, Ordering::SeqCst) {
                out.constant_mask = 0b11;
            }
        }
        if mode & mode::CALLBACK_IN_PROCESS != 0 {
            (host.request_callback.unwrap())(me.host);
        }
        if mode & mode::TRACK_INFO_IN_PROCESS != 0 {
            let ext = host_ext::<clap_host_track_info>(me.host, CLAP_EXT_TRACK_INFO);
            let mut info = clap_track_info {
                flags: 0,
                name: [0; 256],
                color: clap_sys::color::CLAP_COLOR_TRANSPARENT,
                audio_channel_count: 0,
                audio_port_type: ptr::null(),
            };
            let mut r = rec(kind::HOST_ANSWER, me.serial);
            r.i[0] = i64::from(op::TRACK_INFO_GET);
            r.i[1] = ext.map_or(-1, |e| i64::from((e.get.unwrap())(me.host, &raw mut info)));
            record(r);
        }
        if mode & mode::TAIL_CHANGED_IN_PROCESS != 0
            && let Some(ext) = host_ext::<clap_sys::ext::tail::clap_host_tail>(
                me.host,
                clap_sys::ext::tail::CLAP_EXT_TAIL,
            )
        {
            (ext.changed.unwrap())(me.host);
        }
        if mode & mode::CLEAR_IN_PROCESS != 0
            && let Some(ext) = host_ext::<clap_host_params>(me.host, CLAP_EXT_PARAMS)
        {
            (ext.clear.unwrap())(me.host, 7, CLAP_PARAM_CLEAR_ALL);
        }
        if mode & mode::EXEC_IN_PROCESS != 0 {
            ui::exec_in_process(me.host, me.serial);
        }
        if mode & mode::LOG_IN_PROCESS != 0 {
            let ext = (host.get_extension.unwrap())(me.host, CLAP_EXT_LOG.as_ptr())
                as *const clap_host_log;
            if let Some(log) = ext.as_ref() {
                log_to_host(log, me.host, LOG_SEVERITY.load(Ordering::SeqCst) as i32);
            }
        }
        if let Some(out) = p.out_events.as_ref() {
            if mode & mode::PUSH_OUT != 0 {
                push_events(out, false, me.serial);
            }
            if mode & mode::PUSH_BAD != 0 {
                push_events(out, true, me.serial);
            }
            if mode & mode::PUSH_NOTE_ENDS != 0 {
                push_note_ends(out, me.serial);
            }
            if mode & mode::PUSH_MALFORMED != 0 {
                push_malformed(out, me.serial);
            }
        }
        drafts::in_process(me.host, me.serial, p.out_events);
        record(rec(kind::PROCESS_DONE, me.serial));
        STATUS.load(Ordering::SeqCst)
    }
}

//! The metadata receiver the binding gives a provider for one `get_metadata` call.

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};
use std::str::Utf8Error;
use std::thread::{self, ThreadId};

use clap_sys::factory::preset_discovery::clap_preset_discovery_metadata_receiver;
use clap_sys::timestamp::clap_timestamp;
use clap_sys::universal_plugin_id::clap_universal_plugin_id;
use tutti_rt_panic::{Fuse, Fused};

use super::{PresetFlags, text};
use crate::stream::PanicMessage;
use crate::timestamp::Timestamp;
use crate::universal_plugin_id::UniversalPluginId;

/// The caller's side of `clap_preset_discovery_metadata_receiver`: one method per CLAP function.
///
/// A provider calls [`begin_preset`](Self::begin_preset) for every preset of a file, and the other methods
/// (`add_plugin_id` to `add_extra_info`) after it, for that preset. [`on_error`](Self::on_error) may come at
/// any time. The binding passes on what the provider sent in the order it sent it, with these rules from
/// preset-discovery.h:
///
/// - `begin_preset` returning `false` means "the provider must stop calling back into the receiver": the
///   binding passes on nothing more of this call, whatever the provider does (a later `begin_preset` is
///   answered `false` without reaching the receiver).
/// - A call that is not `on_error` and comes before the first `begin_preset` is dropped, as is a call from
///   another thread.
/// - A string that is not UTF-8 (or a mandatory one that is null) is never repaired: the call that carried
///   it is dropped, a `begin_preset` that carried it answers `false`, and
///   [`Provider::metadata`](super::Provider::metadata) ends with an error.
///
/// Every method but `on_error` and `begin_preset` does nothing by default.
///
/// # Examples
///
/// ```
/// use tutti_clap::factory::preset_discovery::MetadataReceiver;
///
/// #[derive(Default)]
/// struct Names(Vec<String>);
///
/// impl MetadataReceiver for Names {
///     fn on_error(&mut self, _os_error: i32, _message: &str) {}
///     fn begin_preset(&mut self, name: Option<&str>, _load_key: Option<&str>) -> bool {
///         self.0.extend(name.map(str::to_owned));
///         true
///     }
/// }
/// ```
pub trait MetadataReceiver {
    /// The provider could not read the file. `os_error` is the operating system's error, `0` when none applies.
    fn on_error(&mut self, os_error: i32, message: &str);

    /// A preset of the file starts. `name` and `load_key` are optional, and mandatory when the file is a
    /// preset container; `load_key` is what the plugin's preset-load extension takes to load the preset.
    ///
    /// Returns `false` to stop the provider (see the trait's rules).
    fn begin_preset(&mut self, name: Option<&str>, load_key: Option<&str>) -> bool;

    /// A plugin this preset can be used with.
    fn add_plugin_id(&mut self, id: &UniversalPluginId) {
        let _ = id;
    }

    /// The sound pack the preset belongs to.
    fn set_soundpack_id(&mut self, id: &str) {
        let _ = id;
    }

    /// The preset's flags. When unset they are the location's.
    fn set_flags(&mut self, flags: PresetFlags) {
        let _ = flags;
    }

    /// A creator of the preset.
    fn add_creator(&mut self, creator: &str) {
        let _ = creator;
    }

    /// A description of the preset.
    fn set_description(&mut self, description: &str) {
        let _ = description;
    }

    /// When the preset was created and last modified, [`Timestamp::UNKNOWN`] when not known. When it is
    /// never called the indexer may look at the file's times.
    fn set_timestamps(&mut self, creation: Timestamp, modification: Timestamp) {
        let _ = (creation, modification);
    }

    /// A feature of the preset: an arbitrary string (the strings of [`plugin_features`](crate::plugin_features)
    /// are meant to be understood).
    fn add_feature(&mut self, feature: &str) {
        let _ = feature;
    }

    /// Extra information, as a key and a value.
    fn add_extra_info(&mut self, key: &str, value: &str) {
        let _ = (key, value);
    }
}

/// What one `get_metadata` call keeps: the receiver, and what went wrong on the way. The C receiver's
/// `receiver_data` is its address, valid for the call only.
pub(crate) struct Call<'a> {
    receiver: RefCell<&'a mut (dyn MetadataReceiver + 'a)>,
    fuse: Fuse,
    thread: ThreadId,
    begun: Cell<bool>,
    stopped: Cell<bool>,
    bad_text: RefCell<Option<Utf8Error>>,
    panic: RefCell<Option<PanicMessage>>,
}

/// How a `get_metadata` call went, beside what the provider answered.
pub(crate) struct Outcome {
    /// The receiver answered `false` to `begin_preset`.
    pub(crate) stopped: bool,
    /// The first string that was not UTF-8.
    pub(crate) bad_text: Option<Utf8Error>,
    /// What the receiver's panic said.
    pub(crate) panic: Option<PanicMessage>,
}

impl<'a> Call<'a> {
    pub(crate) fn new(receiver: &'a mut (dyn MetadataReceiver + 'a)) -> Self {
        Self {
            receiver: RefCell::new(receiver),
            fuse: Fuse::new(),
            thread: thread::current().id(),
            begun: Cell::new(false),
            stopped: Cell::new(false),
            bad_text: RefCell::new(None),
            panic: RefCell::new(None),
        }
    }

    /// The C receiver for this call. It borrows `self`: the provider uses it only inside the call.
    pub(crate) fn c_receiver(&self) -> clap_preset_discovery_metadata_receiver {
        clap_preset_discovery_metadata_receiver {
            receiver_data: std::ptr::from_ref(self).cast_mut().cast::<c_void>(),
            on_error: Some(on_error),
            begin_preset: Some(begin_preset),
            add_plugin_id: Some(add_plugin_id),
            set_soundpack_id: Some(set_soundpack_id),
            set_flags: Some(set_flags),
            add_creator: Some(add_creator),
            set_description: Some(set_description),
            set_timestamps: Some(set_timestamps),
            add_feature: Some(add_feature),
            add_extra_info: Some(add_extra_info),
        }
    }

    pub(crate) fn finish(self) -> Outcome {
        Outcome {
            stopped: self.stopped.get(),
            bad_text: self.bad_text.into_inner(),
            panic: self.panic.into_inner(),
        }
    }

    /// Whether the provider called from a thread other than the one that made the call.
    fn foreign(&self) -> bool {
        thread::current().id() != self.thread
    }

    /// Runs `body` on the receiver under the panic guard, unless the call is stopped, from another thread,
    /// or (for `in_preset`) before the first preset. A panic stops the call and is kept for its error.
    fn run<R>(
        &self,
        refusal: R,
        in_preset: bool,
        body: impl FnOnce(&mut dyn MetadataReceiver) -> R,
    ) -> R {
        if self.foreign() || self.stopped.get() || (in_preset && !self.begun.get()) {
            return refusal;
        }
        let Ok(mut receiver) = self.receiver.try_borrow_mut() else {
            return refusal;
        };
        match self.fuse.run(|| body(&mut **receiver)) {
            Fused::Ran(r) => r,
            Fused::Panicked(payload) | Fused::AlsoPanicked(payload) => {
                self.stopped.set(true);
                self.panic
                    .borrow_mut()
                    .get_or_insert(PanicMessage(payload.message().to_owned()));
                refusal
            }
            Fused::Skipped => refusal,
        }
    }

    /// A string argument that may be null: `None` when it is not UTF-8 (kept for the error), else the text.
    ///
    /// # Safety
    ///
    /// `p` is null or NUL-terminated.
    unsafe fn try_arg<'t>(&self, p: *const c_char) -> Option<Option<&'t str>> {
        // SAFETY: the caller's contract.
        match unsafe { text(p) } {
            Ok(t) => Some(t),
            Err(e) => {
                self.bad_text.borrow_mut().get_or_insert(e);
                None
            }
        }
    }

    /// A string argument: `None` when it is null or not UTF-8 (the latter is kept for the error).
    ///
    /// # Safety
    ///
    /// `p` is null or NUL-terminated.
    unsafe fn arg<'t>(&self, p: *const c_char) -> Option<&'t str> {
        // SAFETY: the caller's contract.
        match unsafe { text(p) } {
            Ok(t) => t,
            Err(e) => {
                self.bad_text.borrow_mut().get_or_insert(e);
                None
            }
        }
    }
}

/// # Safety
///
/// `receiver` is null or the C receiver of a live [`Call`].
unsafe fn call<'a>(
    receiver: *const clap_preset_discovery_metadata_receiver,
) -> Option<&'a Call<'a>> {
    // SAFETY: by the contract, `receiver_data` is the address of the `Call` the receiver was made from.
    let data = unsafe { receiver.as_ref() }?.receiver_data;
    // SAFETY: as above; the `Call`'s lifetime parameter is not used after the cast.
    unsafe { data.cast::<Call<'a>>().cast_const().as_ref() }
}

unsafe extern "C" fn on_error(
    receiver: *const clap_preset_discovery_metadata_receiver,
    os_error: i32,
    message: *const c_char,
) {
    // SAFETY: the provider calls the receiver it was given, inside the call that gave it.
    let Some(call) = (unsafe { call(receiver) }) else {
        return;
    };
    call.run((), false, |rx| {
        // SAFETY: `message` is null or NUL-terminated.
        if let Some(message) = unsafe { call.arg(message) } {
            rx.on_error(os_error, message);
        }
    });
}

unsafe extern "C" fn begin_preset(
    receiver: *const clap_preset_discovery_metadata_receiver,
    name: *const c_char,
    load_key: *const c_char,
) -> bool {
    // SAFETY: as in `on_error`.
    let Some(call) = (unsafe { call(receiver) }) else {
        return false;
    };
    if call.foreign() {
        return false;
    }
    let kept_going = call.run(false, false, |rx| {
        // SAFETY: both are null or NUL-terminated. A name or key that is not UTF-8 stops the call.
        let (Some(name), Some(key)) = (unsafe { (call.try_arg(name), call.try_arg(load_key)) })
        else {
            return false;
        };
        rx.begin_preset(name, key)
    });
    if kept_going {
        call.begun.set(true);
    } else {
        call.stopped.set(true);
    }
    kept_going
}

unsafe extern "C" fn add_plugin_id(
    receiver: *const clap_preset_discovery_metadata_receiver,
    plugin_id: *const clap_universal_plugin_id,
) {
    // SAFETY: as in `on_error`.
    let Some(call) = (unsafe { call(receiver) }) else {
        return;
    };
    call.run((), true, |rx| {
        // SAFETY: the id is valid for the call, and its strings are null or NUL-terminated.
        let Some(raw) = (unsafe { plugin_id.as_ref() }) else {
            return;
        };
        // SAFETY: as above.
        if let (Some(abi), Some(id)) = unsafe { (call.arg(raw.abi), call.arg(raw.id)) } {
            rx.add_plugin_id(&UniversalPluginId {
                abi: abi.to_owned(),
                id: id.to_owned(),
            });
        }
    });
}

/// A call of the receiver that carries one string.
///
/// # Safety
///
/// `receiver` is as in [`call`], and `text` is null or NUL-terminated.
unsafe fn one_text(
    receiver: *const clap_preset_discovery_metadata_receiver,
    text: *const c_char,
    send: impl FnOnce(&mut dyn MetadataReceiver, &str),
) {
    // SAFETY: as in `on_error`.
    let Some(call) = (unsafe { call(receiver) }) else {
        return;
    };
    call.run((), true, |rx| {
        // SAFETY: by the contract.
        if let Some(text) = unsafe { call.arg(text) } {
            send(rx, text);
        }
    });
}

unsafe extern "C" fn set_soundpack_id(
    receiver: *const clap_preset_discovery_metadata_receiver,
    soundpack_id: *const c_char,
) {
    // SAFETY: the provider's call, as in `on_error`.
    unsafe { one_text(receiver, soundpack_id, |rx, t| rx.set_soundpack_id(t)) };
}

unsafe extern "C" fn add_creator(
    receiver: *const clap_preset_discovery_metadata_receiver,
    creator: *const c_char,
) {
    // SAFETY: the provider's call, as in `on_error`.
    unsafe { one_text(receiver, creator, |rx, t| rx.add_creator(t)) };
}

unsafe extern "C" fn set_description(
    receiver: *const clap_preset_discovery_metadata_receiver,
    description: *const c_char,
) {
    // SAFETY: the provider's call, as in `on_error`.
    unsafe { one_text(receiver, description, |rx, t| rx.set_description(t)) };
}

unsafe extern "C" fn add_feature(
    receiver: *const clap_preset_discovery_metadata_receiver,
    feature: *const c_char,
) {
    // SAFETY: the provider's call, as in `on_error`.
    unsafe { one_text(receiver, feature, |rx, t| rx.add_feature(t)) };
}

unsafe extern "C" fn set_flags(
    receiver: *const clap_preset_discovery_metadata_receiver,
    flags: u32,
) {
    // SAFETY: as in `on_error`.
    let Some(call) = (unsafe { call(receiver) }) else {
        return;
    };
    call.run((), true, |rx| {
        rx.set_flags(PresetFlags::from_bits_retain(flags))
    });
}

unsafe extern "C" fn set_timestamps(
    receiver: *const clap_preset_discovery_metadata_receiver,
    creation_time: clap_timestamp,
    modification_time: clap_timestamp,
) {
    // SAFETY: as in `on_error`.
    let Some(call) = (unsafe { call(receiver) }) else {
        return;
    };
    call.run((), true, |rx| {
        rx.set_timestamps(
            Timestamp::new(creation_time),
            Timestamp::new(modification_time),
        );
    });
}

unsafe extern "C" fn add_extra_info(
    receiver: *const clap_preset_discovery_metadata_receiver,
    key: *const c_char,
    value: *const c_char,
) {
    // SAFETY: as in `on_error`.
    let Some(call) = (unsafe { call(receiver) }) else {
        return;
    };
    call.run((), true, |rx| {
        // SAFETY: both are null or NUL-terminated.
        if let (Some(key), Some(value)) = unsafe { (call.arg(key), call.arg(value)) } {
            rx.add_extra_info(key, value);
        }
    });
}

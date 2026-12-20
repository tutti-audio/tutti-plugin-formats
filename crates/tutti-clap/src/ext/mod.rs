//! CLAP's extensions (`ext/*.h`), plugin side: one module per header, one view type per extension.
//!
//! An extension is a view `Plugin<Name><'_, C>` that [`Plugin`](crate::plugin::Plugin) and
//! [`AudioThread`](crate::plugin::AudioThread) hand out, one accessor per extension, `None` when the plugin
//! has not got it. `C` is the context the view was taken in ([`Inactive`](crate::plugin::Inactive),
//! [`Active`](crate::plugin::Active) or [`Audio`](crate::plugin::Audio)): a view's methods exist for the
//! contexts CLAP's thread annotations allow, so a call CLAP forbids in a context does not compile.
//!
//! ```compile_fail,E0599
//! # use tutti_clap::plugin::{Active, Plugin};
//! # use tutti_clap::id::Id;
//! // Selecting a port configuration is `[main-thread & !active]` (audio-ports-config.h): the view of an
//! // active plugin has no `select`.
//! fn select(plugin: &mut Plugin<Active>, id: Id) {
//!     let _ = plugin.audio_ports_config().unwrap().select(id);
//! }
//! ```
//!
//! The named iterators these views hand out are `ExactSizeIterator + FusedIterator` and not
//! `DoubleEndedIterator`: a walk is a round trip to the plugin per item, in index order.
//!
//! Every view is `!Send` and `!Sync`, whatever its context: it carries CLAP's thread annotations, which hold only
//! on the thread of the handle it was taken from (the crate docs' "Threads" section has the pinned cases).
//!
//! The same call on an inactive plugin compiles:
//!
//! ```
//! # use tutti_clap::plugin::{Inactive, Plugin};
//! # use tutti_clap::ext::audio_ports::Direction;
//! fn count(plugin: &mut Plugin<Inactive>) -> Option<usize> {
//!     plugin.audio_ports().map(|ports| ports.ports(Direction::Input).len())
//! }
//! # let _ = count;
//! ```
//!
//! # Draft extensions
//!
//! With the `unstable-drafts` cargo feature the crate also binds CLAP's draft extensions
//! (`include/clap/ext/draft`). A draft may change in any CLAP release, and so may its binding: it is outside
//! this crate's semver promise. Each draft module follows the same shapes as a stable one (a
//! `Plugin<Name><'_, C>` view, a [`HostExtensions`](crate::host::HostExtensions) flag or a
//! [`Host`](crate::host::Host) builder for the host side, an [`Error`](crate::Error) with an
//! [`Operation`](crate::error::Operation) of its own), and its page names the thread and state each call
//! needs. A draft whose host side carries a duty reaches the app as a
//! [`Notices`](crate::host::Notices) field, a [`Changed`](crate::host::Changed) or
//! [`Requests`](crate::host::Requests) flag, or a [`HostEvent`](crate::host::HostEvent) variant, and the page
//! says what the app does after it.

use std::ffi::{CStr, c_char};
use std::fmt;
use std::marker::PhantomData;

use clap_sys::plugin::clap_plugin;

use crate::plugin::PluginPtr;

pub mod ambisonic;
pub mod audio_ports;
pub mod audio_ports_activation;
pub mod audio_ports_config;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod background_activation;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod background_progress;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod background_state_context;
pub mod configurable_audio_ports;
pub mod context_menu;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod extensible_audio_ports;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod flush_events;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod gain_adjustment_metering;
pub mod gui;
pub mod latency;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod mini_curve_display;
pub mod note_name;
pub mod note_ports;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod octave_number;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod param_hovered;
pub mod param_indication;
pub mod params;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod params_origin;
#[cfg(unix)]
pub mod posix_fd_support;
pub mod preset_load;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod project_location;
pub mod remote_controls;
pub mod render;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod resource_directory;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod scratch_memory;
pub mod state;
pub mod state_context;
pub mod surround;
pub mod tail;
pub mod thread_pool;
pub mod timer_support;
pub mod track_info;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod transport_control;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod triggers;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod tuning;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod undo;
pub mod voice_info;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub mod webview;

/// The position of an index-ordered walk over `len` items of a view `V`: the shared core of the named
/// iterators (`PluginParams::iter` and its siblings).
pub(crate) struct Walk<'v, V> {
    view: &'v V,
    next: u32,
    len: u32,
}

impl<V> Clone for Walk<'_, V> {
    fn clone(&self) -> Self {
        Self {
            view: self.view,
            next: self.next,
            len: self.len,
        }
    }
}

impl<V> fmt::Debug for Walk<'_, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Walk")
            .field("next", &self.next)
            .field("len", &self.len)
            .finish()
    }
}

impl<'v, V> Walk<'v, V> {
    pub(crate) fn new(view: &'v V, len: u32) -> Self {
        Self { view, next: 0, len }
    }

    /// The view and the next index, or `None` when the walk is done.
    pub(crate) fn step(&mut self) -> Option<(&'v V, u32)> {
        if self.next >= self.len {
            return None;
        }
        let index = self.next;
        self.next += 1;
        Some((self.view, index))
    }

    pub(crate) fn hint(&self) -> (usize, Option<usize>) {
        let left = (self.len - self.next) as usize;
        (left, Some(left))
    }
}

/// A plugin's extension vtable, borrowed from the plugin handle that asked for it.
///
/// `'a` is the `&mut` borrow of the plugin: the view is the only way to call the plugin meanwhile.
///
/// A view is `!Send` and `!Sync`: its methods carry CLAP's thread annotations (`[main-thread]` or
/// `[audio-thread]`), which hold only while the view stays on the thread of the handle it came from.
pub(crate) struct View<'a, E> {
    plugin: PluginPtr,
    ext: &'a E,
    _borrow: PhantomData<&'a mut ()>,
    _thread: PhantomData<*const ()>,
}

impl<E> fmt::Debug for View<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("View")
            .field("plugin", &self.plugin.0)
            .finish_non_exhaustive()
    }
}

impl<'a, E> View<'a, E> {
    /// The extension the plugin gives for the first of `ids` it knows: the stable id, then the `_COMPAT` id
    /// where the header defines one (the ABI is the same).
    ///
    /// `E` is the vtable type those ids name.
    pub(crate) fn lookup(plugin: PluginPtr, ids: &[&CStr]) -> Option<Self> {
        let get = plugin.get().get_extension?;
        ids.iter().find_map(|id| {
            // SAFETY: the plugin's own function with its pointer and a NUL-terminated id.
            let ext = unsafe { get(plugin.0.as_ptr(), id.as_ptr()) }.cast::<E>();
            // SAFETY: a non-null pointer for an id is that extension's vtable, which the plugin keeps
            // until it is destroyed; the `&mut` borrow of the plugin handle bounds `'a`.
            let ext = unsafe { ext.as_ref() }?;
            Some(Self {
                plugin,
                ext,
                _borrow: PhantomData,
                _thread: PhantomData,
            })
        })
    }

    pub(crate) fn plugin(&self) -> *const clap_plugin {
        self.plugin.0.as_ptr()
    }

    pub(crate) fn ext(&self) -> &'a E {
        self.ext
    }

    pub(crate) fn plugin_ptr(&self) -> PluginPtr {
        self.plugin
    }
}

/// A fixed-size name field, read bounded by its size up to the first NUL; `None` when it is not UTF-8.
pub(crate) fn field(raw: &[c_char]) -> Option<String> {
    let bytes: Vec<u8> = raw
        .iter()
        .map(|&c| c as u8)
        .take_while(|&b| b != 0)
        .collect();
    String::from_utf8(bytes).ok()
}

/// Writes `text` into a fixed-size name field with its NUL; `false` when it does not fit or holds a NUL.
pub(crate) fn write_field(out: &mut [c_char], text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() >= out.len() || bytes.contains(&0) {
        return false;
    }
    for (slot, &b) in out.iter_mut().zip(bytes) {
        *slot = b as c_char;
    }
    out[bytes.len()] = 0;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(bytes: &[u8]) -> Box<[c_char]> {
        bytes.iter().map(|&b| b as c_char).collect()
    }

    #[test]
    fn a_field_with_no_nul_is_read_whole_and_no_further() {
        // An exact-size block: a read past it is a read past the allocation.
        let raw = chars(&[b'a'; 256]);
        assert_eq!(field(&raw).as_deref(), Some("a".repeat(256).as_str()));
    }

    #[test]
    fn a_field_stops_at_its_first_nul_and_is_empty_when_it_starts_with_one() {
        assert_eq!(field(&chars(b"ab\0cd")).as_deref(), Some("ab"));
        assert_eq!(field(&chars(b"\0abc")).as_deref(), Some(""));
        assert_eq!(field(&[]).as_deref(), Some(""));
    }

    #[test]
    fn a_field_that_is_not_utf_8_is_refused_never_repaired() {
        assert_eq!(field(&chars(b"ab\xFFcd\0")), None);
        // Bytes after the NUL are not read, so they are not judged.
        assert_eq!(field(&chars(b"ab\0\xFF")).as_deref(), Some("ab"));
        // A multi-byte character cut by the end of the field is invalid.
        assert_eq!(field(&chars(&[b'a', 0xC3])), None);
    }

    #[test]
    fn a_text_is_written_when_it_and_its_nul_fit_and_never_past_the_field() {
        for (len, fits) in [(3, false), (4, false), (5, true), (6, true)] {
            let mut out = vec![0x55 as c_char; len];
            assert_eq!(write_field(&mut out, "abcd"), fits, "{len} bytes");
            if fits {
                assert_eq!(field(&out).as_deref(), Some("abcd"));
                assert!(out[5..].iter().all(|&c| c == 0x55), "nothing past the NUL");
            } else {
                assert!(
                    out.iter().all(|&c| c == 0x55),
                    "a refused write leaves the field"
                );
            }
        }
        let mut out = [0x55 as c_char; 1];
        assert!(write_field(&mut out, ""), "the empty text takes the NUL");
        assert_eq!(out, [0]);
        assert!(!write_field(&mut [], ""), "no room even for the NUL");
    }

    #[test]
    fn a_text_with_a_nul_is_not_written() {
        let mut out = [0x55 as c_char; 8];
        assert!(!write_field(&mut out, "a\0b"));
        assert_eq!(out, [0x55 as c_char; 8]);
    }
}

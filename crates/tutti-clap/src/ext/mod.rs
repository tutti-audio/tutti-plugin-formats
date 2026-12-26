use std::ffi::{CStr, c_char};
use std::fmt;
use std::marker::PhantomData;
use std::ptr::NonNull;

use clap_sys::ext::params::{CLAP_EXT_PARAMS, clap_plugin_params};
use clap_sys::ext::tail::{CLAP_EXT_TAIL, clap_plugin_tail};
use clap_sys::plugin::clap_plugin;

use crate::error::Error;
use crate::plugin::PluginPtr;

pub(crate) mod ambisonic;
pub(crate) mod audio_ports;
pub(crate) mod audio_ports_activation;
pub(crate) mod audio_ports_config;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod background_activation;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod background_progress;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod background_state_context;
pub(crate) mod configurable_audio_ports;
pub(crate) mod context_menu;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod extensible_audio_ports;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod flush_events;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod gain_adjustment_metering;
pub(crate) mod gui;
pub(crate) mod latency;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod mini_curve_display;
pub(crate) mod note_name;
pub(crate) mod note_ports;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod octave_number;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod param_hovered;
pub(crate) mod param_indication;
pub(crate) mod params;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod params_origin;
#[cfg(unix)]
pub(crate) mod posix_fd_support;
pub(crate) mod preset_load;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod project_location;
pub(crate) mod remote_controls;
pub(crate) mod render;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod resource_directory;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod scratch_memory;
pub(crate) mod state;
pub(crate) mod state_context;
pub(crate) mod surround;
pub(crate) mod tail;
pub(crate) mod thread_pool;
pub(crate) mod timer_support;
pub(crate) mod track_info;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod transport_control;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod triggers;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod tuning;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod undo;
pub(crate) mod voice_info;
#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
pub(crate) mod webview;

/// The most items of one list the binding reads, whatever count a plugin gives.
pub(crate) const MAX_ITEMS: u32 = 1 << 20;

/// The indices of a list the plugin counted: one for each item, or, for a count above
/// [`MAX_ITEMS`], one error in their place.
#[derive(Debug, Clone)]
pub(crate) struct Indices {
    next: u32,
    end: u32,
    too_many: Option<&'static str>,
}

impl Indices {
    /// `call` names the list in the error.
    pub(crate) fn new(count: u32, call: &'static str) -> Self {
        let too_many = (count > MAX_ITEMS).then_some(call);
        Self {
            next: 0,
            end: if too_many.is_some() { 0 } else { count },
            too_many,
        }
    }
}

impl Iterator for Indices {
    type Item = Result<u32, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(call) = self.too_many.take() {
            return Some(Err(Error::malformed(
                call,
                "the plugin counted more items than a host lists",
            )));
        }
        if self.next >= self.end {
            return None;
        }
        let index = self.next;
        self.next += 1;
        Some(Ok(index))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.end - self.next) as usize + usize::from(self.too_many.is_some());
        (left, Some(left))
    }
}

impl ExactSizeIterator for Indices {}

/// The position of an index-ordered walk over `len` items of a view `V`: the shared core of the
/// named iterators (`PluginParams::iter` and its siblings).
pub(crate) struct Walk<'v, V> {
    view: &'v V,
    indices: Indices,
}

impl<V> Clone for Walk<'_, V> {
    fn clone(&self) -> Self {
        Self {
            view: self.view,
            indices: self.indices.clone(),
        }
    }
}

impl<V> fmt::Debug for Walk<'_, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Walk")
            .field("remaining", &self.indices.len())
            .finish()
    }
}

impl<'v, V> Walk<'v, V> {
    pub(crate) fn new(view: &'v V, count: u32, call: &'static str) -> Self {
        Self {
            view,
            indices: Indices::new(count, call),
        }
    }

    /// The view and the next index ([`Indices`]), or `None` when the walk is done.
    pub(crate) fn step(&mut self) -> Option<(&'v V, Result<u32, Error>)> {
        let index = self.indices.next()?;
        Some((self.view, index))
    }

    pub(crate) fn hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

/// A plugin's extension vtable, borrowed from the plugin handle that asked for it.
///
/// `'a` is the `&mut` borrow of the plugin: the view is the only way to call the plugin meanwhile.
///
/// A view is `!Send` and `!Sync`: its methods carry CLAP's thread annotations (`[main-thread]` or
/// `[audio-thread]`), which hold only while the view stays on the thread of the handle it came
/// from.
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
    /// The extension the plugin gives for the first of `ids` it knows, asked for now.
    ///
    /// `E` is the vtable type those ids name.
    pub(crate) fn lookup(plugin: PluginPtr, ids: &[&CStr]) -> Option<Self> {
        Vtable::lookup(plugin, ids).view(plugin)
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

/// What `get_extension` answered for one extension: its vtable, or nothing.
pub(crate) struct Vtable<E>(Option<NonNull<E>>);

impl<E> Clone for Vtable<E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E> Copy for Vtable<E> {}

// SAFETY: the vtable is the plugin's constant table of functions, which is only read; the threads its functions
// may be called on are the business of the views made from it, which are neither `Send` nor `Sync`.
unsafe impl<E> Send for Vtable<E> {}
// SAFETY: as above.
unsafe impl<E> Sync for Vtable<E> {}

impl<E> Vtable<E> {
    /// Asks for the first of `ids` the plugin knows: the stable id, then the `_COMPAT` id where the
    /// header defines one (the ABI is the same). After `init` only.
    pub(crate) fn lookup(plugin: PluginPtr, ids: &[&CStr]) -> Self {
        let Some(get) = plugin.get().get_extension else {
            return Self(None);
        };
        Self(ids.iter().find_map(|id| {
            // SAFETY: the plugin's own function with its pointer and a NUL-terminated id.
            let ext = unsafe { get(plugin.0.as_ptr(), id.as_ptr()) }.cast::<E>();
            NonNull::new(ext.cast_mut())
        }))
    }

    /// The view of the extension through `plugin`, the plugin that gave it.
    pub(crate) fn view<'a>(self, plugin: PluginPtr) -> Option<View<'a, E>> {
        // SAFETY: a non-null pointer for an id is that extension's vtable, which the plugin keeps until it is
        // destroyed; the `&mut` borrow of the plugin handle bounds `'a`.
        let ext = unsafe { self.0?.as_ref() };
        Some(View {
            plugin,
            ext,
            _borrow: PhantomData,
            _thread: PhantomData,
        })
    }
}

/// The extensions a value read or a block asks for, looked up once, after `init`: a plugin's
/// extensions are its for as long as it lives.
#[derive(Clone, Copy)]
pub(crate) struct Extensions {
    pub(crate) params: Vtable<clap_plugin_params>,
    pub(crate) tail: Vtable<clap_plugin_tail>,
}

impl Extensions {
    pub(crate) fn lookup(plugin: PluginPtr) -> Self {
        Self {
            params: Vtable::lookup(plugin, &[CLAP_EXT_PARAMS]),
            tail: Vtable::lookup(plugin, &[CLAP_EXT_TAIL]),
        }
    }
}

/// A fixed-size name field, read bounded by its size up to the first NUL; `None` when it is not
/// UTF-8.
pub(crate) fn field(raw: &[c_char]) -> Option<String> {
    let bytes: Vec<u8> = raw
        .iter()
        .map(|&c| c as u8)
        .take_while(|&b| b != 0)
        .collect();
    String::from_utf8(bytes).ok()
}

/// Writes `text` into a fixed-size name field with its NUL; `false` when it does not fit or holds a
/// NUL.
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

//! The plugin's own objects as opaque pointers.

use std::fmt;
use std::marker::PhantomData;

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::FUnknown;

use crate::id::InterfaceId;
use crate::tresult::{Reading, read};

use super::Plugin;
use super::states::State;

impl<S: State> Plugin<S> {
    /// Asks the component for an interface by id (`queryInterface`), as an opaque ref-counted pointer with no
    /// safe method on it: `None` when the component does not offer the interface. The function is safe; using
    /// the pointer is the caller's `unsafe`, under these terms:
    ///
    /// - cast it to the C type `iid` names and call it on the thread its header names;
    /// - the [`RawInterface`] borrows the plugin and holds its own reference, so the pointer is valid until it
    ///   drops, and the plugin cannot be dropped or closed first;
    /// - the binding does not serialize such a call with its own: do not call it while an
    ///   [`AudioThread`] of this plugin runs on another thread unless the header allows it.
    ///
    /// `queryInterface` runs plugin code, so it takes `&mut self`.
    ///
    /// [`AudioThread`]: super::audio::AudioThread
    pub fn raw_component_interface(&mut self, iid: &InterfaceId) -> Option<RawInterface<'_>> {
        let component = self.inner.component.as_ref()?;
        let bytes: [std::ffi::c_char; 16] = iid.to_bytes().map(|b| b as std::ffi::c_char);
        let mut obj: *mut std::ffi::c_void = std::ptr::null_mut();
        let unknown = component.cast::<FUnknown>()?;
        // SAFETY: `bytes` is a TUID; `obj` the out-pointer.
        let r = unsafe {
            let ptr = unknown.as_ptr();
            ((*(*ptr).vtbl).queryInterface)(ptr, &bytes, &mut obj)
        };
        if read(r) != Reading::Ok {
            return None;
        }
        // SAFETY: `kResultOk` with a non-null pointer is an owned reference.
        let ptr = unsafe { ComPtr::<FUnknown>::from_raw(obj.cast()) }?;
        Some(RawInterface::new(ptr))
    }

    /// The plugin's own object: the component (`IComponent`), the one object whose other interfaces
    /// ([`raw_component_interface`](Self::raw_component_interface)) are faces of. The [`RawInterface`] holds a
    /// reference of its own and borrows the plugin.
    ///
    /// # Safety
    ///
    /// The caller takes on the binding's own invariants for every use of the pointer:
    ///
    /// - cast it to the interface it is and call only what the header allows in the plugin's current state and
    ///   on the thread each function names; never `terminate`, `initialize`, `setActive`, `setProcessing`,
    ///   `setupProcessing` or `process`, which the binding's states and roles own: a call that changes the
    ///   activation behind the binding's back breaks the rules it enforces;
    /// - never call it while an [`AudioThread`] of this plugin runs on another thread unless the header makes
    ///   the function callable from any thread, as the binding does not serialize such a call with its own;
    /// - never keep the pointer past the borrow.
    ///
    /// Calls through it do not count as a use for [`keep_until_destroyed`](Plugin::keep_until_destroyed), which
    /// only the binding's own entry points close.
    ///
    /// # Panics
    ///
    /// Never for a plugin the binding made: its component lives until the plugin is torn down, and every
    /// COM object answers `queryInterface` for `FUnknown`.
    ///
    /// [`AudioThread`]: super::audio::AudioThread
    #[must_use]
    pub unsafe fn raw_plugin(&self) -> RawInterface<'_> {
        let unknown = self
            .inner
            .component()
            .cast::<FUnknown>()
            .expect("a component is an FUnknown");
        RawInterface::new(unknown)
    }
}

/// A `queryInterface` result: an opaque ref-counted pointer. `!Send`.
pub struct RawInterface<'a> {
    ptr: ComPtr<FUnknown>,
    _plugin: PhantomData<&'a mut ()>,
}

impl RawInterface<'_> {
    pub(crate) fn new(ptr: ComPtr<FUnknown>) -> Self {
        Self {
            ptr,
            _plugin: PhantomData,
        }
    }

    /// The pointer. The reference is the `RawInterface`'s: it is valid until this value drops.
    #[must_use]
    pub fn as_ptr(&self) -> *mut std::ffi::c_void {
        self.ptr.as_ptr().cast()
    }
}

impl fmt::Debug for RawInterface<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawInterface")
            .field("interface", &self.ptr.as_ptr())
            .finish_non_exhaustive()
    }
}

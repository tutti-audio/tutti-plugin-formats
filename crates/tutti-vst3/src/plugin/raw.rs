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
    /// Asks the component for another interface by id (`queryInterface`), as a bare pointer.
    ///
    /// Use it for an interface this crate has no wrapper for. Returns `None` if the component does
    /// not offer it. `queryInterface` runs plugin code, so this takes `&mut self`.
    ///
    /// The function is safe. *Using* the pointer is your `unsafe`, under these terms:
    ///
    /// - cast it to the C type `iid` names, and call it on the thread its header names;
    /// - the [`RawInterface`] borrows the plugin and keeps a reference of its own, so the pointer
    ///   is valid until it drops, and the plugin cannot be dropped or closed first;
    /// - the binding does not put such a call in order with its own: do not make it while an
    ///   [`AudioThread`] of this plugin runs on another thread, unless the header allows it.
    ///
    /// See [`Plugin`] for an example.
    ///
    /// [`AudioThread`]: super::audio::AudioThread
    pub fn raw_component_interface(&mut self, iid: &InterfaceId) -> Option<RawInterface<'_>> {
        let component = self.inner.component.as_ref()?;
        let bytes: [std::ffi::c_char; 16] = iid.to_bytes().map(|b| b as std::ffi::c_char);
        let mut obj: *mut std::ffi::c_void = std::ptr::null_mut();
        let unknown = component.as_com_ref().upcast::<FUnknown>();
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

    /// Returns the plugin's own object, the component (`IComponent`), as a bare pointer.
    ///
    /// For a safe alternative see [`raw_component_interface`](Self::raw_component_interface).
    ///
    /// # Safety
    ///
    /// The caller takes on the binding's own rules for every use of the pointer. Breaking them can
    /// be undefined behavior.
    ///
    /// - Cast it to the interface it is, and call only what the header allows in the plugin's
    ///   current state, on the thread each function names.
    /// - Never call `terminate`, `initialize`, `setActive`, `setProcessing`, `setupProcessing` or
    ///   `process`. The binding's states own them, and changing the activation behind its back
    ///   breaks what it enforces.
    /// - Never call it while an [`AudioThread`] of this plugin runs on another thread, unless the
    ///   header lets the function be called from any thread.
    /// - Never keep the pointer past the borrow.
    ///
    /// Calls through it do not count as a use for
    /// [`keep_until_destroyed`](Plugin::keep_until_destroyed).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Inactive, Plugin};
    ///
    /// fn component_pointer(plugin: &Plugin<Inactive>) -> bool {
    ///     // SAFETY: no function is called through the pointer, and it does not outlive the borrow.
    ///     let component = unsafe { plugin.raw_plugin() };
    ///     !component.as_ptr().is_null()
    /// }
    /// # let _ = component_pointer;
    /// ```
    ///
    /// [`AudioThread`]: super::audio::AudioThread
    #[must_use]
    pub unsafe fn raw_plugin(&self) -> RawInterface<'_> {
        RawInterface::new(self.inner.component().clone().upcast())
    }
}

/// A bare pointer to one of the plugin's interfaces, with one reference counted to it. It is
/// `!Send`.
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

    /// Returns the pointer. It is valid until this value drops.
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

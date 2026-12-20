//! The plugin's COM objects: a reference-counted allocation like `ComWrapper`'s, whose `queryInterface`
//! consults the script (an optional interface answers only when its extension bit is set, and one fault makes
//! it answer `kResultOk` with a null pointer), and helpers to call the host through raw pointers.

use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::ffi::c_void;
use std::marker::PhantomData;
use std::mem::offset_of;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};

use tutti_vst3_sys::Steinberg::{
    FUnknown, FUnknownVtbl, TUID, kInvalidArgument, kNoInterface, kResultOk, tresult,
};
use tutti_vst3_sys::{ComPtr, Guid, Header, Interface, InterfaceList, MakeHeader, Wrapper};

use crate::state::{ADD_REF_CALLS, RELEASE_CALLS};

/// What `queryInterface` answers for an interface id.
pub(crate) enum Gate {
    /// The interface list's answer.
    Normal,
    /// `kNoInterface`.
    Deny,
    /// `kResultOk` with `*obj` left null.
    NullOk,
}

/// A class whose objects the plugin hands out.
pub(crate) trait Obj: tutti_vst3_sys::Class + Send + Sync + 'static {
    /// The script's say over a `queryInterface`.
    fn gate(&self, _iid: &Guid) -> Gate {
        Gate::Normal
    }
}

#[repr(C)]
struct Inner<C: tutti_vst3_sys::Class> {
    header: Header<C>,
    rc: AtomicUsize,
    vtbls: Vec<(*mut u8, Layout)>,
    data: C,
}

impl<C: tutti_vst3_sys::Class> Drop for Inner<C> {
    fn drop(&mut self) {
        for (p, layout) in self.vtbls.drain(..) {
            // SAFETY: `p` was allocated with `layout` by `patch_slot` and is freed once, here.
            unsafe { dealloc(p, layout) };
        }
    }
}

/// The wrapper kind of the plugin's objects: a count that frees at zero and never underflows.
pub(crate) struct Own<C>(PhantomData<fn() -> C>);

impl<C: tutti_vst3_sys::Class> Own<C> {
    unsafe fn inner(data: *mut C) -> *mut Inner<C> {
        // SAFETY: `data` is the `data` field of a live `Inner<C>`.
        unsafe { data.byte_sub(offset_of!(Inner<C>, data)) as *mut Inner<C> }
    }
}

// SAFETY: the layout is `Inner`'s, the count is `rc`; `release` frees exactly once at the 1 to 0 step.
unsafe impl<C: tutti_vst3_sys::Class> Wrapper<C> for Own<C> {
    unsafe fn data_from_header(ptr: *mut Header<C>) -> *mut C {
        // SAFETY: the header is the first field of a live `Inner<C>`.
        unsafe {
            ptr.byte_sub(offset_of!(Inner<C>, header))
                .byte_add(offset_of!(Inner<C>, data)) as *mut C
        }
    }

    unsafe fn header_from_data(ptr: *mut C) -> *mut Header<C> {
        // SAFETY: as above.
        unsafe {
            ptr.byte_sub(offset_of!(Inner<C>, data))
                .byte_add(offset_of!(Inner<C>, header)) as *mut Header<C>
        }
    }

    unsafe fn add_ref(ptr: *mut C) -> usize {
        ADD_REF_CALLS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: `ptr` is in a live allocation.
        let inner = unsafe { &*Self::inner(ptr) };
        inner.rc.fetch_add(1, Ordering::AcqRel) + 1
    }

    unsafe fn release(ptr: *mut C) -> usize {
        RELEASE_CALLS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: `ptr` is in a live allocation.
        let inner = unsafe { Self::inner(ptr) };
        // SAFETY: as above.
        let prev = unsafe { &(*inner).rc }
            .try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                Some(v.saturating_sub(1))
            })
            .unwrap_or(0);
        if prev == 1 {
            // SAFETY: the count went from one to zero: this was the last reference, so the allocation
            // (made by `Box` in `create`) is freed once.
            drop(unsafe { Box::from_raw(inner) });
            0
        } else {
            prev.saturating_sub(1)
        }
    }
}

/// An interface list whose slots can be given the script-aware `queryInterface`.
pub(crate) trait Patch {
    /// Replaces the table of every slot of `header` with a copy that has `qi::<C, index>` as its
    /// `queryInterface`; the copies go in `store`.
    unsafe fn patch<C: Obj>(header: *mut u8, store: &mut Vec<(*mut u8, Layout)>);
}

unsafe fn patch_slot<C: Obj, I: Interface, const IDX: usize>(
    header: *mut u8,
    store: &mut Vec<(*mut u8, Layout)>,
) {
    // SAFETY: slot `IDX` of the repr(C) header is an interface object, one pointer to its table.
    unsafe {
        let slot = header.add(IDX * size_of::<*mut ()>()) as *mut *const I::Vtbl;
        let layout = Layout::new::<I::Vtbl>();
        let new = alloc(layout) as *mut I::Vtbl;
        if new.is_null() {
            handle_alloc_error(layout);
        }
        ptr::copy_nonoverlapping(*slot, new, 1);
        // The table of an interface starts with `FUnknown`'s.
        (*(new as *mut FUnknownVtbl)).queryInterface = qi::<C, IDX>;
        *slot = new;
        store.push((new as *mut u8, layout));
    }
}

unsafe extern "system" fn qi<C: Obj, const IDX: usize>(
    this: *mut FUnknown,
    iid: *const TUID,
    obj: *mut *mut c_void,
) -> tresult {
    if obj.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: `obj` is non-null and a place for a pointer.
    unsafe { obj.write_unaligned(ptr::null_mut()) };
    if iid.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: `this` is slot `IDX` of a live header; `iid` is 16 bytes.
    unsafe {
        let header = (this as *mut u8).sub(IDX * size_of::<*mut ()>()) as *mut Header<C>;
        let data = Own::<C>::data_from_header(header);
        let guid = &*(iid as *const Guid);
        match (*data).gate(guid) {
            Gate::Deny => return kNoInterface,
            Gate::NullOk => return kResultOk,
            Gate::Normal => {}
        }
        match C::Interfaces::query(guid) {
            Some(offset) => {
                Own::<C>::add_ref(data);
                obj.write_unaligned((header as *mut u8).offset(offset) as *mut c_void);
                kResultOk
            }
            None => kNoInterface,
        }
    }
}

macro_rules! patch_tuple {
    ($($i:ident $n:tt),+) => {
        impl<$($i: Interface),+> Patch for ($($i,)+) {
            unsafe fn patch<C: Obj>(header: *mut u8, store: &mut Vec<(*mut u8, Layout)>) {
                // SAFETY: each slot index is in the tuple.
                unsafe { $(patch_slot::<C, $i, $n>(header, store);)+ }
            }
        }
    };
}
patch_tuple!(I0 0);
patch_tuple!(I0 0, I1 1);
patch_tuple!(I0 0, I1 1, I2 2);
patch_tuple!(I0 0, I1 1, I2 2, I3 3);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7, I8 8);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7, I8 8, I9 9);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7, I8 8, I9 9, I10 10);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7, I8 8, I9 9, I10 10, I11 11);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7, I8 8, I9 9, I10 10, I11 11, I12 12);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7, I8 8, I9 9, I10 10, I11 11, I12 12, I13 13);
patch_tuple!(I0 0, I1 1, I2 2, I3 3, I4 4, I5 5, I6 6, I7 7, I8 8, I9 9, I10 10, I11 11, I12 12, I13 13, I14 14);

/// Allocates an object with one reference and returns its first interface's pointer (its `FUnknown`
/// identity).
pub(crate) fn create<C: Obj>(data: C) -> *mut c_void
where
    C::Interfaces: MakeHeader<C, Own<C>> + Patch,
{
    let inner = Box::into_raw(Box::new(Inner {
        header: <C::Interfaces as MakeHeader<C, Own<C>>>::HEADER,
        rc: AtomicUsize::new(1),
        vtbls: Vec::new(),
        data,
    }));
    // SAFETY: `inner` is live and unshared; its header is its first field.
    unsafe {
        let header = ptr::addr_of_mut!((*inner).header) as *mut u8;
        C::Interfaces::patch::<C>(header, &mut (*inner).vtbls);
    }
    inner as *mut c_void
}

/// A host object the plugin holds: sendable because the plugin may call it from the threads a test
/// chooses (the test's responsibility, as the host's interfaces are documented per call).
pub(crate) struct Held<I: Interface>(pub(crate) ComPtr<I>);

// SAFETY: a test witness that calls the host from whichever thread the test asks.
unsafe impl<I: Interface> Send for Held<I> {}
// SAFETY: as above.
unsafe impl<I: Interface> Sync for Held<I> {}

/// The outcome of a raw `queryInterface` on a host object.
pub(crate) struct Queried {
    pub(crate) result: tresult,
    pub(crate) ptr: *mut c_void,
    /// `*obj` was null after the call.
    pub(crate) null: bool,
}

/// Calls `queryInterface(iid)` on `unk` with a non-null sentinel in `*obj`.
pub(crate) unsafe fn raw_query(unk: *mut FUnknown, iid: &TUID) -> Queried {
    let sentinel = ptr::dangling_mut::<c_void>();
    let mut obj = sentinel;
    // SAFETY: `unk` is a live `FUnknown`; the reference it gives is the caller's to release.
    let result = unsafe { ((*(*unk).vtbl).queryInterface)(unk, iid, &mut obj) };
    Queried {
        result,
        ptr: obj,
        null: obj.is_null(),
    }
}

/// `release` through the table.
pub(crate) unsafe fn raw_release(p: *mut c_void) {
    if p.is_null() || p as usize == 1 {
        return;
    }
    let unk = p as *mut FUnknown;
    // SAFETY: `p` is a live `FUnknown` of which the caller owns a reference.
    unsafe { ((*(*unk).vtbl).release)(unk) };
}

/// `addRef` through the table.
pub(crate) unsafe fn raw_add_ref(p: *mut c_void) {
    let unk = p as *mut FUnknown;
    // SAFETY: `p` is a live `FUnknown`.
    unsafe { ((*(*unk).vtbl).addRef)(unk) };
}

/// A `TUID` as bytes.
pub(crate) fn tuid_bytes(t: &TUID) -> [u8; 16] {
    t.map(|b| b as u8)
}

/// Bytes as a `TUID`.
pub(crate) fn bytes_tuid(b: [u8; 16]) -> TUID {
    b.map(|b| b as _)
}

/// The pointer of `data`'s object to its interface `I`, null if the class has none.
///
/// # Safety
///
/// `data` is the payload of an object made by [`create`].
pub(crate) unsafe fn face<C: Obj, I: Interface>(data: &C) -> *mut I {
    // SAFETY: `data` is a live payload of an `Inner<C>`, so its header is at a fixed offset before it.
    let header = unsafe { Own::<C>::header_from_data(ptr::from_ref(data).cast_mut()) };
    match C::Interfaces::query(&I::IID) {
        // SAFETY: `query` answers an offset inside the header.
        Some(offset) => unsafe { (header as *mut u8).offset(offset) as *mut I },
        None => ptr::null_mut(),
    }
}

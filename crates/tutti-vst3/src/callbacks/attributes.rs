//! Attribute lists and messages: what `createInstance` makes and what a call lends the plugin.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use tutti_rt_lock::Mutex;
use tutti_rt_metrics::shared_counter;
use tutti_rt_panic::PanicCounter;
use tutti_rt_scope::RealtimeScope;
use tutti_vst3_sys::Steinberg::Vst::{
    IAttributeList, IAttributeListTrait, IMessage, IMessageTrait, String128,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, TUID, int64, kInvalidArgument, kResultFalse, kResultOk, tchar, tresult, uint32,
};
use tutti_vst3_sys::{Class, ComWrapper, PinnedWrapper};

use crate::host_state::HostState;
use crate::parking::{Fate, LentClass, retire, standing};
use crate::text;

/// A value an attribute list holds.
#[derive(Clone, Debug)]
pub(crate) enum Item {
    Int(i64),
    Float(f64),
    /// UTF-16 units, without the terminator.
    Text(Vec<u16>),
    Binary(Vec<u8>),
}

/// How an object that carries no instance state of its own runs a plugin's call: under the panic
/// guard, and refused (answering the refusal, never locking or allocating) on a realtime thread. It
/// is the instance's own guard and thread counters when the object came from an instance's context,
/// and a process-wide guard when it came from the factory's.
#[derive(Clone, Default)]
pub(crate) struct Own {
    host_state: Option<Arc<HostState>>,
    /// Set when the call that lent the object ends: the object answers a refusal from then on.
    ended: Option<Arc<AtomicBool>>,
}

impl Own {
    pub(crate) fn of(host_state: &Arc<HostState>) -> Self {
        Own {
            host_state: Some(Arc::clone(host_state)),
            ended: None,
        }
    }

    /// For an object lent for one call: the `Own` and the flag that ends it.
    pub(crate) fn lent(host_state: Option<&Arc<HostState>>) -> (Self, Arc<AtomicBool>) {
        let ended = Arc::new(AtomicBool::new(false));
        let own = Own {
            host_state: host_state.map(Arc::clone),
            ended: Some(Arc::clone(&ended)),
        };
        (own, ended)
    }

    pub(super) fn run<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        if self
            .ended
            .as_ref()
            .is_some_and(|ended| ended.load(Ordering::Acquire))
        {
            return refusal;
        }
        if let Some(host_state) = &self.host_state {
            if host_state.threads.is_realtime() {
                host_state.refuse_thread();
                return refusal;
            }
            return host_state.guarded(refusal, body);
        }
        if RealtimeScope::is_inside() {
            return refusal;
        }
        static GUARD: OnceLock<PanicCounter<u64>> = OnceLock::new();
        let guard = GUARD.get_or_init(|| PanicCounter::new(shared_counter().0));
        // Not realtime here: the payload is dropped on this thread.
        guard.run(body).unwrap_or(refusal)
    }
}

/// `IAttributeList`: a keyed bag of values. Main thread only in practice; its own lock keeps it
/// `Sync`.
///
/// The pointer `getBinary` gives is into the list's own storage and is valid while the list holds
/// that value (the header states no other lifetime, and the SDK's own list frees it the same way).
/// A list the plugin holds is never replaced (it is parked as kept), and one it let go is replaced
/// only when the next list is built, so a plugin that holds the pointer holds the list.
pub(crate) struct Attributes {
    map: Mutex<HashMap<CString, Item>>,
    own: Own,
}

impl Attributes {
    pub(crate) fn new(own: Own) -> Self {
        Self {
            map: Mutex::new_initialized(HashMap::new()),
            own,
        }
    }

    /// Stores `item` under `key`: what the app's own message and a state context are built with.
    pub(crate) fn insert(&self, key: CString, item: Item) {
        self.map.lock().insert(key, item);
    }

    /// Replaces the whole content with `items`.
    pub(crate) fn replace(&self, items: impl IntoIterator<Item = (CString, Item)>) {
        let mut map = self.map.lock();
        map.clear();
        map.extend(items);
    }
}

impl Class for Attributes {
    type Interfaces = (IAttributeList,);
}

fn key(id: *const std::ffi::c_char) -> Option<CString> {
    if id.is_null() {
        return None;
    }
    // SAFETY: non-null; the plugin passes a NUL-terminated `AttrID`.
    Some(unsafe { CStr::from_ptr(id) }.to_owned())
}

impl IAttributeListTrait for Attributes {
    unsafe fn setInt(&self, id: *const std::ffi::c_char, value: int64) -> tresult {
        self.own.run(kResultFalse, || {
            let Some(k) = key(id) else {
                return kInvalidArgument;
            };
            self.map.lock().insert(k, Item::Int(value));
            kResultOk
        })
    }

    unsafe fn getInt(&self, id: *const std::ffi::c_char, value: *mut int64) -> tresult {
        self.own.run(kResultFalse, || {
            let (Some(k), false) = (key(id), value.is_null()) else {
                return kInvalidArgument;
            };
            match self.map.lock().get(&k) {
                Some(Item::Int(v)) => {
                    // SAFETY: non-null, the plugin's.
                    unsafe { value.write(*v) };
                    kResultOk
                }
                _ => kResultFalse,
            }
        })
    }

    unsafe fn setFloat(&self, id: *const std::ffi::c_char, value: f64) -> tresult {
        self.own.run(kResultFalse, || {
            let Some(k) = key(id) else {
                return kInvalidArgument;
            };
            self.map.lock().insert(k, Item::Float(value));
            kResultOk
        })
    }

    unsafe fn getFloat(&self, id: *const std::ffi::c_char, value: *mut f64) -> tresult {
        self.own.run(kResultFalse, || {
            let (Some(k), false) = (key(id), value.is_null()) else {
                return kInvalidArgument;
            };
            match self.map.lock().get(&k) {
                Some(Item::Float(v)) => {
                    // SAFETY: non-null, the plugin's.
                    unsafe { value.write(*v) };
                    kResultOk
                }
                _ => kResultFalse,
            }
        })
    }

    unsafe fn setString(&self, id: *const std::ffi::c_char, string: *const tchar) -> tresult {
        self.own.run(kResultFalse, || {
            let (Some(k), false) = (key(id), string.is_null()) else {
                return kInvalidArgument;
            };
            let mut units = Vec::new();
            let mut at = 0;
            // SAFETY: the plugin passes a NUL-terminated `tchar` string (the header's contract for this call).
            unsafe {
                while *string.add(at) != 0 {
                    units.push(*string.add(at));
                    at += 1;
                }
            }
            self.map.lock().insert(k, Item::Text(units));
            kResultOk
        })
    }

    unsafe fn getString(
        &self,
        id: *const std::ffi::c_char,
        string: *mut tchar,
        size: uint32,
    ) -> tresult {
        self.own.run(kResultFalse, || {
            let (Some(k), false) = (key(id), string.is_null()) else {
                return kInvalidArgument;
            };
            let map = self.map.lock();
            let Some(Item::Text(units)) = map.get(&k) else {
                return kResultFalse;
            };
            let room = (size as usize) / 2;
            if room == 0 {
                return kResultFalse;
            }
            let n = units.len().min(room - 1);
            // SAFETY: `string` has `size` bytes (`room` units): `n + 1 <= room` are written.
            unsafe {
                std::ptr::copy_nonoverlapping(units.as_ptr(), string, n);
                *string.add(n) = 0;
            }
            kResultOk
        })
    }

    unsafe fn setBinary(
        &self,
        id: *const std::ffi::c_char,
        data: *const c_void,
        size: uint32,
    ) -> tresult {
        self.own.run(kResultFalse, || {
            let Some(k) = key(id) else {
                return kInvalidArgument;
            };
            if data.is_null() && size > 0 {
                return kInvalidArgument;
            }
            let bytes = if size == 0 {
                Vec::new()
            } else {
                // SAFETY: non-null with `size` readable bytes.
                unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) }.to_vec()
            };
            self.map.lock().insert(k, Item::Binary(bytes));
            kResultOk
        })
    }

    unsafe fn getBinary(
        &self,
        id: *const std::ffi::c_char,
        data: *mut *const c_void,
        size: *mut uint32,
    ) -> tresult {
        self.own.run(kResultFalse, || {
            let (Some(k), false, false) = (key(id), data.is_null(), size.is_null()) else {
                return kInvalidArgument;
            };
            let map = self.map.lock();
            match map.get(&k) {
                Some(Item::Binary(bytes)) => {
                    // SAFETY: both non-null, the plugin's. The pointer is into the list's own storage and is
                    // valid until the list changes or ends (the header's contract).
                    unsafe {
                        data.write(bytes.as_ptr().cast());
                        size.write(bytes.len() as uint32);
                    }
                    kResultOk
                }
                _ => {
                    // SAFETY: both non-null, the plugin's.
                    unsafe {
                        data.write(std::ptr::null());
                        size.write(0);
                    }
                    kResultFalse
                }
            }
        })
    }
}

/// `IMessage`: an id and an attribute list.
pub(crate) struct Message {
    id: Mutex<CString>,
    attributes: Held,
    own: Own,
}

/// The attribute list a message owns: counted for a message a plugin made (it owns that message and
/// may keep the list), pinned for the app's own message (lent for one call).
enum Held {
    Counted(ComWrapper<Attributes>),
    Pinned(PinnedWrapper<Attributes>),
}

impl Held {
    fn insert(&self, key: CString, item: Item) {
        match self {
            Held::Counted(a) => a.insert(key, item),
            Held::Pinned(a) => a.insert(key, item),
        }
    }

    fn as_ptr(&self) -> *mut IAttributeList {
        match self {
            Held::Counted(a) => a.as_com_ref::<IAttributeList>().map(|r| r.as_ptr()),
            Held::Pinned(a) => a.as_com_ref::<IAttributeList>().map(|r| r.as_ptr()),
        }
        .unwrap_or(std::ptr::null_mut())
    }

    fn fate(&self) -> Fate {
        match self {
            Held::Counted(_) => Fate::Reusable,
            Held::Pinned(a) => standing(a),
        }
    }
}

impl Message {
    /// A message a plugin owns (made by `createInstance`).
    pub(crate) fn new(own: Own) -> Self {
        Self {
            id: Mutex::new_initialized(CString::default()),
            attributes: Held::Counted(ComWrapper::new(Attributes::new(own.clone()))),
            own,
        }
    }
}

/// The app's own message, lent to a plugin for one `notify`. A plugin that follows the COM rules
/// for an object it was lent never touches its count; one that does (`addRef`, `queryInterface`, a
/// stray `release`) may hold it. Either way it is parked, inert, in the plugin's lot (see
/// `crate::parking`), never freed while the module lives or the plugin holds a count; the next
/// message takes it back when the count is at the owner's.
pub(crate) struct LentMessage {
    object: Option<PinnedWrapper<Message>>,
    ended: Arc<AtomicBool>,
    host_state: Arc<HostState>,
}

impl LentMessage {
    pub(crate) fn new(
        host_state: &Arc<HostState>,
        id: CString,
        items: impl IntoIterator<Item = (CString, Item)>,
    ) -> Self {
        let items: Vec<(CString, Item)> = items.into_iter().collect();
        if let Some(object) = host_state.lot.take::<PinnedWrapper<Message>>() {
            *object.id.lock() = id;
            match &object.attributes {
                Held::Pinned(a) => a.replace(items),
                Held::Counted(a) => a.replace(items),
            }
            let ended = object
                .own
                .ended
                .clone()
                .expect("a lent message has its flag");
            ended.store(false, Ordering::Release);
            return Self {
                object: Some(object),
                ended,
                host_state: Arc::clone(host_state),
            };
        }
        let (own, ended) = Own::lent(Some(host_state));
        let message = Message {
            id: Mutex::new_initialized(id),
            attributes: Held::Pinned(PinnedWrapper::new(Attributes::new(own.clone()))),
            own,
        };
        for (key, item) in items {
            message.attributes.insert(key, item);
        }
        Self {
            object: Some(PinnedWrapper::new(message)),
            ended,
            host_state: Arc::clone(host_state),
        }
    }

    pub(crate) fn as_ptr(&self) -> *mut IMessage {
        self.object
            .as_ref()
            .and_then(|o| o.as_com_ref::<IMessage>())
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }
}

impl Drop for LentMessage {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Release);
        if let Some(object) = self.object.take() {
            retire(Some(&self.host_state.lot), object);
        }
    }
}

/// An attribute list the app lends to a plugin for one call (the channel context). The same rules
/// as
/// [`LentMessage`]: it is parked, inert, in the plugin's lot, never freed while the module lives or
/// the plugin holds a count, and taken back by the next list when the plugin's references look
/// balanced.
pub(crate) struct LentList {
    object: Option<PinnedWrapper<Attributes>>,
    ended: Arc<AtomicBool>,
    host_state: Arc<HostState>,
}

impl LentList {
    pub(crate) fn new(
        host_state: &Arc<HostState>,
        items: impl IntoIterator<Item = (CString, Item)>,
    ) -> Self {
        let items: Vec<(CString, Item)> = items.into_iter().collect();
        if let Some(object) = host_state.lot.take::<PinnedWrapper<Attributes>>() {
            object.replace(items);
            let ended = object.own.ended.clone().expect("a lent list has its flag");
            ended.store(false, Ordering::Release);
            return Self {
                object: Some(object),
                ended,
                host_state: Arc::clone(host_state),
            };
        }
        let (own, ended) = Own::lent(Some(host_state));
        let list = Attributes::new(own);
        list.replace(items);
        Self {
            object: Some(PinnedWrapper::new(list)),
            ended,
            host_state: Arc::clone(host_state),
        }
    }

    pub(crate) fn as_ptr(&self) -> *mut IAttributeList {
        self.object
            .as_ref()
            .and_then(|o| o.as_com_ref::<IAttributeList>())
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }
}

impl Drop for LentList {
    fn drop(&mut self) {
        if let Some(object) = self.object.take() {
            let fate = standing(&object);
            // A list owns its data and borrows nothing from the app, so one the plugin holds (the header
            // invites it: "call addRef if you want to keep this list") goes on answering its last content;
            // it is never replaced, as a kept object is never taken back. Only a list that looks free ends:
            // the next request arms it again.
            if fate == Fate::Reusable {
                self.ended.store(true, Ordering::Release);
            }
            retire(Some(&self.host_state.lot), object);
        }
    }
}

impl LentClass for Attributes {}

impl LentClass for Message {
    fn others(&self) -> Fate {
        self.attributes.fate()
    }
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.own.run(std::ptr::null(), || {
            // The pointer is into the message's own storage and is valid until the id changes (the SDK's
            // own message does the same).
            self.id.lock().as_ptr()
        })
    }

    unsafe fn setMessageID(&self, id: FIDString) {
        self.own.run((), || {
            if let Some(k) = key(id) {
                *self.id.lock() = k;
            }
        })
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.own
            .run(std::ptr::null_mut(), || self.attributes.as_ptr())
    }
}

/// Answers `IHostApplication::createInstance` for a message or an attribute list; `false` for any
/// other.
///
/// # Safety
///
/// `cid`, `iid` and `obj` are the plugin's pointers (each null or valid).
pub(super) unsafe fn create_instance(
    own: &Own,
    cid: *mut TUID,
    iid: *mut TUID,
    obj: *mut *mut c_void,
) -> tresult {
    use tutti_vst3_sys::Steinberg::Vst::{IAttributeList_iid, IMessage_iid};
    if obj.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: non-null, the plugin's.
    unsafe { obj.write(std::ptr::null_mut()) };
    if cid.is_null() || iid.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: non-null, the plugin's `TUID`s.
    let (cid, iid) = unsafe { (*cid, *iid) };
    if cid == IMessage_iid && iid == IMessage_iid {
        let message = ComWrapper::new(Message::new(own.clone()));
        if let Some(ptr) = message.to_com_ptr::<IMessage>() {
            // SAFETY: non-null, the plugin's; ownership of the reference moves to the plugin.
            unsafe { obj.write(ptr.into_raw().cast()) };
            return kResultOk;
        }
    } else if cid == IAttributeList_iid && iid == IAttributeList_iid {
        let list = ComWrapper::new(Attributes::new(own.clone()));
        if let Some(ptr) = list.to_com_ptr::<IAttributeList>() {
            // SAFETY: as above.
            unsafe { obj.write(ptr.into_raw().cast()) };
            return kResultOk;
        }
    }
    kResultFalse
}

pub(super) fn write_name(name: &str, out: *mut String128) -> tresult {
    if out.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: non-null, the plugin's `String128`.
    unsafe { out.write(text::to_string128(name)) };
    kResultOk
}

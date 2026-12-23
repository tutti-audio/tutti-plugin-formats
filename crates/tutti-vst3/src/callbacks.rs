//! Private: the COM objects the host gives a plugin: the context passed to `initialize`, the component
//! handler, the connection proxies, and the messages and attribute lists `createInstance` makes.
//!
//! Each is a `ComWrapper` of a payload that is `Send + Sync`: a plugin may call or release any of them from any
//! thread, and the last `release` drops the payload on its thread. A `!Send` part lives in a [`MainCell`],
//! reachable only on the main thread. Every method runs its body under the instance's panic guard.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_void};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use tutti_param::ParamId;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::PanicCounter;
use tutti_rt_scope::RealtimeScope;
use tutti_units::{Losses, Normalized};
use tutti_vst3_sys::Steinberg::Vst::{
    DataExchangeBlock, IAttributeList, IAttributeListTrait, IAudioProcessor, IComponentHandler,
    IComponentHandler2, IComponentHandler2Trait, IComponentHandler3, IComponentHandler3Trait,
    IComponentHandlerBusActivation, IComponentHandlerBusActivationTrait,
    IComponentHandlerSystemTime, IComponentHandlerSystemTimeTrait, IComponentHandlerTrait,
    IConnectionPoint, IConnectionPointTrait, IDataExchangeHandler, IDataExchangeHandlerTrait,
    IHostApplication, IHostApplicationTrait, IMessage, IMessageTrait, IPlugInterfaceSupport,
    IPlugInterfaceSupportTrait, IProgress, IProgressTrait, IUnitHandler, IUnitHandler2,
    IUnitHandler2Trait, IUnitHandlerTrait, ParamID, ParamValue, String128, UnitID,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, FUnknown, IPlugView, TBool, TUID, int32, int64, kInvalidArgument, kNotImplemented,
    kResultFalse, kResultOk, tchar, tresult, uint32,
};
use tutti_vst3_sys::{Class, ComPtr, ComWrapper, InterfaceList, PinnedWrapper};

use crate::bus::{Direction, MediaType};
use crate::exchange::Exchange;
use crate::host::{
    Changed, HostEvent, HostExtensions, MenuHost, ProgressKind, RestartFlags, system_time,
};
use crate::host_state::{HostState, Word};
use crate::id::{ProgramListId, UnitId, param_id};
use crate::main_cell::MainCell;
use crate::parking::{Fate, retire, standing};
use crate::text;
use crate::tresult::{Reading, read};

/// The interfaces the binding has a safe method for, per piece: what `isPlugInterfaceSupported` says
/// `kResultTrue` to.
fn supported_interface(iid: &TUID, extensions: HostExtensions) -> bool {
    use tutti_vst3_sys::Steinberg::IPlugViewContentScaleSupport_iid;
    use tutti_vst3_sys::Steinberg::Vst::{
        IAudioPresentationLatency_iid, IAudioProcessor_iid, IComponent_iid, IConnectionPoint_iid,
        IContextMenuTarget_iid, IDataExchangeReceiver_iid, IEditController_iid,
        IParameterFinder_iid, IProcessContextRequirements_iid,
    };
    [
        IComponent_iid,
        IAudioProcessor_iid,
        IEditController_iid,
        IConnectionPoint_iid,
        IAudioPresentationLatency_iid,
        IProcessContextRequirements_iid,
        // The editor: the binding calls `IParameterFinder` and `IPlugViewContentScaleSupport` on a view.
        IParameterFinder_iid,
        IPlugViewContentScaleSupport_iid,
    ]
    .contains(iid)
        // The menu's target is the host's own, handed out for the host's items, once menus are offered.
        || (iid == &IContextMenuTarget_iid
            && extensions.contains(HostExtensions::COMPONENT_HANDLER_3))
        // The receiver of the blocks a plugin's processor sends, once the exchange is offered.
        || (iid == &IDataExchangeReceiver_iid
            && extensions.contains(HostExtensions::DATA_EXCHANGE))
}

// ---- attribute lists and messages ----

/// A value an attribute list holds.
#[derive(Clone, Debug)]
pub(crate) enum Item {
    Int(i64),
    Float(f64),
    /// UTF-16 units, without the terminator.
    Text(Vec<u16>),
    Binary(Vec<u8>),
}

/// How an object that carries no instance state of its own runs a plugin's call: under the panic guard, and
/// refused (answering the refusal, never locking or allocating) on a realtime thread. It is the instance's own
/// guard and thread counters when the object came from an instance's context, and a process-wide guard when
/// it came from the factory's.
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

    fn run<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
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
        let guard = GUARD.get_or_init(|| PanicCounter::new(SharedCounter::new()));
        // Not realtime here: the payload is dropped on this thread.
        guard.run(body).unwrap_or(refusal)
    }
}

/// `IAttributeList`: a keyed bag of values. Main thread only in practice; its own lock keeps it `Sync`.
///
/// The pointer `getBinary` gives is into the list's own storage and is valid while the list holds that value
/// (the header states no other lifetime, and the SDK's own list frees it the same way). A list the plugin holds is
/// never replaced (it is parked as kept), and one it let go is replaced only when the next list is built, so a
/// plugin that holds the pointer holds the list.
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

/// The attribute list a message owns: counted for a message a plugin made (it owns that message and may keep
/// the list), pinned for the app's own message (lent for one call).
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

/// The app's own message, lent to a plugin for one `notify`. A plugin that follows the COM rules for an object
/// it was lent never touches its count; one that does (`addRef`, `queryInterface`, a stray `release`) may
/// hold it. Either way it is parked, inert, in the plugin's lot (see `crate::parking`), never freed while the
/// module lives; the next message takes it back when the count is at the owner's.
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
            let fate = standing(&object).and(object.attributes.fate());
            retire(Some(&self.host_state.lot), object, fate);
        }
    }
}

/// An attribute list the app lends to a plugin for one call (the channel context). The same rules as
/// [`LentMessage`]: it is parked, inert, in the plugin's lot, never freed while the module lives, and taken back
/// by the next list when the plugin's references look balanced.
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
            retire(Some(&self.host_state.lot), object, fate);
        }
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

/// Answers `IHostApplication::createInstance` for a message or an attribute list; `false` for any other.
///
/// # Safety
///
/// `cid`, `iid` and `obj` are the plugin's pointers (each null or valid).
unsafe fn create_instance(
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

fn write_name(name: &str, out: *mut String128) -> tresult {
    if out.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: non-null, the plugin's `String128`.
    unsafe { out.write(text::to_string128(name)) };
    kResultOk
}

// ---- the context ----

/// The interfaces a host context answers `queryInterface` for.
///
/// `tutti-vst3-sys` fixes an object's interface list in its type, so the context is one type per list: the
/// exchange's face is in the list only when the app offered it. A plugin that asks the context for an
/// `IDataExchangeHandler` it does not have gets `kNoInterface`, which is how the SDK's own helper decides to
/// send its blocks as messages.
pub(crate) trait Faces: 'static {
    /// The interfaces, the first being the object's `FUnknown` identity.
    type List: InterfaceList;
}

/// The context of an app that did not offer the data exchange.
pub(crate) struct Plain;

/// The context of an app that offered the data exchange.
pub(crate) struct WithExchange;

#[cfg(not(target_os = "linux"))]
impl Faces for Plain {
    type List = (IHostApplication, IPlugInterfaceSupport);
}

#[cfg(not(target_os = "linux"))]
impl Faces for WithExchange {
    type List = (
        IHostApplication,
        IPlugInterfaceSupport,
        IDataExchangeHandler,
    );
}

#[cfg(target_os = "linux")]
impl Faces for Plain {
    type List = (
        IHostApplication,
        IPlugInterfaceSupport,
        tutti_vst3_sys::Steinberg::Linux::IRunLoop,
    );
}

#[cfg(target_os = "linux")]
impl Faces for WithExchange {
    type List = (
        IHostApplication,
        IPlugInterfaceSupport,
        tutti_vst3_sys::Steinberg::Linux::IRunLoop,
        IDataExchangeHandler,
    );
}

/// The context a plugin is initialized with: `IHostApplication`, `IPlugInterfaceSupport`, on Linux
/// `IRunLoop`, and `IDataExchangeHandler` when the app offered it.
pub(crate) struct HostContext<F: Faces> {
    host_state: Arc<HostState>,
    name: String,
    extensions: HostExtensions,
    exchange: Arc<Exchange>,
    #[cfg(target_os = "linux")]
    run: MainCell<Option<crate::ext::run_loop::Registrar>>,
    _faces: PhantomData<fn() -> F>,
}

impl<F: Faces> HostContext<F> {
    pub(crate) fn new(
        host_state: Arc<HostState>,
        name: String,
        extensions: HostExtensions,
        exchange: Arc<Exchange>,
        #[cfg(target_os = "linux")] run: Option<crate::ext::run_loop::Registrar>,
    ) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            run: MainCell::new(host_state.threads.main, run),
            host_state,
            name,
            extensions,
            exchange,
            _faces: PhantomData,
        }
    }

    /// The plugin has ended: the run loop answers `kNotImplemented` from here and holds nothing.
    pub(crate) fn end(&self) {
        #[cfg(target_os = "linux")]
        {
            let released = self.run.with(&self.host_state, Option::take);
            drop(released);
        }
    }
}

impl<F: Faces> Class for HostContext<F> {
    type Interfaces = F::List;
}

/// What a plugin instance holds of its host context, whichever interfaces it answers.
pub(crate) trait ContextObject {
    /// The context's `FUnknown`, to give to `initialize`.
    fn unknown(&self) -> Option<*mut FUnknown>;
    /// The plugin has ended.
    fn end(&self);
}

impl<F: Faces> ContextObject for ComWrapper<HostContext<F>> {
    fn unknown(&self) -> Option<*mut FUnknown> {
        self.as_com_ref::<FUnknown>().map(|r| r.as_ptr())
    }

    fn end(&self) {
        HostContext::end(self);
    }
}

#[cfg(target_os = "linux")]
impl<F: Faces> tutti_vst3_sys::Steinberg::Linux::IRunLoopTrait for HostContext<F> {
    unsafe fn registerEventHandler(
        &self,
        handler: *mut tutti_vst3_sys::Steinberg::Linux::IEventHandler,
        fd: tutti_vst3_sys::Steinberg::Linux::FileDescriptor,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's handler, null or valid.
            unsafe { crate::ext::run_loop::register_fd(&self.host_state, &self.run, handler, fd) }
        })
    }

    unsafe fn unregisterEventHandler(
        &self,
        handler: *mut tutti_vst3_sys::Steinberg::Linux::IEventHandler,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: as above.
            unsafe { crate::ext::run_loop::unregister_fd(&self.host_state, &self.run, handler) }
        })
    }

    unsafe fn registerTimer(
        &self,
        handler: *mut tutti_vst3_sys::Steinberg::Linux::ITimerHandler,
        milliseconds: tutti_vst3_sys::Steinberg::Linux::TimerInterval,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: as above.
            unsafe {
                crate::ext::run_loop::register_timer(
                    &self.host_state,
                    &self.run,
                    handler,
                    milliseconds,
                )
            }
        })
    }

    unsafe fn unregisterTimer(
        &self,
        handler: *mut tutti_vst3_sys::Steinberg::Linux::ITimerHandler,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: as above.
            unsafe { crate::ext::run_loop::unregister_timer(&self.host_state, &self.run, handler) }
        })
    }
}

impl<F: Faces> IHostApplicationTrait for HostContext<F> {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        self.host_state
            .guarded(kResultFalse, || write_name(&self.name, name))
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            if !self.host_state.threads.is_main_context() || self.host_state.threads.is_realtime() {
                self.host_state.refuse_thread();
                if !obj.is_null() {
                    // SAFETY: non-null, the plugin's.
                    unsafe { obj.write(std::ptr::null_mut()) };
                }
                return kResultFalse;
            }
            // SAFETY: the plugin's pointers, checked inside.
            unsafe { create_instance(&Own::of(&self.host_state), cid, iid, obj) }
        })
    }
}

impl<F: Faces> IPlugInterfaceSupportTrait for HostContext<F> {
    unsafe fn isPlugInterfaceSupported(&self, iid: *const TUID) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            if iid.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: non-null, the plugin's `TUID`.
            if supported_interface(unsafe { &*iid }, self.extensions) {
                kResultOk
            } else {
                kResultFalse
            }
        })
    }
}

impl<F: Faces> IDataExchangeHandlerTrait for HostContext<F> {
    unsafe fn openQueue(
        &self,
        processor: *mut IAudioProcessor,
        block_size: uint32,
        num_blocks: uint32,
        alignment: uint32,
        user_context: uint32,
        out_id: *mut uint32,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's pointers; `open` only compares `processor` and checks `out_id`.
            unsafe {
                self.exchange.open(
                    processor,
                    block_size,
                    num_blocks,
                    alignment,
                    user_context,
                    out_id,
                )
            }
        })
    }

    unsafe fn closeQueue(&self, queue_id: uint32) -> tresult {
        self.host_state
            .guarded(kResultFalse, || self.exchange.close(queue_id))
    }

    unsafe fn lockBlock(&self, queue_id: uint32, block: *mut DataExchangeBlock) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's `block`, null or writable; `lock` checks it.
            unsafe { self.exchange.lock(queue_id, block) }
        })
    }

    unsafe fn freeBlock(
        &self,
        queue_id: uint32,
        block_id: uint32,
        send_to_controller: TBool,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            self.exchange
                .free(queue_id, block_id, send_to_controller != 0)
        })
    }
}

/// The context `setHostContext` gets: `IHostApplication` only, no per-host state.
pub(crate) struct FactoryContext {
    own: Own,
}

impl FactoryContext {
    pub(crate) fn new() -> Self {
        Self {
            own: Own::default(),
        }
    }
}

impl Class for FactoryContext {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for FactoryContext {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        self.own
            .run(kResultFalse, || write_name("tutti-vst3", name))
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        self.own.run(kResultFalse, || {
            // SAFETY: the plugin's pointers, checked inside.
            unsafe { create_instance(&self.own, cid, iid, obj) }
        })
    }
}

// ---- the component handler ----

/// Something the plugin starts and later ends, by a command each.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Span {
    /// `beginEdit` to `endEdit` of a parameter.
    Gesture(ParamId),
    /// `startGroupEdit` to `finishGroupEdit`.
    Group,
    /// `IProgress::start` to `finish`.
    Progress(u64),
}

/// Which side of a [`Span`] a command is.
enum Side {
    Start(Span),
    End(Span),
    /// A command on its own.
    Neither,
}

fn side(event: &HostEvent) -> Side {
    match *event {
        HostEvent::BeginEdit(id) => Side::Start(Span::Gesture(id)),
        HostEvent::EndEdit { id, .. } => Side::End(Span::Gesture(id)),
        HostEvent::StartGroupEdit => Side::Start(Span::Group),
        HostEvent::FinishGroupEdit => Side::End(Span::Group),
        HostEvent::ProgressStart { id, .. } => Side::Start(Span::Progress(id)),
        HostEvent::ProgressFinish { id } => Side::End(Span::Progress(id)),
        _ => Side::Neither,
    }
}

/// An edited value not yet taken.
#[derive(Clone, Copy)]
struct Edited {
    value: f64,
    /// The take gives it once [`Raised::reads`] has reached this. An edit from another thread of the plugin's waits
    /// for one more read, so the commands before it can have been read.
    after: u64,
}

/// The commands and edits a plugin gave the component handler, from any thread, until they are taken.
pub(crate) struct Raised {
    commands: VecDeque<HostEvent>,
    /// The commands the queue takes: a command past it is lost (`0` loses every one), but for the end of a span whose
    /// start it took.
    command_limit: usize,
    /// The spans started and not ended, and whether the queue took the start.
    open: HashMap<Span, bool>,
    /// The edit carrier: the latest value per parameter id the table has a slot for.
    edit_ids: Vec<u32>,
    edit_values: Vec<Option<Edited>>,
    edit_limit: usize,
    /// The ids whose slot holds a value, each once: what a take visits. It has room for `edit_limit` of them.
    edited: Vec<u32>,
    /// How often the app has read commands or edits.
    reads: u64,
}

impl Raised {
    /// Room for `commands`, and for the edits of `slack` parameters until [`reset_edit_ids`](Self::reset_edit_ids).
    fn new(commands: usize, slack: usize) -> Self {
        Self {
            commands: VecDeque::with_capacity(commands),
            command_limit: commands,
            open: HashMap::new(),
            edit_ids: Vec::with_capacity(slack),
            edit_values: Vec::with_capacity(slack),
            edit_limit: slack,
            edited: Vec::with_capacity(slack),
            reads: 0,
        }
    }

    /// Replaces the edit carrier's table with `ids`, sorted, and `slack` spare slots.
    pub(crate) fn reset_edit_ids(&mut self, host_state: &HostState, ids: &[u32], slack: usize) {
        let limit = ids.len() + slack;
        let mut table = Vec::with_capacity(limit);
        table.extend_from_slice(ids);
        let mut values = Vec::with_capacity(limit);
        values.resize(table.len(), None);
        self.edit_ids = table;
        self.edit_values = values;
        self.edit_limit = limit;
        self.edited = Vec::with_capacity(limit);
        self.flag(host_state);
    }

    /// Records whether anything is queued, after a change.
    fn flag(&self, host_state: &HostState) {
        host_state
            .notices
            .set_queued(!self.commands.is_empty() || !self.edited.is_empty());
    }

    /// Queues `event`, or counts it lost. The end of a span goes the way of its start: taken past the limit when the
    /// queue took the start, lost when it lost it.
    fn push(&mut self, host_state: &HostState, event: HostEvent) {
        let room = self.commands.len() < self.command_limit;
        let takes = match side(&event) {
            Side::Start(span) => {
                let taken = self.open.entry(span).or_default();
                *taken |= room;
                room
            }
            Side::End(span) => self.open.remove(&span).unwrap_or(room),
            Side::Neither => room,
        };
        if takes {
            self.commands.push_back(event);
            self.flag(host_state);
        } else {
            host_state.lost.commands.add(Losses::lost(1));
        }
    }

    /// Records an edit of `id`; `false`, counted, for a value out of range or an id the carrier has no slot for.
    fn edit(&mut self, host_state: &HostState, id: u32, value: f64) -> bool {
        let in_range = (0.0..=1.0).contains(&value);
        let edited = Some(Edited {
            value,
            after: self.reads + u64::from(!host_state.threads.main.is_current()),
        });
        let first = match self.edit_ids.binary_search(&id) {
            Ok(at) if in_range => std::mem::replace(&mut self.edit_values[at], edited).is_none(),
            Err(at) if in_range && self.edit_ids.len() < self.edit_limit => {
                self.edit_ids.insert(at, id);
                self.edit_values.insert(at, edited);
                true
            }
            _ => {
                host_state.lost.edits.add(Losses::refused(1));
                return false;
            }
        };
        if first {
            self.edited.push(id);
            self.flag(host_state);
        }
        true
    }

    /// The value of `id` not yet taken.
    fn last(&self, id: u32) -> Option<f64> {
        let at = self.edit_ids.binary_search(&id).ok()?;
        self.edit_values[at].map(|edited| edited.value)
    }

    /// The oldest queued command, removed from the queue.
    pub(crate) fn pop_command(&mut self, host_state: &HostState) -> Option<HostEvent> {
        self.reads += 1;
        let command = self.commands.pop_front();
        self.flag(host_state);
        command
    }

    /// The ready edits since the last take, as `(id, value)` in id order, cleared. The others wait for the commands
    /// before them, which the next [`pop_command`](Self::pop_command) gives.
    pub(crate) fn take_edits(&mut self, host_state: &HostState) -> Vec<(u32, f64)> {
        let mut out = Vec::with_capacity(self.edited.len());
        self.edited.sort_unstable();
        self.edited.retain(|&id| {
            let Ok(at) = self.edit_ids.binary_search(&id) else {
                return false;
            };
            match self.edit_values[at].take_if(|edited| edited.after <= self.reads) {
                Some(edited) => {
                    out.push((id, edited.value));
                    false
                }
                None => true,
            }
        });
        self.reads += 1;
        self.flag(host_state);
        out
    }
}

/// What only the main thread touches of a handler.
pub(crate) struct MainState {
    /// The parameter the app's own `set_value` is setting, while it runs: a `performEdit` of that parameter then
    /// is the controller echoing it. An edit of another parameter (a dependent one the controller moved) is
    /// the plugin's own and is recorded.
    pub(crate) setting: Cell<Option<u32>>,
    next_progress: u64,
    /// The address of the view the instance has, 0 for none: `createContextMenu` names it.
    pub(crate) view: usize,
    /// The app's answer to `createContextMenu`, when it gave one.
    pub(crate) menu_host: Option<MenuHost>,
    /// The menus lent to the plugin.
    pub(crate) menus: crate::menu::Registry,
}

impl MainState {
    pub(crate) fn new() -> Self {
        Self {
            setting: Cell::new(None),
            next_progress: 1,
            view: 0,
            menu_host: None,
            menus: crate::menu::Registry::default(),
        }
    }
}

pub(crate) struct Handler {
    host_state: Arc<HostState>,
    extensions: HostExtensions,
    pub(crate) state: Arc<MainCell<MainState>>,
    pub(crate) raised: Mutex<Raised>,
}

impl Handler {
    pub(crate) fn new(
        host_state: Arc<HostState>,
        extensions: HostExtensions,
        state: Arc<MainCell<MainState>>,
        commands: usize,
        slack: usize,
    ) -> Self {
        Self {
            host_state,
            extensions,
            state,
            raised: Mutex::new_initialized(Raised::new(commands, slack)),
        }
    }

    /// Runs `f` on the main-only state under the guard, and wakes the app when it answers `kResultOk`; `refusal` when
    /// it cannot run. The wake runs inside too, so that a plugin the app drops from it is not torn down under its call.
    fn on_main(&self, refusal: tresult, f: impl FnOnce(&mut MainState) -> tresult) -> tresult {
        self.host_state.guarded(refusal, || {
            self.state
                .with(&self.host_state, |st| self.woken(f(st)))
                .unwrap_or(refusal)
        })
    }

    /// Runs `f` under the guard on any thread but a realtime one. The header asks for the UI thread, and a JUCE plugin
    /// with no editor open on Linux calls from a thread it runs its messages on.
    fn off_realtime(&self, f: impl FnOnce() -> tresult) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            if self.host_state.threads.is_realtime() {
                self.host_state.refuse_thread();
                return kResultFalse;
            }
            f()
        })
    }

    /// Runs `f` on what the plugin raised, from any thread but a realtime one, and wakes the app when it answers `kResultOk`.
    fn record(&self, f: impl FnOnce(&mut Raised) -> tresult) -> tresult {
        self.off_realtime(|| {
            if self.host_state.threads.main.is_current() {
                return self.on_main(kResultFalse, |_| f(&mut self.raised.lock()));
            }
            let answer = f(&mut self.raised.lock());
            self.woken(answer)
        })
    }

    /// Queues `event`, from any thread but a realtime one.
    fn command(&self, event: HostEvent) -> tresult {
        self.record(|raised| {
            raised.push(&self.host_state, event);
            kResultOk
        })
    }

    /// Raises `bits`, from any thread but a realtime one.
    fn raise(&self, word: Word, bits: u32) -> tresult {
        let raise = || {
            self.wake(self.host_state.notices.raise_bits(word, bits));
            kResultOk
        };
        self.off_realtime(|| {
            if self.host_state.threads.main.is_current() {
                // Inside the state for the wake, as `on_main`.
                return self
                    .state
                    .with(&self.host_state, |_| raise())
                    .unwrap_or(kResultFalse);
            }
            raise()
        })
    }

    /// `answer`, after a wake when it is `kResultOk`.
    fn woken(&self, answer: tresult) -> tresult {
        if answer == kResultOk {
            self.wake(self.host_state.notices.wake_due());
        }
        answer
    }

    fn offered(&self, flag: HostExtensions) -> bool {
        self.extensions.contains(flag)
    }

    /// Whether the app is setting `id` right now, on this thread.
    fn is_setting(&self, id: u32) -> bool {
        self.host_state.threads.is_main_context()
            && self.state.with(&self.host_state, |st| st.setting.get()) == Some(Some(id))
    }

    fn wake(&self, due: bool) {
        if due {
            self.host_state.notify();
        }
    }
}

impl Class for Handler {
    type Interfaces = (
        IComponentHandler,
        IComponentHandler2,
        IComponentHandler3,
        IComponentHandlerBusActivation,
        IProgress,
        IComponentHandlerSystemTime,
        IUnitHandler,
        IUnitHandler2,
    );
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        match param_id(id) {
            Some(id) => self.command(HostEvent::BeginEdit(id)),
            None => kInvalidArgument,
        }
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if param_id(id).is_none() {
            return kInvalidArgument;
        }
        if self.is_setting(id) {
            // The controller echoing the app's own `set_value`: not an edit, so nothing is lost.
            return kResultOk;
        }
        self.record(|raised| {
            if raised.edit(&self.host_state, id, value) {
                kResultOk
            } else {
                kInvalidArgument
            }
        })
    }

    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        let Some(pid) = param_id(id) else {
            return kInvalidArgument;
        };
        self.record(|raised| {
            let last = raised.last(id).and_then(Normalized::new);
            raised.push(&self.host_state, HostEvent::EndEdit { id: pid, last });
            kResultOk
        })
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.raise(
            Word::Restart,
            RestartFlags::from_bits_retain(flags as u32).bits(),
        )
    }
}

impl IComponentHandler2Trait for Handler {
    unsafe fn setDirty(&self, state: TBool) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        if state == 0 {
            return kResultOk;
        }
        self.raise(Word::Changed, Changed::STATE_DIRTY.bits())
    }

    unsafe fn requestOpenEditor(&self, name: FIDString) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        self.off_realtime(|| {
            let name = if name.is_null() {
                "editor".to_owned()
            } else {
                // SAFETY: non-null, NUL-terminated by the header's contract.
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned()
            };
            self.command(HostEvent::OpenEditor { name })
        })
    }

    unsafe fn startGroupEdit(&self) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        self.command(HostEvent::StartGroupEdit)
    }

    unsafe fn finishGroupEdit(&self) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        self.command(HostEvent::FinishGroupEdit)
    }
}

impl IComponentHandler3Trait for Handler {
    unsafe fn createContextMenu(
        &self,
        view: *mut IPlugView,
        param: *const ParamID,
    ) -> *mut tutti_vst3_sys::Steinberg::Vst::IContextMenu {
        self.host_state.guarded(std::ptr::null_mut(), || {
            if !self
                .extensions
                .contains(HostExtensions::COMPONENT_HANDLER_3)
            {
                return std::ptr::null_mut();
            }
            let param = if param.is_null() {
                None
            } else {
                // SAFETY: non-null, the plugin's id.
                match param_id(unsafe { *param }) {
                    Some(id) => Some(id),
                    None => return std::ptr::null_mut(),
                }
            };
            let host_state = &self.host_state;
            self.state
                .with(host_state, |s| {
                    // Only the view the binding made may ask (or the whole instance, with a null view).
                    if !view.is_null() && view as usize != s.view {
                        return std::ptr::null_mut();
                    }
                    let Some(host) = s.menu_host.clone() else {
                        return std::ptr::null_mut();
                    };
                    let Ok(mut host) = host.try_borrow_mut() else {
                        host_state.refused.busy.add(1);
                        return std::ptr::null_mut();
                    };
                    let Some(builder) = host.create_menu(host_state.id, param) else {
                        return std::ptr::null_mut();
                    };
                    drop(host);
                    s.menus.make(
                        host_state,
                        host_state.threads.main,
                        Arc::downgrade(&self.state),
                        crate::menu::MenuState::new(host_state, builder),
                    )
                })
                .unwrap_or(std::ptr::null_mut())
        })
    }
}

impl IComponentHandlerBusActivationTrait for Handler {
    unsafe fn requestBusActivation(
        &self,
        media: i32,
        dir: i32,
        index: int32,
        state: TBool,
    ) -> tresult {
        if !self.offered(HostExtensions::BUS_ACTIVATION) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            let media = match media {
                0 => MediaType::Audio,
                1 => MediaType::Event,
                _ => return kInvalidArgument,
            };
            let direction = match dir {
                0 => Direction::Input,
                1 => Direction::Output,
                _ => return kInvalidArgument,
            };
            let Ok(index) = usize::try_from(index) else {
                return kInvalidArgument;
            };
            self.raised.lock().push(
                &self.host_state,
                HostEvent::RequestBusActivation {
                    media,
                    direction,
                    index,
                    state: state != 0,
                },
            );
            kResultOk
        })
    }
}

impl IProgressTrait for Handler {
    unsafe fn start(&self, kind: uint32, text: *const tchar, out_id: *mut u64) -> tresult {
        if !self.offered(HostExtensions::PROGRESS) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |st| {
            if out_id.is_null() {
                return kInvalidArgument;
            }
            let description = if text.is_null() {
                None
            } else {
                let mut units = Vec::new();
                let mut at = 0;
                // SAFETY: NUL-terminated by the header's contract.
                unsafe {
                    while *text.add(at) != 0 {
                        units.push(*text.add(at));
                        at += 1;
                    }
                }
                match crate::text::utf16(&units) {
                    Some(s) => Some(s),
                    None => return kInvalidArgument,
                }
            };
            let id = st.next_progress;
            st.next_progress += 1;
            let kind = ProgressKind::from(kind);
            // SAFETY: non-null, the plugin's.
            unsafe { out_id.write(id) };
            self.raised.lock().push(
                &self.host_state,
                HostEvent::ProgressStart {
                    id,
                    kind,
                    text: description,
                },
            );
            kResultOk
        })
    }

    unsafe fn update(&self, id: u64, value: ParamValue) -> tresult {
        if !self.offered(HostExtensions::PROGRESS) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| match Normalized::new(value) {
            Some(value) => {
                self.raised
                    .lock()
                    .push(&self.host_state, HostEvent::ProgressUpdate { id, value });
                kResultOk
            }
            None => {
                self.host_state.lost.edits.add(Losses::refused(1));
                kInvalidArgument
            }
        })
    }

    unsafe fn finish(&self, id: u64) -> tresult {
        if !self.offered(HostExtensions::PROGRESS) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            self.raised
                .lock()
                .push(&self.host_state, HostEvent::ProgressFinish { id });
            kResultOk
        })
    }
}

impl IComponentHandlerSystemTimeTrait for Handler {
    unsafe fn getSystemTime(&self, out: *mut int64) -> tresult {
        if !self.offered(HostExtensions::SYSTEM_TIME) {
            return kNotImplemented;
        }
        self.host_state.guarded(kResultFalse, || {
            if !self.host_state.threads.is_main_context() {
                self.host_state.refuse_thread();
                return kResultFalse;
            }
            if out.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: non-null, the plugin's.
            unsafe { out.write(system_time()) };
            kResultOk
        })
    }
}

impl IUnitHandlerTrait for Handler {
    unsafe fn notifyUnitSelection(&self, unit: UnitID) -> tresult {
        if !self.offered(HostExtensions::UNIT_HANDLER) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| match UnitId::new(unit) {
            Some(unit) => {
                let due = self.host_state.notices.store_unit(unit);
                self.wake(due);
                kResultOk
            }
            None => kInvalidArgument,
        })
    }

    unsafe fn notifyProgramListChange(&self, list: int32, program: int32) -> tresult {
        if !self.offered(HostExtensions::UNIT_HANDLER) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            let Some(list) = ProgramListId::new(list) else {
                return kInvalidArgument;
            };
            let program = match program {
                -1 => None,
                n => match u32::try_from(n) {
                    Ok(n) => Some(n),
                    Err(_) => return kInvalidArgument,
                },
            };
            self.raised.lock().push(
                &self.host_state,
                HostEvent::ProgramListChange { list, program },
            );
            let due = self
                .host_state
                .notices
                .raise_bits(Word::Changed, Changed::PROGRAM_LIST.bits());
            self.wake(due);
            kResultOk
        })
    }
}

impl IUnitHandler2Trait for Handler {
    unsafe fn notifyUnitByBusChange(&self) -> tresult {
        if !self.offered(HostExtensions::UNIT_HANDLER) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            let due = self
                .host_state
                .notices
                .raise_bits(Word::Changed, Changed::UNIT_BY_BUS.bits());
            self.wake(due);
            kResultOk
        })
    }
}

// ---- the connection proxy ----

struct ProxyState {
    src: ComPtr<IConnectionPoint>,
    dst: Option<ComPtr<IConnectionPoint>>,
}

/// Sits between the two components: the plugin sees the proxy, never the other component, so the binding can
/// refuse a message from the wrong thread.
pub(crate) struct ConnectionProxy {
    host_state: Arc<HostState>,
    state: MainCell<ProxyState>,
}

impl ConnectionProxy {
    pub(crate) fn new(
        main: MainThreadId,
        host_state: Arc<HostState>,
        src: ComPtr<IConnectionPoint>,
    ) -> ComWrapper<ConnectionProxy> {
        ComWrapper::new(ConnectionProxy {
            state: MainCell::new(main, ProxyState { src, dst: None }),
            host_state,
        })
    }

    /// The SDK's `ConnectionProxy::connect`: the destination is stored before `src.connect(this)`, and cleared
    /// when `src` does not answer `kResultTrue`.
    pub(crate) fn link(
        &self,
        this: *mut IConnectionPoint,
        other: ComPtr<IConnectionPoint>,
        main: MainThreadMarker,
    ) -> tresult {
        let _ = main;
        // The destination is stored before `src.connect(this)`, and the cell is released before the call: a
        // plugin whose `connect` answers through this proxy (the SDK's own does) finds it free.
        let Some(src) = self.state.with(&self.host_state, |s| {
            if s.dst.is_some() {
                return None;
            }
            s.dst = Some(other);
            Some(s.src.clone())
        }) else {
            return kResultFalse;
        };
        let Some(src) = src else {
            return kResultFalse;
        };
        // SAFETY: `this` is the proxy's own live face; `src` is the plugin's connection point.
        let r = unsafe { src.connect(this) };
        if read(r) != Reading::Ok {
            let _ = self.state.with(&self.host_state, |s| s.dst = None);
        }
        r
    }

    /// Disconnects: the destination cleared, then `src.disconnect(this)` with the cell free.
    pub(crate) fn unlink(&self, this: *mut IConnectionPoint) {
        let src = self
            .state
            .with(&self.host_state, |s| s.dst.take().map(|_| s.src.clone()))
            .flatten();
        if let Some(src) = src {
            // SAFETY: as in `link`.
            unsafe { src.disconnect(this) };
        }
    }

    pub(crate) fn release_main(&self, main: MainThreadMarker) {
        drop(self.state.take(main));
    }
}

impl Class for ConnectionProxy {
    type Interfaces = (IConnectionPoint,);
}

impl IConnectionPointTrait for ConnectionProxy {
    unsafe fn connect(&self, _other: *mut IConnectionPoint) -> tresult {
        kResultFalse
    }

    unsafe fn disconnect(&self, _other: *mut IConnectionPoint) -> tresult {
        kResultFalse
    }

    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // The destination is cloned out of the cell and the cell released before the call: a plugin that
            // answers from inside its `notify` through this proxy finds it free.
            let Some(Some(dst)) = self.state.with(&self.host_state, |s| s.dst.clone()) else {
                return kResultFalse;
            };
            // SAFETY: `message` is the plugin's, valid for the call.
            unsafe { dst.notify(message) }
        })
    }
}

//! The editor view: an `IPlugView` (with `IPlugViewContentScaleSupport` and `IParameterFinder` by script)
//! the controllers' `createView("editor")` answers when [`view_ext::VIEW`] is set, the frame the host gave
//! it, and the calls the plugin makes on the host's frame, run loop and context menu when a test asks
//! ([`view_call`]).
//!
//! The view has its own script words, apart from [`ext`](crate::ext) and [`fault`](mod@crate::fault):
//! [`tutti_test_set_view_exts`](crate::tutti_test_set_view_exts) and
//! [`tutti_test_set_view_fault`](crate::tutti_test_set_view_fault). Every call of the three interfaces is a
//! record ([`kind::VIEW_CREATE`] and its siblings) made on the calling thread.
//!
//! The view's size starts as left 0, top 0, right 400, bottom 300. The plugin never dereferences the parent
//! handle `attached` receives.

use std::ffi::{CStr, c_void};
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use tutti_vst3_sys::Steinberg::Vst::{IParameterFinder, IParameterFinderTrait, ParamID};
use tutti_vst3_sys::Steinberg::{
    FIDString, FUnknown, IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewContentScaleSupport,
    IPlugViewContentScaleSupportTrait, IPlugViewTrait, IWaylandFrame, Linux::IRunLoop, ViewRect,
    kInvalidArgument, kResultFalse, kResultOk, kResultTrue, tresult,
};
use tutti_vst3_sys::{Class, ComRef, Guid, Interface, Wrapper};

use crate::com::{Gate, Held, Obj, Own, bytes_tuid, create as com_create, raw_query, raw_release};
use crate::ids::UNKNOWN_CLASS;
use crate::record::{Record, kind, make, push, push_record, push_text};
use crate::state::BAD_TRESULT;

/// Bits of `tutti_test_set_view_exts`: the view's optional interfaces and modes. Read when the view's
/// `queryInterface` or the call itself is made. The default is none.
pub mod view_ext {
    /// The controllers' `createView("editor")` answers a view (else it answers null).
    pub const VIEW: u32 = 1;
    /// The view answers `IPlugViewContentScaleSupport`.
    pub const SCALE: u32 = 2;
    /// The view answers `IParameterFinder`.
    pub const FINDER: u32 = 4;
    /// `canResize` answers `kResultTrue` (else `kResultFalse`).
    pub const RESIZABLE: u32 = 8;
    /// `checkSizeConstraint` clamps the width into 200 to 800 and the height into 100 to 600 and answers
    /// `kResultTrue` (else it answers `kResultFalse` and leaves the rect alone).
    pub const CONSTRAINT: u32 = 16;
}

/// Bits of `tutti_test_set_view_fault`: answers and behaviours that break a rule. All are off by default.
pub mod view_fault {
    /// `getSize` answers `kResultOk` with a rect whose right is less than its left.
    pub const SIZE_NEGATIVE: u64 = 1;
    /// With [`view_ext::CONSTRAINT`](super::view_ext::CONSTRAINT), `checkSizeConstraint` writes a rect whose
    /// bottom is less than its top and answers `kResultOk`.
    pub const CONSTRAINT_NEGATIVE: u64 = 1 << 1;
    /// `findParameter` answers `kResultOk` with the id 0x8000000B (above `0x7FFFFFFF`) for every position.
    pub const FINDER_ID_HIGH: u64 = 1 << 2;
    /// `attached` answers `kResultFalse` (the view is attached all the same).
    pub const ATTACHED_FALSE: u64 = 1 << 3;
    /// `attached` answers [`BAD_TRESULT`](crate::BAD_TRESULT).
    pub const ATTACHED_BAD_TRESULT: u64 = 1 << 4;
    /// `onSize` answers `kResultFalse` (it stores the size all the same).
    pub const ON_SIZE_FALSE: u64 = 1 << 5;
    /// `onSize` answers [`BAD_TRESULT`](crate::BAD_TRESULT) (it stores the size all the same).
    pub const ON_SIZE_BAD_TRESULT: u64 = 1 << 6;
    /// `isPlatformTypeSupported` answers `kResultFalse` for every type.
    pub const NO_PLATFORM: u64 = 1 << 7;
    /// Inside `attached`, the view calls the frame's `resizeView(this, {0, 0, 640, 480})` once.
    pub const RESIZE_IN_ATTACHED: u64 = 1 << 8;
    /// Inside `onSize`, the view calls the frame's `resizeView(this, {0, 0, w + 16, h + 16})` (`w` and `h` the
    /// size it was given) once; an `onSize` the host makes from inside that call does not call it again.
    pub const RESIZE_IN_ON_SIZE: u64 = 1 << 9;
    /// A `setFrame(null)` keeps the frame the plugin held (and its reference); `view_call::RESIZE_VIEW` can
    /// call it later.
    pub const KEEP_FRAME: u64 = 1 << 10;
    /// `setContentScaleFactor` answers `kResultFalse`.
    pub const SCALE_NOT_HANDLED: u64 = 1 << 11;
    /// Linux only: the `onTimer` of every slot unregisters its own timer registration through the run loop it
    /// was registered with.
    pub const RL_TIMER_UNREGISTER_SELF: u64 = 1 << 12;
    /// Linux only: the `onTimer` of slot 0 unregisters slot 1's timer.
    pub const RL_TIMER_UNREGISTER_OTHER: u64 = 1 << 13;
    /// Linux only: the `onFDIsSet` of slot 0 unregisters the timers of slots 0 and 1.
    pub const RL_FD_UNREGISTER_TIMERS: u64 = 1 << 14;
    /// Linux only: the `onTimer` of slot 0 registers slot 2's timer with 10 ms (through slot 0's run loop; not
    /// if slot 2's timer is registered).
    pub const RL_TIMER_REGISTER_IN_CALLBACK: u64 = 1 << 15;
    /// Linux only: `removed` does not unregister the timers and descriptors the view registered (it drops the
    /// plugin's own references to the handlers, so the host must release them at the view's end).
    pub const RL_KEEP_ON_REMOVED: u64 = 1 << 16;
    /// Linux only: the component, while it is released, registers a timer (slot 0, 20 ms) on the host
    /// context's run loop and records the answer as a `VIEW_RUN_LOOP` record (`a` 1, `c` the source 1, `y`
    /// the `tresult`). A registration the host took is unregistered at once.
    pub const RL_REGISTER_ON_RELEASE: u64 = 1 << 17;
    /// `terminate` reads `getItemCount()` of the menu `MENU_CREATE` kept and records it as a `VIEW_CALL` record
    /// of the kind 1000 (`b` the count; 0 when the host has ended the menu).
    pub const MENU_COUNT_ON_TERMINATE: u64 = 1 << 18;
    /// The menu target's `executeMenuItem` answers `kResultFalse`.
    pub const MENU_TARGET_FAILS: u64 = 1 << 19;
    /// The menu target's `executeMenuItem` asks for another menu (as `MENU_CREATE`), adds the item of the next
    /// tag to it, pops it up and releases it.
    pub const MENU_TARGET_OPENS_MENU: u64 = 1 << 20;
}

/// The kinds of `tutti_test_view_call`, which run on the calling thread. Every call answers its `tresult`
/// (or a count, or one of the codes below) and is recorded as a [`kind::VIEW_CALL`]: `a` the kind, `b` the
/// answer, and `c`, `x`, `y` as stated on each kind.
///
/// "The view" is the view most recently created (its address is kept after it is destroyed, and the plugin
/// never dereferences it); "the frame" is the one `setFrame` last gave (or kept, under
/// [`view_fault::KEEP_FRAME`]). A frame call made here also records a
/// [`kind::VIEW_FRAME_CALL`] (origin 2).
pub mod view_call {
    /// `frame.resizeView(view, &{0, 0, a, b})`. `c` of the record: `a`; `x`: `b`; `y`: 0.
    pub const RESIZE_VIEW: u32 = 1;
    /// `frame.resizeView(view, &{c, 0, c + a, b})`. Record: `c` `a`, `x` `b`, `y` `c`.
    pub const RESIZE_VIEW_RECT: u32 = 2;
    /// `frame.resizeView(null, &{0, 0, a, b})`. Record as [`RESIZE_VIEW`]. Needs no view.
    pub const RESIZE_VIEW_NULL_VIEW: u32 = 3;
    /// `frame.resizeView(<a pointer that is not the view: the frame's own>, &{0, 0, a, b})`. Record as
    /// [`RESIZE_VIEW`]. Needs no view.
    pub const RESIZE_VIEW_FOREIGN_VIEW: u32 = 4;
    /// `frame.resizeView(view, null)`. Record: `c` 0, `x` 0, `y` 0.
    pub const RESIZE_VIEW_NULL_RECT: u32 = 5;
    /// `frame.queryInterface(id)` for `a`: 0 `FUnknown`, 1 `IPlugFrame`, 2 `Linux::IRunLoop`, 3
    /// `IWaylandFrame`, 4 an id no host has (anything else is `BAD_KIND`). The answer is the `tresult`;
    /// the record's `c` is 1 if the pointer written was non-null (it is released), `x` 1 if `*obj` was null
    /// afterwards, `y` `a`.
    pub const QUERY_FRAME: u32 = 6;

    /// Linux only (else `BAD_KIND`): `queryInterface(IRunLoop)` on the source `b` (0 the frame, 1 the host
    /// context the controller was given at `initialize`); answers the `tresult`. Record: `c` 1 if the pointer
    /// written was non-null (released), `x` 1 if `*obj` was null afterwards, `y` the source. The slots
    /// 0 to 3 of the calls below each have a timer handler and an event handler of the plugin (COM objects
    /// that count in `Counts::view_objects_alive`); a slot outside 0 to 3 or a source other than 0 or 1 is
    /// `BAD_KIND`. A source without the interface answers `kNoInterface`.
    pub const RL_QUERY: u32 = 10;
    /// Linux only: `registerTimer(timer handler of slot c, a milliseconds)` on the run loop of source `b`.
    /// The plugin keeps a reference to the handler while it is registered. Record: `c` the slot, `x` `a`,
    /// `y` the source.
    pub const RL_REGISTER_TIMER: u32 = 11;
    /// Linux only: `unregisterTimer(timer handler of slot c)` on the run loop of source `b`; the plugin
    /// drops its reference after the call. Record: `c` the slot, `x` 0, `y` the source.
    pub const RL_UNREGISTER_TIMER: u32 = 12;
    /// Linux only: `registerEventHandler(event handler of slot c, fd)` on the run loop of source `b`. On the
    /// slot's first use the plugin creates a `UnixStream::pair()` and registers the first end's descriptor
    /// (the plugin owns both ends). Record: `c` the slot, `x` the descriptor, `y` the source.
    pub const RL_REGISTER_FD: u32 = 13;
    /// Linux only: `unregisterEventHandler(event handler of slot c)` on the run loop of source `b`. Record:
    /// `c` the slot, `x` the slot's descriptor (-1 if none), `y` the source.
    pub const RL_UNREGISTER_FD: u32 = 14;
    /// Linux only: writes one byte to the peer end of slot `c`'s pair, which makes the registered descriptor
    /// readable. Answers `kResultOk`, or `kInvalidArgument` if the slot has no pair. Record: `c` the slot, `x`
    /// 1 if a byte was written, `y` 0.
    pub const RL_FD_WRITE: u32 = 15;

    /// `IComponentHandler3::createContextMenu(view, &a)` (`a` negative: a null parameter id pointer; no view:
    /// a null view). Keeps the menu it returns (releasing the one it kept; a null return keeps none) and
    /// answers `kResultOk`. Record: `c` 1 if the kept menu is non-null, `x` `a`, `y` 0. `NO_HANDLER` if the
    /// plugin holds no component handler, `kNoInterface` if it has no `IComponentHandler3`.
    pub const MENU_CREATE: u32 = 20;
    /// `getItemCount()` of the kept menu; answers the count. Record: `c` the count.
    pub const MENU_ITEM_COUNT: u32 = 21;
    /// `getItem(a, &item, &target)` of the kept menu, then releases the target. Answers the `tresult`. A
    /// [`kind::VIEW_MENU_ITEM`](crate::kind::VIEW_MENU_ITEM) record and its name text are made. Record: `c` the item's tag, `x` 1 if the
    /// target was non-null, `y` the item's flags.
    pub const MENU_GET_ITEM: u32 = 22;
    /// `getItem(a, ..)` and then the target's `executeMenuItem(tag)`; answers `executeMenuItem`'s `tresult`
    /// (the `getItem`'s `tresult` if it failed, `kInvalidArgument` if the target was null). Releases the
    /// target. Records as [`MENU_GET_ITEM`] (`y` is here the `getItem` `tresult`).
    pub const MENU_EXECUTE_HOST_ITEM: u32 = 23;
    /// `addItem({name "Plugin <a>", tag a, flags b}, the plugin's target)`; answers `addItem`'s `tresult`. The
    /// target is one COM object of the plugin, created on the first add; its `executeMenuItem(tag)` records
    /// [`kind::VIEW_MENU_TARGET`](crate::kind::VIEW_MENU_TARGET) and answers `kResultOk`. Record: `c` `a`, `x` `b`, `y` 0.
    pub const MENU_ADD_ITEM: u32 = 24;
    /// As [`MENU_ADD_ITEM`] (flags 0) with the name "Bad" and an unpaired surrogate (0xD800).
    pub const MENU_ADD_ITEM_BAD_NAME: u32 = 25;
    /// As [`MENU_ADD_ITEM`] (flags `b`) with a null target.
    pub const MENU_ADD_ITEM_NULL_TARGET: u32 = 26;
    /// `removeItem({name "Plugin <a>", tag a, flags 0}, the plugin's target)`; answers its `tresult`.
    pub const MENU_REMOVE_ITEM: u32 = 27;
    /// `popup(a, b)`; answers its `tresult`. Record: `c` `a`, `x` `b`.
    pub const MENU_POPUP: u32 = 28;
    /// Releases the kept menu and the plugin's reference to its target; answers `kResultOk`. Record: `c` 1 if a
    /// menu was kept.
    pub const MENU_RELEASE: u32 = 29;
    /// As `MENU_CREATE`, but the menu is kept besides the others instead of replacing the one kept (a plugin
    /// that holds every menu it was given); `MENU_RELEASE` lets all of them go. The calls on "the menu" act
    /// on the last one made by `MENU_CREATE`.
    pub const MENU_CREATE_KEEP: u32 = 30;
    /// Starts a thread of the plugin that waits for `FRAME_THREAD_GO`, then calls `resizeView` on the frame
    /// by the pointer it read now, **without a reference of its own**, over and over (at least once) until
    /// `FRAME_THREAD_JOIN`. Answers `kResultOk`. Needs a frame and a view (else `NO_FRAME`, `NO_VIEW`).
    pub const FRAME_THREAD_START: u32 = 31;
    /// Releases the thread `FRAME_THREAD_START` started (the caller waits at a barrier with it). `NO_FRAME` if
    /// none runs.
    pub const FRAME_THREAD_GO: u32 = 32;
    /// Stops the thread and joins it. Record: `c` the calls it made, `x` how many were answered with a
    /// `tresult` other than `kResultOk` and `kResultFalse`. `NO_FRAME` if none runs.
    pub const FRAME_THREAD_JOIN: u32 = 33;

    /// The plugin holds no view (none was created).
    pub const NO_VIEW: i32 = i32::MIN + 6;
    /// The plugin holds no frame.
    pub const NO_FRAME: i32 = i32::MIN + 7;
    /// The plugin holds no context menu.
    pub const NO_MENU: i32 = i32::MIN + 8;
    /// The kind is not one of these (or not on this OS), or an argument is out of range.
    pub const BAD_KIND: i32 = i32::MIN + 9;
    /// The plugin holds no component handler.
    pub const NO_HANDLER: i32 = i32::MIN + 10;
    /// The plugin holds no host context.
    pub const NO_HOST: i32 = i32::MIN + 11;
}

static EXTS: AtomicU32 = AtomicU32::new(0);
static FAULTS: AtomicU64 = AtomicU64::new(0);

/// The view objects alive (see `Counts::view_objects_alive`).
pub(crate) static OBJECTS_ALIVE: AtomicU32 = AtomicU32::new(0);

pub(crate) fn set_exts(bits: u32) {
    EXTS.store(bits, Ordering::SeqCst);
}

pub(crate) fn set_faults(bits: u64) {
    FAULTS.store(bits, Ordering::SeqCst);
}

/// Undoes the view's script words.
pub(crate) fn reset() {
    set_exts(0);
    set_faults(0);
}

pub(crate) fn ext_on(bit: u32) -> bool {
    EXTS.load(Ordering::Relaxed) & bit != 0
}

pub(crate) fn fault(bit: u64) -> bool {
    FAULTS.load(Ordering::Relaxed) & bit != 0
}

/// Counts one view object alive for as long as it lives.
pub(crate) struct Alive;

impl Alive {
    pub(crate) fn new() -> Alive {
        OBJECTS_ALIVE.fetch_add(1, Ordering::SeqCst);
        Alive
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        OBJECTS_ALIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The frame the host gave (a reference of the plugin's own).
static FRAME: Mutex<Option<Held<IPlugFrame>>> = Mutex::new(None);
/// The address of the view most recently created (0 if none); never dereferenced.
static LAST_VIEW: AtomicU64 = AtomicU64::new(0);

pub(crate) fn frame() -> Option<tutti_vst3_sys::ComPtr<IPlugFrame>> {
    FRAME
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|h| h.0.clone())
}

pub(crate) fn last_view_ptr() -> *mut IPlugView {
    LAST_VIEW.load(Ordering::SeqCst) as usize as *mut IPlugView
}

/// The platform index of a `type` string: 0 `HWND`, 1 `NSView`, 2 `X11EmbedWindowID`, 3
/// `WaylandSurfaceID`, 4 `HIView`, 5 `UIView`, -1 any other, -2 null.
unsafe fn platform_index(t: FIDString) -> i64 {
    if t.is_null() {
        return -2;
    }
    match CStr::from_ptr(t).to_bytes() {
        b"HWND" => 0,
        b"NSView" => 1,
        b"X11EmbedWindowID" => 2,
        b"WaylandSurfaceID" => 3,
        b"HIView" => 4,
        b"UIView" => 5,
        _ => -1,
    }
}

/// `createView(name)` of the controllers: a new view for `"editor"` when [`view_ext::VIEW`] is set, else null.
pub(crate) unsafe fn create(name: FIDString) -> *mut IPlugView {
    if !ext_on(view_ext::VIEW) {
        return std::ptr::null_mut();
    }
    let text: Vec<u16> = if name.is_null() {
        Vec::new()
    } else {
        CStr::from_ptr(name)
            .to_bytes()
            .iter()
            .map(|&b| u16::from(b))
            .collect()
    };
    let editor = !name.is_null() && CStr::from_ptr(name).to_bytes() == b"editor";
    let view = if editor {
        let p = com_create(View::new()) as *mut IPlugView;
        LAST_VIEW.store(p as usize as u64, Ordering::SeqCst);
        p
    } else {
        std::ptr::null_mut()
    };
    push(
        kind::VIEW_CREATE,
        i64::from(editor),
        i64::from(!view.is_null()),
        0,
        0.0,
        0.0,
    );
    if !name.is_null() {
        push_text(kind::VIEW_CREATE, &text);
    }
    view
}

/// The editor view.
struct View {
    size: Mutex<[i32; 4]>,
    attached: AtomicBool,
    in_on_size: AtomicBool,
    _alive: Alive,
}

impl View {
    fn new() -> View {
        View {
            size: Mutex::new([0, 0, 400, 300]),
            attached: AtomicBool::new(false),
            in_on_size: AtomicBool::new(false),
            _alive: Alive::new(),
        }
    }

    /// The `IPlugView` pointer of this object (what `createView` returned).
    fn this(&self) -> *mut IPlugView {
        // SAFETY: `self` is the data of a live object made by `create`.
        unsafe { Own::<View>::header_from_data(self as *const View as *mut View) as *mut IPlugView }
    }
}

impl Class for View {
    type Interfaces = (IPlugView, IPlugViewContentScaleSupport, IParameterFinder);
}

impl Obj for View {
    fn gate(&self, iid: &Guid) -> Gate {
        if (*iid == IPlugViewContentScaleSupport::IID && !ext_on(view_ext::SCALE))
            || (*iid == IParameterFinder::IID && !ext_on(view_ext::FINDER))
        {
            return Gate::Deny;
        }
        Gate::Normal
    }
}

/// Calls the kept frame's `resizeView(view, {0, 0, w, h})` and records it as a `VIEW_FRAME_CALL` of `origin`.
unsafe fn resize_from(view: *mut IPlugView, w: i32, h: i32, origin: i64) -> tresult {
    let Some(frame) = frame() else {
        return view_call::NO_FRAME;
    };
    let mut rect = ViewRect {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    let r = frame.resizeView(view, &mut rect);
    push(
        kind::VIEW_FRAME_CALL,
        i64::from(w),
        i64::from(h),
        i64::from(r),
        origin as f64,
        0.0,
    );
    r
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, r#type: FIDString) -> tresult {
        let idx = platform_index(r#type);
        let r = if idx == -2 {
            kInvalidArgument
        } else if (0..=2).contains(&idx) && !fault(view_fault::NO_PLATFORM) {
            kResultTrue
        } else {
            kResultFalse
        };
        push(kind::VIEW_IS_PLATFORM, idx, i64::from(r), 0, 0.0, 0.0);
        r
    }

    unsafe fn attached(&self, parent: *mut c_void, r#type: FIDString) -> tresult {
        let idx = platform_index(r#type);
        self.attached.store(true, Ordering::SeqCst);
        let r = if fault(view_fault::ATTACHED_BAD_TRESULT) {
            BAD_TRESULT
        } else if fault(view_fault::ATTACHED_FALSE) {
            kResultFalse
        } else {
            kResultOk
        };
        push(
            kind::VIEW_ATTACHED,
            idx,
            i64::from(r),
            parent as usize as i64,
            0.0,
            0.0,
        );
        if fault(view_fault::RESIZE_IN_ATTACHED) {
            resize_from(self.this(), 640, 480, 0);
        }
        r
    }

    unsafe fn removed(&self) -> tresult {
        let was = self.attached.swap(false, Ordering::SeqCst);
        push(
            kind::VIEW_REMOVED,
            i64::from(was),
            i64::from(kResultOk),
            0,
            0.0,
            0.0,
        );
        #[cfg(target_os = "linux")]
        crate::view_loop::on_removed();
        kResultOk
    }

    unsafe fn onWheel(&self, distance: f32) -> tresult {
        let r = if distance > 0.0 {
            kResultTrue
        } else {
            kResultFalse
        };
        push(
            kind::VIEW_WHEEL,
            0,
            i64::from(r),
            0,
            f64::from(distance),
            0.0,
        );
        r
    }

    unsafe fn onKeyDown(&self, key: u16, key_code: i16, modifiers: i16) -> tresult {
        let r = if key == u16::from(b'a') {
            kResultTrue
        } else {
            kResultFalse
        };
        push(
            kind::VIEW_KEY,
            i64::from(key),
            i64::from(key_code),
            i64::from(modifiers),
            0.0,
            f64::from(r),
        );
        r
    }

    unsafe fn onKeyUp(&self, key: u16, key_code: i16, modifiers: i16) -> tresult {
        push(
            kind::VIEW_KEY,
            i64::from(key),
            i64::from(key_code),
            i64::from(modifiers),
            1.0,
            f64::from(kResultTrue),
        );
        kResultTrue
    }

    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        if size.is_null() {
            return kInvalidArgument;
        }
        let [left, top, mut right, bottom] =
            *self.size.lock().unwrap_or_else(PoisonError::into_inner);
        if fault(view_fault::SIZE_NEGATIVE) {
            right = left - 10;
        }
        size.write(ViewRect {
            left,
            top,
            right,
            bottom,
        });
        push(
            kind::VIEW_GET_SIZE,
            i64::from(left),
            i64::from(top),
            i64::from(right),
            f64::from(bottom),
            f64::from(kResultOk),
        );
        kResultOk
    }

    unsafe fn onSize(&self, new_size: *mut ViewRect) -> tresult {
        if new_size.is_null() {
            push(
                kind::VIEW_ON_SIZE,
                0,
                0,
                0,
                0.0,
                f64::from(kInvalidArgument),
            );
            return kInvalidArgument;
        }
        let rect = new_size.read();
        *self.size.lock().unwrap_or_else(PoisonError::into_inner) =
            [rect.left, rect.top, rect.right, rect.bottom];
        let r = if fault(view_fault::ON_SIZE_BAD_TRESULT) {
            BAD_TRESULT
        } else if fault(view_fault::ON_SIZE_FALSE) {
            kResultFalse
        } else {
            kResultOk
        };
        push(
            kind::VIEW_ON_SIZE,
            i64::from(rect.left),
            i64::from(rect.top),
            i64::from(rect.right),
            f64::from(rect.bottom),
            f64::from(r),
        );
        if fault(view_fault::RESIZE_IN_ON_SIZE) && !self.in_on_size.swap(true, Ordering::SeqCst) {
            resize_from(
                self.this(),
                rect.right.wrapping_sub(rect.left).wrapping_add(16),
                rect.bottom.wrapping_sub(rect.top).wrapping_add(16),
                1,
            );
            self.in_on_size.store(false, Ordering::SeqCst);
        }
        r
    }

    unsafe fn onFocus(&self, state: u8) -> tresult {
        push(
            kind::VIEW_FOCUS,
            i64::from(state),
            i64::from(kResultOk),
            0,
            0.0,
            0.0,
        );
        kResultOk
    }

    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        let new = ComRef::from_raw(frame).map(|f| Held(f.to_com_ptr()));
        let non_null = new.is_some();
        let old = {
            let mut g = FRAME.lock().unwrap_or_else(PoisonError::into_inner);
            if non_null {
                std::mem::replace(&mut *g, new)
            } else if fault(view_fault::KEEP_FRAME) {
                None
            } else {
                g.take()
            }
        };
        drop(old);
        let held = FRAME
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        push(
            kind::VIEW_SET_FRAME,
            i64::from(non_null),
            i64::from(kResultOk),
            i64::from(held),
            0.0,
            0.0,
        );
        kResultOk
    }

    unsafe fn canResize(&self) -> tresult {
        let r = if ext_on(view_ext::RESIZABLE) {
            kResultTrue
        } else {
            kResultFalse
        };
        push(kind::VIEW_CAN_RESIZE, 0, i64::from(r), 0, 0.0, 0.0);
        r
    }

    unsafe fn checkSizeConstraint(&self, rect: *mut ViewRect) -> tresult {
        if rect.is_null() {
            return kInvalidArgument;
        }
        let given = rect.read();
        let r = if ext_on(view_ext::CONSTRAINT) {
            let w = given.right.wrapping_sub(given.left).clamp(200, 800);
            let h = given.bottom.wrapping_sub(given.top).clamp(100, 600);
            let bottom = if fault(view_fault::CONSTRAINT_NEGATIVE) {
                given.top - 1
            } else {
                given.top + h
            };
            rect.write(ViewRect {
                left: given.left,
                top: given.top,
                right: given.left + w,
                bottom,
            });
            kResultTrue
        } else {
            kResultFalse
        };
        push(
            kind::VIEW_CHECK_SIZE,
            i64::from(given.left),
            i64::from(given.top),
            i64::from(given.right),
            f64::from(given.bottom),
            f64::from(r),
        );
        r
    }
}

impl IPlugViewContentScaleSupportTrait for View {
    unsafe fn setContentScaleFactor(&self, factor: f32) -> tresult {
        let r = if fault(view_fault::SCALE_NOT_HANDLED) {
            kResultFalse
        } else {
            kResultTrue
        };
        push(kind::VIEW_SCALE, 0, i64::from(r), 0, f64::from(factor), 0.0);
        r
    }
}

impl IParameterFinderTrait for View {
    unsafe fn findParameter(&self, x: i32, y: i32, id: *mut ParamID) -> tresult {
        let (r, found) = if fault(view_fault::FINDER_ID_HIGH) {
            (kResultOk, Some(0x8000_000B))
        } else if x < 100 {
            (kResultOk, Some(7))
        } else if x < 200 {
            (kResultOk, Some(9))
        } else {
            (kResultFalse, None)
        };
        if let (Some(v), false) = (found, id.is_null()) {
            id.write(v);
        }
        push(
            kind::VIEW_FIND,
            i64::from(x),
            i64::from(y),
            found.map_or(0, i64::from),
            0.0,
            f64::from(r),
        );
        r
    }
}

/// What a view call answers and records.
pub(crate) struct Out {
    pub(crate) r: i32,
    pub(crate) c: i64,
    pub(crate) x: f64,
    pub(crate) y: f64,
}

pub(crate) fn out(r: i32) -> Out {
    Out {
        r,
        c: 0,
        x: 0.0,
        y: 0.0,
    }
}

/// The frame calls and the queries of the kept frame; see [`view_call`].
unsafe fn frame_call(kind_: u32, a: i64, b: i64, c: i64) -> Out {
    use view_call as k;
    let Some(frame) = frame() else {
        return out(k::NO_FRAME);
    };
    let (w, h) = (a as i32, b as i32);
    match kind_ {
        k::RESIZE_VIEW
        | k::RESIZE_VIEW_RECT
        | k::RESIZE_VIEW_NULL_VIEW
        | k::RESIZE_VIEW_FOREIGN_VIEW => {
            let view = match kind_ {
                k::RESIZE_VIEW_NULL_VIEW => std::ptr::null_mut(),
                k::RESIZE_VIEW_FOREIGN_VIEW => frame.as_ptr() as *mut IPlugView,
                _ => {
                    let v = last_view_ptr();
                    if v.is_null() {
                        return out(k::NO_VIEW);
                    }
                    v
                }
            };
            let left = if kind_ == k::RESIZE_VIEW_RECT {
                c as i32
            } else {
                0
            };
            let mut rect = ViewRect {
                left,
                top: 0,
                right: left.wrapping_add(w),
                bottom: h,
            };
            let r = frame.resizeView(view, &mut rect);
            push(
                kind::VIEW_FRAME_CALL,
                i64::from(w),
                i64::from(h),
                i64::from(r),
                2.0,
                0.0,
            );
            Out {
                r,
                c: a,
                x: b as f64,
                y: if kind_ == k::RESIZE_VIEW_RECT {
                    c as f64
                } else {
                    0.0
                },
            }
        }
        k::RESIZE_VIEW_NULL_RECT => {
            let view = last_view_ptr();
            if view.is_null() {
                return out(k::NO_VIEW);
            }
            let r = frame.resizeView(view, std::ptr::null_mut());
            push(kind::VIEW_FRAME_CALL, 0, 0, i64::from(r), 2.0, 0.0);
            out(r)
        }
        k::QUERY_FRAME => {
            let iid: [u8; 16] = match a {
                0 => bytes_of(tutti_vst3_sys::Steinberg::FUnknown_iid),
                1 => IPlugFrame::IID,
                2 => IRunLoop::IID,
                3 => IWaylandFrame::IID,
                4 => UNKNOWN_CLASS,
                _ => return out(k::BAD_KIND),
            };
            let q = raw_query(frame.as_ptr() as *mut FUnknown, &bytes_tuid(iid));
            let got = q.result == kResultOk && !q.ptr.is_null() && q.ptr as usize != 1;
            if got {
                raw_release(q.ptr);
            }
            Out {
                r: q.result,
                c: i64::from(got),
                x: f64::from(u8::from(q.null)),
                y: a as f64,
            }
        }
        _ => out(k::BAD_KIND),
    }
}

fn bytes_of(t: tutti_vst3_sys::Steinberg::TUID) -> [u8; 16] {
    t.map(|b| b as u8)
}

/// Makes the call; see [`view_call`].
pub(crate) unsafe fn call_view(kind_: u32, a: i64, b: i64, c: i64, out_rec: *mut Record) -> i32 {
    use view_call as k;
    let o = match kind_ {
        k::RESIZE_VIEW..=k::QUERY_FRAME => frame_call(kind_, a, b, c),
        k::RL_QUERY..=k::RL_FD_WRITE => run_loop_call(kind_, a, b, c),
        k::FRAME_THREAD_START..=k::FRAME_THREAD_JOIN => frame_thread_call(kind_),
        k::MENU_CREATE..=k::MENU_CREATE_KEEP => crate::view_menu::menu_call(kind_, a, b),
        _ => out(k::BAD_KIND),
    };
    let r = make(
        kind::VIEW_CALL,
        i64::from(kind_),
        i64::from(o.r),
        o.c,
        o.x,
        o.y,
    );
    push_record(r);
    if !out_rec.is_null() {
        out_rec.write(r);
    }
    o.r
}

#[cfg(target_os = "linux")]
unsafe fn run_loop_call(kind_: u32, a: i64, b: i64, c: i64) -> Out {
    crate::view_loop::run_loop_call(kind_, a, b, c)
}

#[cfg(not(target_os = "linux"))]
unsafe fn run_loop_call(_kind: u32, _a: i64, _b: i64, _c: i64) -> Out {
    out(view_call::BAD_KIND)
}

struct RaceThread {
    barrier: std::sync::Arc<std::sync::Barrier>,
    stop: std::sync::Arc<AtomicBool>,
    handle: std::thread::JoinHandle<(i64, i64)>,
}

static RACE: Mutex<Option<RaceThread>> = Mutex::new(None);

/// The thread that calls the frame while the host ends the view: see [`view_call::FRAME_THREAD_START`].
unsafe fn frame_thread_call(kind_: u32) -> Out {
    use view_call as k;
    let mut g = RACE.lock().unwrap_or_else(PoisonError::into_inner);
    match kind_ {
        k::FRAME_THREAD_START => {
            let frame = FRAME
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|h| h.0.as_ptr() as usize);
            let Some(frame) = frame else {
                return out(k::NO_FRAME);
            };
            let view = last_view_ptr() as usize;
            if view == 0 {
                return out(k::NO_VIEW);
            }
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let handle = std::thread::spawn({
                let (barrier, stop) = (barrier.clone(), stop.clone());
                move || {
                    barrier.wait();
                    let (mut calls, mut odd) = (0i64, 0i64);
                    loop {
                        // The pointer is the one `setFrame` gave, with no count of this thread's own.
                        let rect_w = 100 + (calls % 7) as i32;
                        let mut rect = ViewRect {
                            left: 0,
                            top: 0,
                            right: rect_w,
                            bottom: 50,
                        };
                        // SAFETY: the host promises the frame outlives the plugin's code; that is what is tested.
                        let r = unsafe {
                            ComRef::from_raw(frame as *mut IPlugFrame).map_or(kResultFalse, |f| {
                                f.resizeView(view as *mut IPlugView, &mut rect)
                            })
                        };
                        calls += 1;
                        if r != kResultOk && r != kResultFalse {
                            odd += 1;
                        }
                        if stop.load(Ordering::Acquire) {
                            return (calls, odd);
                        }
                    }
                }
            });
            *g = Some(RaceThread {
                barrier,
                stop,
                handle,
            });
            out(kResultOk)
        }
        k::FRAME_THREAD_GO => match g.as_ref() {
            Some(t) => {
                t.barrier.wait();
                out(kResultOk)
            }
            None => out(k::NO_FRAME),
        },
        _ => match g.take() {
            Some(t) => {
                t.stop.store(true, Ordering::Release);
                let (calls, odd) = t.handle.join().unwrap_or((-1, -1));
                Out {
                    r: kResultOk,
                    c: calls,
                    x: odd as f64,
                    y: 0.0,
                }
            }
            None => out(k::NO_FRAME),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::take;
    use tutti_vst3_sys::ComPtr;
    use tutti_vst3_sys::Steinberg::kNoInterface;

    #[test]
    fn view_answers_by_script() {
        // SAFETY: the view is the plugin's own object; every pointer passed is live for the call.
        unsafe {
            assert!(create(c"editor".as_ptr()).is_null());
            set_exts(view_ext::VIEW | view_ext::CONSTRAINT | view_ext::FINDER);
            assert!(create(c"other".as_ptr()).is_null());
            let raw = create(c"editor".as_ptr());
            assert_eq!(OBJECTS_ALIVE.load(Ordering::SeqCst), 1);
            let view = ComPtr::from_raw(raw).unwrap();
            assert!(view.cast::<IPlugViewContentScaleSupport>().is_none());
            assert!(view.cast::<IParameterFinder>().is_some());
            let mut rect = ViewRect {
                left: 5,
                top: 6,
                right: 5,
                bottom: 700,
            };
            assert_eq!(view.checkSizeConstraint(&mut rect), kResultTrue);
            assert_eq!((rect.right - rect.left, rect.bottom - rect.top), (200, 600));
            assert_eq!(view.getSize(&mut rect), kResultOk);
            assert_eq!((rect.right, rect.bottom), (400, 300));
            assert_eq!(
                view.isPlatformTypeSupported(c"HIView".as_ptr()),
                kResultFalse
            );
            assert_eq!(
                view.isPlatformTypeSupported(c"NSView".as_ptr()),
                kResultTrue
            );
            assert_eq!(view.onKeyDown(97, 0, 0), kResultTrue);
            assert_eq!(view.onKeyDown(98, 0, 0), kResultFalse);
            let finder = view.cast::<IParameterFinder>().unwrap();
            let mut id = 0;
            assert_eq!(finder.findParameter(150, 0, &mut id), kResultOk);
            assert_eq!(id, 9);
            assert_eq!(finder.findParameter(250, 0, &mut id), kResultFalse);
            assert_ne!(kNoInterface, kResultOk);
            drop(finder);
            drop(view);
            assert_eq!(OBJECTS_ALIVE.load(Ordering::SeqCst), 0);
            let mut kinds = Vec::new();
            while let Some(r) = take() {
                kinds.push(r.kind);
            }
            assert!(kinds.contains(&kind::VIEW_CREATE));
            assert!(kinds.contains(&kind::VIEW_FIND));
        }
    }
}

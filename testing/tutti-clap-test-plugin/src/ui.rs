//! The plugin's gui, context-menu, thread-pool, timer-support and posix-fd-support extensions, and the host
//! calls that go with them.
//!
//! Every answer is fixed data (see each function) except what the test sets through the `tutti_test_*`
//! functions of this module and the [`fault`] bits.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use clap_sys::ext::context_menu::{
    CLAP_CONTEXT_MENU_ITEM_BEGIN_SUBMENU, CLAP_CONTEXT_MENU_ITEM_CHECK_ENTRY,
    CLAP_CONTEXT_MENU_ITEM_END_SUBMENU, CLAP_CONTEXT_MENU_ITEM_ENTRY,
    CLAP_CONTEXT_MENU_ITEM_SEPARATOR, CLAP_CONTEXT_MENU_ITEM_TITLE,
    CLAP_CONTEXT_MENU_TARGET_KIND_GLOBAL, CLAP_CONTEXT_MENU_TARGET_KIND_PARAM,
    clap_context_menu_builder, clap_context_menu_check_entry, clap_context_menu_entry,
    clap_context_menu_item_title, clap_context_menu_submenu, clap_context_menu_target,
    clap_host_context_menu, clap_plugin_context_menu,
};
use clap_sys::ext::event_registry::clap_host_event_registry;
use clap_sys::ext::gui::{
    CLAP_WINDOW_API_X11, clap_gui_resize_hints, clap_host_gui, clap_plugin_gui, clap_window,
};
use clap_sys::ext::log::{CLAP_EXT_LOG, CLAP_LOG_WARNING, clap_host_log};
use clap_sys::ext::posix_fd_support::clap_plugin_posix_fd_support;
use clap_sys::ext::thread_pool::{clap_host_thread_pool, clap_plugin_thread_pool};
use clap_sys::ext::timer_support::{clap_host_timer_support, clap_plugin_timer_support};
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;

use super::{MODE, fault, faulty, host_ext, instance, kind, mode, op, pack, rec, record};

/// Operations of a [`kind::GUI`] record's `i[0]`.
pub mod gui_op {
    pub const IS_API_SUPPORTED: i64 = 1;
    pub const CREATE: i64 = 2;
    pub const DESTROY: i64 = 3;
    pub const SET_SCALE: i64 = 4;
    pub const GET_SIZE: i64 = 5;
    pub const CAN_RESIZE: i64 = 6;
    pub const GET_RESIZE_HINTS: i64 = 7;
    pub const ADJUST_SIZE: i64 = 8;
    pub const SET_SIZE: i64 = 9;
    pub const SET_PARENT: i64 = 10;
    pub const SET_TRANSIENT: i64 = 11;
    pub const SUGGEST_TITLE: i64 = 12;
    pub const SHOW: i64 = 13;
    pub const HIDE: i64 = 14;
    pub const GET_PREFERRED_API: i64 = 15;
}

/// The test's menu target codes (`arg` of the menu operations): 0 null, 1 global, 2 the param 7, 3 a kind
/// CLAP does not define.
pub const TARGET_NULL: i64 = 0;
pub const TARGET_GLOBAL: i64 = 1;
pub const TARGET_PARAM_7: i64 = 2;

static DESTROYS: AtomicU32 = AtomicU32::new(0);
static SET_PARENTS: AtomicU32 = AtomicU32::new(0);
static SET_TRANSIENTS: AtomicU32 = AtomicU32::new(0);
static WIDTH: AtomicU32 = AtomicU32::new(640);
static HEIGHT: AtomicU32 = AtomicU32::new(480);

/// How often a gui call ran: 0 `destroy`, 1 `set_parent`, 2 `set_transient`.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_gui_count(which: u32) -> u32 {
    match which {
        0 => DESTROYS.load(Ordering::SeqCst),
        1 => SET_PARENTS.load(Ordering::SeqCst),
        _ => SET_TRANSIENTS.load(Ordering::SeqCst),
    }
}

fn gui_record(plugin: *const clap_plugin, op: i64, args: [i64; 3], result: bool) {
    let mut r = rec(kind::GUI, unsafe { instance(plugin) }.serial);
    r.i[0] = op;
    r.i[1] = args[0];
    r.i[2] = args[1];
    r.i[3] = args[2];
    r.i[4] = i64::from(result);
    record(r);
}

unsafe fn api_name(api: *const c_char) -> i64 {
    if api.is_null() {
        -1
    } else {
        pack(unsafe { CStr::from_ptr(api) }.to_bytes())
    }
}

fn api_is(api: *const c_char, name: &CStr) -> bool {
    !api.is_null() && unsafe { CStr::from_ptr(api) } == name
}

pub(super) static GUI_EXT: clap_plugin_gui = clap_plugin_gui {
    is_api_supported: Some(gui_is_api_supported),
    get_preferred_api: Some(gui_preferred_api),
    create: Some(gui_create),
    destroy: Some(gui_destroy),
    set_scale: Some(gui_set_scale),
    get_size: Some(gui_get_size),
    can_resize: Some(gui_can_resize),
    get_resize_hints: Some(gui_resize_hints),
    adjust_size: Some(gui_adjust_size),
    set_size: Some(gui_set_size),
    set_parent: Some(gui_set_parent),
    set_transient: Some(gui_set_transient),
    suggest_title: Some(gui_suggest_title),
    show: Some(gui_show),
    hide: Some(gui_hide),
};

/// x11, win32 and cocoa, in either embedding; wayland only floating.
unsafe extern "C" fn gui_is_api_supported(
    plugin: *const clap_plugin,
    api: *const c_char,
    is_floating: bool,
) -> bool {
    let supported = api_is(api, c"x11")
        || api_is(api, c"win32")
        || api_is(api, c"cocoa")
        || (is_floating && api_is(api, c"wayland"));
    gui_record(
        plugin,
        gui_op::IS_API_SUPPORTED,
        [unsafe { api_name(api) }, i64::from(is_floating), 0],
        supported,
    );
    supported
}

static X11: &CStr = CLAP_WINDOW_API_X11;

unsafe extern "C" fn gui_preferred_api(
    plugin: *const clap_plugin,
    api: *mut *const c_char,
    is_floating: *mut bool,
) -> bool {
    unsafe {
        *api = X11.as_ptr();
        *is_floating = false;
    }
    gui_record(plugin, gui_op::GET_PREFERRED_API, [0; 3], true);
    true
}

/// Refuses an api named "nope". With [`fault::GUI_RESIZE_IN_CREATE`] it asks the host to resize from inside
/// `create`, and records the answer in `i[5]` (-1 when the host has no `clap.gui`).
unsafe extern "C" fn gui_create(
    plugin: *const clap_plugin,
    api: *const c_char,
    is_floating: bool,
) -> bool {
    let me = unsafe { instance(plugin) };
    let made = !api_is(api, c"nope");
    let mut r = rec(kind::GUI, me.serial);
    r.i[0] = gui_op::CREATE;
    r.i[1] = unsafe { api_name(api) };
    r.i[2] = i64::from(is_floating);
    r.i[4] = i64::from(made);
    r.i[5] = -1;
    if faulty(fault::GUI_RESIZE_IN_CREATE)
        && let Some(gui) = unsafe { host_ext::<clap_host_gui>(me.host, c"clap.gui") }
    {
        r.i[5] = i64::from(unsafe { (gui.request_resize.unwrap())(me.host, 10, 20) });
    }
    record(r);
    made
}

unsafe extern "C" fn gui_destroy(plugin: *const clap_plugin) {
    DESTROYS.fetch_add(1, Ordering::SeqCst);
    gui_record(plugin, gui_op::DESTROY, [0; 3], true);
    let hook = DESTROY_HOOK.load(Ordering::SeqCst);
    if !hook.is_null() {
        // SAFETY: the pointer was stored by `tutti_test_set_destroy_hook` from an `extern "C" fn()`.
        unsafe { std::mem::transmute::<*mut (), extern "C" fn()>(hook)() };
    }
}

/// The function `gui.destroy` calls after recording, if the test set one.
static DESTROY_HOOK: std::sync::atomic::AtomicPtr<()> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Makes `gui.destroy` call `hook`, on the thread that destroys the gui (null: none): the test's window to
/// act while the host is inside the plugin's destroy.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_destroy_hook(hook: Option<extern "C" fn()>) {
    DESTROY_HOOK.store(
        hook.map_or(std::ptr::null_mut(), |f| f as *mut ()),
        Ordering::SeqCst,
    );
}

/// Applies a scale up to 2.0 and ignores a larger one.
unsafe extern "C" fn gui_set_scale(plugin: *const clap_plugin, scale: f64) -> bool {
    let applied = scale <= 2.0;
    let mut r = rec(kind::GUI, unsafe { instance(plugin) }.serial);
    r.i[0] = gui_op::SET_SCALE;
    r.i[4] = i64::from(applied);
    r.f[0] = scale;
    record(r);
    applied
}

unsafe extern "C" fn gui_get_size(plugin: *const clap_plugin, w: *mut u32, h: *mut u32) -> bool {
    unsafe {
        *w = WIDTH.load(Ordering::SeqCst);
        *h = HEIGHT.load(Ordering::SeqCst);
    }
    gui_record(plugin, gui_op::GET_SIZE, [0; 3], true);
    true
}

unsafe extern "C" fn gui_can_resize(plugin: *const clap_plugin) -> bool {
    gui_record(plugin, gui_op::CAN_RESIZE, [0; 3], true);
    true
}

unsafe extern "C" fn gui_resize_hints(
    plugin: *const clap_plugin,
    hints: *mut clap_gui_resize_hints,
) -> bool {
    unsafe {
        *hints = clap_gui_resize_hints {
            can_resize_horizontally: true,
            can_resize_vertically: false,
            preserve_aspect_ratio: true,
            aspect_ratio_width: 16,
            aspect_ratio_height: 9,
        };
    }
    gui_record(plugin, gui_op::GET_RESIZE_HINTS, [0; 3], true);
    true
}

/// Rounds each side down to a multiple of 8; refuses a width of 7 (to show a `None`).
unsafe extern "C" fn gui_adjust_size(plugin: *const clap_plugin, w: *mut u32, h: *mut u32) -> bool {
    let (width, height) = unsafe { (*w, *h) };
    let ok = width != 7;
    if ok {
        unsafe {
            *w = width - width % 8;
            *h = height - height % 8;
        }
    }
    gui_record(
        plugin,
        gui_op::ADJUST_SIZE,
        [i64::from(width), i64::from(height), 0],
        ok,
    );
    ok
}

/// Refuses a width of 0.
unsafe extern "C" fn gui_set_size(plugin: *const clap_plugin, w: u32, h: u32) -> bool {
    let ok = w != 0;
    if ok {
        WIDTH.store(w, Ordering::SeqCst);
        HEIGHT.store(h, Ordering::SeqCst);
    }
    gui_record(
        plugin,
        gui_op::SET_SIZE,
        [i64::from(w), i64::from(h), 0],
        ok,
    );
    ok
}

/// Records the window's api and handle; refuses the handle 0xBAD.
unsafe fn take_window(plugin: *const clap_plugin, window: *const clap_window, op: i64) -> bool {
    let window = unsafe { &*window };
    let handle = unsafe { window.specific.ptr } as i64;
    let ok = handle != 0xBAD;
    gui_record(plugin, op, [unsafe { api_name(window.api) }, handle, 0], ok);
    ok
}

unsafe extern "C" fn gui_set_parent(
    plugin: *const clap_plugin,
    window: *const clap_window,
) -> bool {
    SET_PARENTS.fetch_add(1, Ordering::SeqCst);
    unsafe { take_window(plugin, window, gui_op::SET_PARENT) }
}

unsafe extern "C" fn gui_set_transient(
    plugin: *const clap_plugin,
    window: *const clap_window,
) -> bool {
    SET_TRANSIENTS.fetch_add(1, Ordering::SeqCst);
    unsafe { take_window(plugin, window, gui_op::SET_TRANSIENT) }
}

unsafe extern "C" fn gui_suggest_title(plugin: *const clap_plugin, title: *const c_char) {
    gui_record(
        plugin,
        gui_op::SUGGEST_TITLE,
        [unsafe { api_name(title) }, 0, 0],
        true,
    );
}

unsafe extern "C" fn gui_show(plugin: *const clap_plugin) -> bool {
    let ok = !faulty(fault::GUI_REFUSES);
    gui_record(plugin, gui_op::SHOW, [0; 3], ok);
    ok
}

unsafe extern "C" fn gui_hide(plugin: *const clap_plugin) -> bool {
    let ok = !faulty(fault::GUI_REFUSES);
    gui_record(plugin, gui_op::HIDE, [0; 3], ok);
    ok
}

// ---- context menu ---------------------------------------------------------------------------------

pub(super) static CONTEXT_MENU_EXT: clap_plugin_context_menu = clap_plugin_context_menu {
    populate: Some(menu_populate),
    perform: Some(menu_perform),
};

fn target_code(target: *const clap_context_menu_target) -> (i64, i64) {
    match unsafe { target.as_ref() } {
        None => (-1, 0),
        Some(t) => (i64::from(t.kind), i64::from(t.id)),
    }
}

/// Adds a title, an entry, a check entry, a separator, a submenu holding a disabled entry, and the submenu's
/// end; records which of the seven `add_item` calls the builder accepted (bit n for item n) and which kinds it
/// supports (bit n of `i[3]` for kind n).
unsafe extern "C" fn menu_populate(
    plugin: *const clap_plugin,
    target: *const clap_context_menu_target,
    builder: *const clap_context_menu_builder,
) -> bool {
    let serial = unsafe { instance(plugin) }.serial;
    let b = unsafe { &*builder };
    let add = |kind: u32, data: *const c_void| -> bool {
        unsafe { (b.add_item.unwrap())(builder, kind, data) }
    };
    let label_ptr = |text: &'static CStr| text.as_ptr();
    let entry_label: *const c_char = if faulty(fault::MENU_BAD_LABEL) {
        c"bad\xFF".as_ptr()
    } else {
        label_ptr(c"Open")
    };
    let title = clap_context_menu_item_title {
        title: c"Menu".as_ptr(),
        is_enabled: true,
    };
    let entry = clap_context_menu_entry {
        label: entry_label,
        is_enabled: true,
        action_id: 1,
    };
    let check = clap_context_menu_check_entry {
        label: c"Loop".as_ptr(),
        is_enabled: true,
        is_checked: true,
        action_id: 2,
    };
    let submenu = clap_context_menu_submenu {
        label: c"More".as_ptr(),
        is_enabled: true,
    };
    let disabled = clap_context_menu_entry {
        label: c"Disabled".as_ptr(),
        is_enabled: false,
        action_id: 3,
    };
    let results = [
        add(CLAP_CONTEXT_MENU_ITEM_TITLE, ptr::from_ref(&title).cast()),
        add(CLAP_CONTEXT_MENU_ITEM_ENTRY, ptr::from_ref(&entry).cast()),
        add(
            CLAP_CONTEXT_MENU_ITEM_CHECK_ENTRY,
            ptr::from_ref(&check).cast(),
        ),
        add(CLAP_CONTEXT_MENU_ITEM_SEPARATOR, ptr::null()),
        add(
            CLAP_CONTEXT_MENU_ITEM_BEGIN_SUBMENU,
            ptr::from_ref(&submenu).cast(),
        ),
        add(
            CLAP_CONTEXT_MENU_ITEM_ENTRY,
            ptr::from_ref(&disabled).cast(),
        ),
        add(CLAP_CONTEXT_MENU_ITEM_END_SUBMENU, ptr::null()),
    ];
    let accepted = results
        .iter()
        .enumerate()
        .fold(0i64, |bits, (n, ok)| bits | (i64::from(*ok) << n));
    let supported = (0..6u32).fold(0i64, |bits, kind| {
        bits | (i64::from(unsafe { (b.supports.unwrap())(builder, kind) }) << kind)
    });
    let (target_kind, target_id) = target_code(target);
    let mut r = rec(kind::MENU_POPULATED, serial);
    r.i[4] = -1;
    if faulty(fault::MENU_ADD_FROM_THREAD) {
        let (builder_address, title_address) = (builder as usize, ptr::from_ref(&title) as usize);
        r.i[4] = std::thread::spawn(move || {
            let builder = builder_address as *const clap_context_menu_builder;
            unsafe {
                ((*builder).add_item.unwrap())(
                    builder,
                    CLAP_CONTEXT_MENU_ITEM_TITLE,
                    title_address as *const c_void,
                )
            }
        })
        .join()
        .unwrap()
        .into();
    }
    r.i[0] = target_kind;
    r.i[1] = target_id;
    r.i[2] = accepted;
    r.i[3] = supported;
    record(r);
    true
}

/// Records the target and the action; refuses action 99.
unsafe extern "C" fn menu_perform(
    plugin: *const clap_plugin,
    target: *const clap_context_menu_target,
    action_id: u32,
) -> bool {
    let ok = action_id != 99;
    let (target_kind, target_id) = target_code(target);
    let mut r = rec(kind::MENU_PERFORMED, unsafe { instance(plugin) }.serial);
    r.i[0] = target_kind;
    r.i[1] = target_id;
    r.i[2] = i64::from(action_id);
    r.i[3] = i64::from(ok);
    record(r);
    ok
}

/// The plugin's builder for the host's `populate`: records every item the host adds. `ctx` is the serial.
unsafe extern "C" fn builder_add(
    builder: *const clap_context_menu_builder,
    item_kind: u32,
    data: *const c_void,
) -> bool {
    let serial = unsafe { (*builder).ctx } as usize as u32;
    let mut r = rec(kind::MENU_ITEM, serial);
    r.i[0] = i64::from(item_kind);
    unsafe {
        match item_kind {
            CLAP_CONTEXT_MENU_ITEM_ENTRY => {
                let d = &*data.cast::<clap_context_menu_entry>();
                r.i[1] = pack(CStr::from_ptr(d.label).to_bytes());
                r.i[2] = i64::from(d.is_enabled);
                r.i[4] = i64::from(d.action_id);
            }
            CLAP_CONTEXT_MENU_ITEM_CHECK_ENTRY => {
                let d = &*data.cast::<clap_context_menu_check_entry>();
                r.i[1] = pack(CStr::from_ptr(d.label).to_bytes());
                r.i[2] = i64::from(d.is_enabled);
                r.i[3] = i64::from(d.is_checked);
                r.i[4] = i64::from(d.action_id);
            }
            CLAP_CONTEXT_MENU_ITEM_BEGIN_SUBMENU => {
                let d = &*data.cast::<clap_context_menu_submenu>();
                r.i[1] = pack(CStr::from_ptr(d.label).to_bytes());
                r.i[2] = i64::from(d.is_enabled);
            }
            CLAP_CONTEXT_MENU_ITEM_TITLE => {
                let d = &*data.cast::<clap_context_menu_item_title>();
                r.i[1] = pack(CStr::from_ptr(d.title).to_bytes());
                r.i[2] = i64::from(d.is_enabled);
            }
            _ => r.i[5] = i64::from(!data.is_null()),
        }
    }
    record(r);
    true
}

/// The plugin's builder supports every kind but the title.
unsafe extern "C" fn builder_supports(_: *const clap_context_menu_builder, item_kind: u32) -> bool {
    item_kind != CLAP_CONTEXT_MENU_ITEM_TITLE
}

fn target_arg(
    code: i64,
    storage: &mut clap_context_menu_target,
) -> *const clap_context_menu_target {
    match code {
        TARGET_NULL => ptr::null(),
        // A kind CLAP does not define.
        3 => {
            *storage = clap_context_menu_target { kind: 9, id: 0 };
            storage
        }
        TARGET_GLOBAL => {
            *storage = clap_context_menu_target {
                kind: CLAP_CONTEXT_MENU_TARGET_KIND_GLOBAL,
                id: 0,
            };
            storage
        }
        _ => {
            *storage = clap_context_menu_target {
                kind: CLAP_CONTEXT_MENU_TARGET_KIND_PARAM,
                id: 7,
            };
            storage
        }
    }
}

// ---- thread pool ----------------------------------------------------------------------------------

pub(super) static THREAD_POOL_EXT: clap_plugin_thread_pool = clap_plugin_thread_pool {
    exec: Some(pool_exec),
};

const RUNS: usize = 64;
static EXEC_RUNS: [AtomicU32; RUNS] = [const { AtomicU32::new(0) }; RUNS];
static EXEC_TASKS: AtomicU32 = AtomicU32::new(4);
/// What `request_exec` answered from `process` (-9: not asked, -1: the host has no `clap.thread-pool`).
static EXEC_ANSWER: AtomicI32 = AtomicI32::new(-9);
/// What `request_exec` answered from inside a task (same encoding).
static NESTED_ANSWER: AtomicI32 = AtomicI32::new(-9);

/// How many times task `index` ran.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_exec_runs(index: u32) -> u32 {
    EXEC_RUNS[index as usize % RUNS].load(Ordering::SeqCst)
}

/// What `request_exec` answered: 0 from `process`, 1 from inside a task (-9: not asked).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_exec_answer(which: u32) -> i32 {
    if which == 0 {
        EXEC_ANSWER.load(Ordering::SeqCst)
    } else {
        NESTED_ANSWER.load(Ordering::SeqCst)
    }
}

/// Sets how many tasks `process` asks for under [`mode::EXEC_IN_PROCESS`], and forgets what ran.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_exec_tasks(tasks: u32) {
    EXEC_TASKS.store(tasks, Ordering::SeqCst);
    for run in &EXEC_RUNS {
        run.store(0, Ordering::SeqCst);
    }
    EXEC_ANSWER.store(-9, Ordering::SeqCst);
    NESTED_ANSWER.store(-9, Ordering::SeqCst);
}

unsafe fn request_exec(host: *const clap_host, tasks: u32) -> i32 {
    match unsafe { host_ext::<clap_host_thread_pool>(host, c"clap.thread-pool") } {
        Some(pool) => i32::from(unsafe { (pool.request_exec.unwrap())(host, tasks) }),
        None => -1,
    }
}

/// Counts the run; under [`mode::EXEC_NESTED`] asks the host for another `request_exec` from inside the task.
/// A record would allocate, so this only counts.
unsafe extern "C" fn pool_exec(plugin: *const clap_plugin, index: u32) {
    EXEC_RUNS[index as usize % RUNS].fetch_add(1, Ordering::SeqCst);
    {
        let me = unsafe { instance(plugin) };
        unsafe { super::drafts::access_for_task(me.host, me.serial, i64::from(index)) };
    }
    if super::MODE.load(Ordering::SeqCst) & mode::EXEC_LOGS != 0 {
        let me = unsafe { instance(plugin) };
        if let Some(log) = unsafe { host_ext::<clap_host_log>(me.host, CLAP_EXT_LOG) } {
            unsafe { (log.log.unwrap())(me.host, CLAP_LOG_WARNING, super::LOG_TEXT.as_ptr()) };
        }
    }
    if super::MODE.load(Ordering::SeqCst) & mode::EXEC_NESTED != 0 {
        let me = unsafe { instance(plugin) };
        NESTED_ANSWER.store(unsafe { request_exec(me.host, 1) }, Ordering::SeqCst);
    }
}

/// The part of `process` under [`mode::EXEC_IN_PROCESS`].
pub(super) unsafe fn exec_in_process(host: *const clap_host, serial: u32) {
    unsafe { super::drafts::access_for_task(host, serial, -1) };
    EXEC_ANSWER.store(
        unsafe { request_exec(host, EXEC_TASKS.load(Ordering::SeqCst)) },
        Ordering::SeqCst,
    );
    unsafe { super::drafts::access_for_task(host, serial, -2) };
}

// ---- timers and descriptors -------------------------------------------------------------------------

pub(super) static TIMER_SUPPORT_EXT: clap_plugin_timer_support = clap_plugin_timer_support {
    on_timer: Some(on_timer),
};

pub(super) static POSIX_FD_SUPPORT_EXT: clap_plugin_posix_fd_support =
    clap_plugin_posix_fd_support { on_fd: Some(on_fd) };

unsafe extern "C" fn on_timer(plugin: *const clap_plugin, id: u32) {
    let mut r = rec(kind::TIMER, unsafe { instance(plugin) }.serial);
    r.i[0] = i64::from(id);
    record(r);
    if MODE.load(Ordering::SeqCst) & mode::TIMER_ENDS_NEXT != 0 {
        let host = unsafe { instance(plugin) }.host;
        if let Some(timer) =
            unsafe { host_ext::<clap_host_timer_support>(host, c"clap.timer-support") }
        {
            unsafe { (timer.unregister_timer.unwrap())(host, id + 1) };
        }
    }
}

unsafe extern "C" fn on_fd(plugin: *const clap_plugin, fd: i32, flags: u32) {
    let mut r = rec(kind::FD, unsafe { instance(plugin) }.serial);
    r.i[0] = i64::from(fd);
    r.i[1] = i64::from(flags);
    record(r);
}

// ---- host calls -----------------------------------------------------------------------------------

/// The host calls [`tutti_test_host_call`](super::tutti_test_host_call) makes for these extensions; `None`
/// when `operation` is none of them. The answer is 0 or 1 for a question, and -1 when the host lacks the
/// extension.
pub(super) unsafe fn host_call(host: *const clap_host, operation: u32, arg: i64) -> Option<i64> {
    unsafe {
        match operation {
            op::GUI_RESIZE_HINTS_CHANGED
            | op::GUI_REQUEST_RESIZE
            | op::GUI_REQUEST_SHOW
            | op::GUI_REQUEST_HIDE
            | op::GUI_CLOSED => {
                let Some(gui) = host_ext::<clap_host_gui>(host, c"clap.gui") else {
                    return Some(-1);
                };
                Some(match operation {
                    op::GUI_RESIZE_HINTS_CHANGED => {
                        (gui.resize_hints_changed.unwrap())(host);
                        0
                    }
                    op::GUI_REQUEST_RESIZE => i64::from((gui.request_resize.unwrap())(
                        host,
                        (arg >> 32) as u32,
                        arg as u32,
                    )),
                    op::GUI_REQUEST_SHOW => i64::from((gui.request_show.unwrap())(host)),
                    op::GUI_REQUEST_HIDE => i64::from((gui.request_hide.unwrap())(host)),
                    _ => {
                        (gui.closed.unwrap())(host, arg != 0);
                        0
                    }
                })
            }
            op::MENU_POPULATE | op::MENU_PERFORM | op::MENU_CAN_POPUP | op::MENU_POPUP => {
                let Some(menu) = host_ext::<clap_host_context_menu>(host, c"clap.context-menu/1")
                    .or_else(|| host_ext(host, c"clap.context-menu.draft/0"))
                else {
                    return Some(-1);
                };
                let mut storage = clap_context_menu_target { kind: 0, id: 0 };
                // The target code is in `arg`'s low byte; the rest is the action of `perform`.
                let target = target_arg(arg & 0xff, &mut storage);
                Some(match operation {
                    op::MENU_POPULATE => {
                        let builder = clap_context_menu_builder {
                            ctx: serial_of(host) as usize as *mut c_void,
                            add_item: Some(builder_add),
                            supports: Some(builder_supports),
                        };
                        i64::from((menu.populate.unwrap())(host, target, &raw const builder))
                    }
                    op::MENU_PERFORM => {
                        i64::from((menu.perform.unwrap())(host, target, (arg >> 8) as u32))
                    }
                    op::MENU_CAN_POPUP => i64::from((menu.can_popup.unwrap())(host)),
                    _ => i64::from((menu.popup.unwrap())(host, target, 2, 30, 40)),
                })
            }
            op::REQUEST_EXEC => Some(i64::from(request_exec(host, arg as u32))),
            op::TIMER_REGISTER | op::TIMER_UNREGISTER => {
                let Some(timer) = host_ext::<clap_host_timer_support>(host, c"clap.timer-support")
                else {
                    return Some(-1);
                };
                if operation == op::TIMER_REGISTER {
                    let mut id = u32::MAX;
                    let ok = (timer.register_timer.unwrap())(host, arg as u32, &raw mut id);
                    Some(if ok { i64::from(id) } else { -2 })
                } else {
                    Some(i64::from((timer.unregister_timer.unwrap())(
                        host, arg as u32,
                    )))
                }
            }
            op::FD_REGISTER | op::FD_MODIFY | op::FD_UNREGISTER => fd_call(host, operation, arg),
            op::EVENT_REGISTRY_QUERY => {
                let Some(registry) =
                    host_ext::<clap_host_event_registry>(host, c"clap.event-registry")
                else {
                    return Some(-1);
                };
                let name: *const c_char = match arg {
                    0 => c"clap.core".as_ptr(),
                    1 => c"clap.no-such-space".as_ptr(),
                    _ => ptr::null(),
                };
                let mut space = 0x1234u16;
                let ok = (registry.query.unwrap())(host, name, &raw mut space);
                // The answer in bit 0 and the space id above it.
                Some(i64::from(ok) | (i64::from(space) << 1))
            }
            _ => super::drafts::host_call(host, operation, arg),
        }
    }
}

#[cfg(unix)]
unsafe fn fd_call(host: *const clap_host, operation: u32, arg: i64) -> Option<i64> {
    use clap_sys::ext::posix_fd_support::clap_host_posix_fd_support;
    unsafe {
        let Some(fds) = host_ext::<clap_host_posix_fd_support>(host, c"clap.posix-fd-support")
        else {
            return Some(-1);
        };
        // `arg` is the descriptor, and for register and modify the flags in the low 8 bits.
        let fd = (arg >> 8) as i32;
        let flags = (arg & 0xff) as u32;
        Some(i64::from(match operation {
            op::FD_REGISTER => (fds.register_fd.unwrap())(host, fd, flags),
            op::FD_MODIFY => (fds.modify_fd.unwrap())(host, fd, flags),
            _ => (fds.unregister_fd.unwrap())(host, fd),
        }))
    }
}

#[cfg(not(unix))]
unsafe fn fd_call(_: *const clap_host, _: u32, _: i64) -> Option<i64> {
    Some(-1)
}

/// The serial of the instance that `host` belongs to.
pub(super) unsafe fn serial_of(host: *const clap_host) -> u32 {
    super::HOSTS
        .lock()
        .unwrap()
        .iter()
        .find(|(_, h)| *h == host as usize)
        .map_or(0, |(s, _)| *s)
}

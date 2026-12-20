//! The path of the library this code was loaded from, so a name can script the plugin (see
//! [`crate::factory`]): a copy of the library under a path that holds `bad-class` lists one malformed class.

use std::sync::OnceLock;

/// The path the loader opened this library from, `None` when the OS does not say.
#[cfg(unix)]
fn loaded_from() -> Option<String> {
    use std::ffi::{CStr, c_char, c_int, c_void};

    #[repr(C)]
    struct DlInfo {
        fname: *const c_char,
        fbase: *mut c_void,
        sname: *const c_char,
        saddr: *mut c_void,
    }
    unsafe extern "C" {
        fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    }
    let mut info = DlInfo {
        fname: std::ptr::null(),
        fbase: std::ptr::null_mut(),
        sname: std::ptr::null(),
        saddr: std::ptr::null_mut(),
    };
    // SAFETY: the address is a function of this library and `info` is a writable `Dl_info`.
    let found = unsafe { dladdr(loaded_from as *const c_void, &raw mut info) };
    if found == 0 || info.fname.is_null() {
        return None;
    }
    // SAFETY: on success `dli_fname` is a NUL-terminated string the loader owns for the library's life.
    Some(
        unsafe { CStr::from_ptr(info.fname) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// The path the loader opened this library from, `None` when the OS does not say.
#[cfg(windows)]
fn loaded_from() -> Option<String> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, buffer: *mut u16, size: u32) -> u32;
    }
    // FROM_ADDRESS | UNCHANGED_REFCOUNT.
    const FLAGS: u32 = 0x4 | 0x2;
    let mut module = std::ptr::null_mut();
    // SAFETY: the address is a function of this library and `module` is a writable handle.
    if unsafe { GetModuleHandleExW(FLAGS, loaded_from as *const c_void, &raw mut module) } == 0 {
        return None;
    }
    let mut buffer = vec![0u16; 4096];
    // SAFETY: `buffer` is writable for the `size` units given.
    let n = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), 4096) };
    let n = usize::try_from(n).ok().filter(|n| (1..4096).contains(n))?;
    Some(String::from_utf16_lossy(&buffer[..n]))
}

/// Whether the library's path holds `needle`.
pub(crate) fn path_holds(needle: &str) -> bool {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(loaded_from)
        .as_deref()
        .is_some_and(|path| path.contains(needle))
}

//! UTF-16 and C string helpers.

use std::ffi::c_char;

/// A string as UTF-16 units.
pub(crate) fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Writes `units` and a terminator to `dst`, cutting at its capacity.
pub(crate) fn fill_w(dst: &mut [u16], units: &[u16]) {
    dst.fill(0);
    let n = units.len().min(dst.len().saturating_sub(1));
    dst[..n].copy_from_slice(&units[..n]);
}

/// Writes an ASCII `s` and a terminator to `dst`, cutting at its capacity.
pub(crate) fn fill_c(dst: &mut [c_char], s: &str) {
    dst.fill(0);
    let n = s.len().min(dst.len().saturating_sub(1));
    for (d, b) in dst.iter_mut().zip(s.bytes().take(n)) {
        *d = b as c_char;
    }
}

/// The units of a terminated string (at most `max`).
pub(crate) unsafe fn read_z(p: *const u16, max: usize) -> Vec<u16> {
    let mut out = Vec::new();
    if p.is_null() {
        return out;
    }
    for i in 0..max {
        // SAFETY: the caller promises a terminated string or `max` readable units.
        let u = unsafe { p.add(i).read() };
        if u == 0 {
            break;
        }
        out.push(u);
    }
    out
}

/// The bytes of a terminated C string (at most `max`).
pub(crate) unsafe fn read_cz(p: *const c_char, max: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if p.is_null() {
        return out;
    }
    for i in 0..max {
        // SAFETY: as for `read_z`.
        let b = unsafe { p.add(i).read() } as u8;
        if b == 0 {
            break;
        }
        out.push(b);
    }
    out
}

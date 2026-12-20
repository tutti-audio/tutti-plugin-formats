//! `IBStream` reads and writes.

use std::ffi::c_void;

use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Steinberg::{IBStream, IBStreamTrait, kResultOk};

/// Reads the whole stream (at most 64 bytes): how many bytes, and the first eight as a little-endian
/// integer.
pub(crate) unsafe fn read_stream(s: *mut IBStream) -> (usize, i64) {
    let Some(stream) = ComRef::from_raw(s) else {
        return (0, 0);
    };
    let mut buf = [0u8; 64];
    let mut total = 0usize;
    for _ in 0..64 {
        if total == buf.len() {
            break;
        }
        let mut got = 0i32;
        let r = stream.read(
            buf.as_mut_ptr().add(total) as *mut c_void,
            (buf.len() - total) as i32,
            &mut got,
        );
        if r != kResultOk || got <= 0 {
            break;
        }
        total += got as usize;
    }
    let mut first = [0u8; 8];
    first[..total.min(8)].copy_from_slice(&buf[..total.min(8)]);
    (total, i64::from_le_bytes(first))
}

/// The bytes `bytes` written to the stream; how many it took.
pub(crate) unsafe fn write_stream(s: *mut IBStream, bytes: &[u8]) -> usize {
    let Some(stream) = ComRef::from_raw(s) else {
        return 0;
    };
    let mut written = 0i32;
    let r = stream.write(
        bytes.as_ptr() as *mut c_void,
        bytes.len() as i32,
        &mut written,
    );
    if r == kResultOk {
        written.max(0) as usize
    } else {
        0
    }
}

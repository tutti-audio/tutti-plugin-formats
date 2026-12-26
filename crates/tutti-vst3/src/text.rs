//! Private: VST 3's text. `String128` is UTF-16 (`TChar`), read up to the first NUL or its 128
//! units; the `char8` fields of a class are UTF-8, bounded by the field's size. Text that is not
//! text (an unpaired surrogate, bytes that are not UTF-8) is the plugin breaking the spec: it is
//! reported, never repaired.

use std::ffi::c_char;

/// The text of `units` up to the first NUL (or all of them), or `None` for an unpaired surrogate.
pub(crate) fn utf16(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    char::decode_utf16(units[..end].iter().copied())
        .collect::<Result<String, _>>()
        .ok()
}

/// The text of a `String128` the plugin wrote, or the plugin's malformation: an unpaired surrogate.
pub(crate) fn field(
    units: &[u16],
    operation: crate::error::Call,
    reason: &'static str,
) -> Result<String, crate::error::Error> {
    utf16(units).ok_or_else(|| crate::error::Error::malformed(operation, reason))
}

/// The text of the `char8` array `bytes` up to the first NUL (or all of it), or `None` when it is
/// not UTF-8.
pub(crate) fn utf8(bytes: &[c_char]) -> Option<String> {
    // `c_char` is `i8` on some targets and `u8` on others.
    #[allow(clippy::unnecessary_cast)]
    let raw: Vec<u8> = bytes.iter().map(|&b| b as u8).collect();
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8(raw[..end].to_vec()).ok()
}

/// `text` as a `String128`: truncated at a character boundary to 127 units, NUL-terminated.
pub(crate) fn to_string128(text: &str) -> [u16; 128] {
    let mut out = [0u16; 128];
    let mut at = 0;
    for ch in text.chars() {
        let mut buf = [0u16; 2];
        let units = ch.encode_utf16(&mut buf);
        if at + units.len() > 127 {
            break;
        }
        out[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    out
}

/// The units of `text`, read by length (never to a terminator), or `None` for an unpaired
/// surrogate.
///
/// # Safety
///
/// `text` is null or points to `len` readable units.
#[allow(dead_code, reason = "messages and attributes read counted text")]
pub(crate) unsafe fn utf16_counted(text: *const u16, len: usize) -> Option<Option<String>> {
    if len == 0 {
        return Some(Some(String::new()));
    }
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's contract; `text` is non-null.
    let units = unsafe { std::slice::from_raw_parts(text, len) };
    Some(
        char::decode_utf16(units.iter().copied())
            .collect::<Result<String, _>>()
            .ok(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_stops_at_nul_and_refuses_an_unpaired_surrogate() {
        let units: Vec<u16> = "héllo".encode_utf16().chain([0, 0x41]).collect();
        assert_eq!(utf16(&units).as_deref(), Some("héllo"));
        assert_eq!(utf16(&[0x41, 0xD800, 0x42]), None);
        // A lone low surrogate after the terminator is not read.
        assert_eq!(utf16(&[0x41, 0, 0xDC00]).as_deref(), Some("A"));
    }

    #[test]
    fn a_string128_keeps_whole_characters_and_a_terminator() {
        let long = "😀".repeat(100);
        let s = to_string128(&long);
        assert_eq!(s[127], 0);
        let back = utf16(&s).unwrap();
        assert_eq!(
            back.chars().count(),
            63,
            "127 units hold 63 surrogate pairs"
        );
        assert_eq!(utf16(&to_string128("name")).as_deref(), Some("name"));
    }

    #[test]
    fn utf8_is_bounded_and_checked() {
        let mut field = [0 as c_char; 8];
        for (i, b) in b"abc".iter().enumerate() {
            field[i] = *b as c_char;
        }
        assert_eq!(utf8(&field).as_deref(), Some("abc"));
        field[0] = 0xFFu8 as c_char;
        assert_eq!(utf8(&field), None);
    }
}

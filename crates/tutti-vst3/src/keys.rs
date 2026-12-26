//! Private: a `keyboard_types::KeyboardEvent` as the three numbers `IPlugView::onKeyDown` and
//! `onKeyUp` take.
//!
//! `onKeyDown (char16 key, int16 keyCode, int16 modifiers)` (`iplugview.h:165`, `:172`):
//!
//! - `key` is one UTF-16 unit of the typed character, or 0 for a key that types none;
//! - `keyCode` is one of the SDK's `VirtualKeyCodes` (`base/keycodes.h:26-115`), 0 where VST 3 has
//!   no code;
//! - `modifiers` is the SDK's `KeyModifier` bits (`keycodes.h:145-151`).
//!
//! The codes are the same on every OS, bar the two `keycodes.h` marks (`KEY_CONTEXTMENU`, "Windows
//! only", and `KEY_EQUALS`, "only occurs on a Mac") and the pair `KEY_CONTROL`/`KEY_SUPER` and the
//! modifier bits `kCommandKey`/`kControlKey`, which the SDK defines per OS: `kCommandKey` is
//! "Windows: ctrl key; macOS: cmd key" and `kControlKey` is "Windows: win key, macOS: ctrl key", so
//! on macOS the two modifier keys of `keyboard_types` swap places.

use keyboard_types::{Key, KeyboardEvent, Location, Modifiers, NamedKey};
use tutti_vst3_sys::Steinberg::KeyModifier_::{kAlternateKey, kCommandKey, kControlKey, kShiftKey};
use tutti_vst3_sys::Steinberg::VirtualKeyCodes_ as code;

use crate::error::{Call, Error, ErrorKind};

/// `VKEY_FIRST_ASCII` (`keycodes.h:117`): the code of `'0'` is `'0' - 0x30 + 128`.
const FIRST_ASCII: i16 = 128;

/// What `onKeyDown`/`onKeyUp` are given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Raw {
    pub(crate) key: u16,
    pub(crate) code: i16,
    pub(crate) modifiers: i16,
}

#[allow(
    clippy::unnecessary_cast,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap
)]
const fn c(value: tutti_vst3_sys::Steinberg::VirtualKeyCodes) -> i16 {
    value as i16
}

#[allow(
    clippy::unnecessary_cast,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap
)]
const fn bit(value: tutti_vst3_sys::Steinberg::KeyModifier) -> i16 {
    value as i16
}

/// The code of a named key, 0 where VST 3 has none.
fn named(key: NamedKey, location: Location) -> i16 {
    use NamedKey as N;
    let numpad = location == Location::Numpad;
    match key {
        N::Backspace => c(code::KEY_BACK),
        N::Tab => c(code::KEY_TAB),
        N::Clear => c(code::KEY_CLEAR),
        N::Enter if numpad => c(code::KEY_ENTER),
        N::Enter => c(code::KEY_RETURN),
        N::Pause => c(code::KEY_PAUSE),
        N::Escape => c(code::KEY_ESCAPE),
        N::End => c(code::KEY_END),
        N::Home => c(code::KEY_HOME),
        N::ArrowLeft => c(code::KEY_LEFT),
        N::ArrowUp => c(code::KEY_UP),
        N::ArrowRight => c(code::KEY_RIGHT),
        N::ArrowDown => c(code::KEY_DOWN),
        N::PageUp => c(code::KEY_PAGEUP),
        N::PageDown => c(code::KEY_PAGEDOWN),
        N::Select => c(code::KEY_SELECT),
        N::Print => c(code::KEY_PRINT),
        N::PrintScreen => c(code::KEY_SNAPSHOT),
        N::Insert => c(code::KEY_INSERT),
        N::Delete => c(code::KEY_DELETE),
        N::Help => c(code::KEY_HELP),
        N::F1 => c(code::KEY_F1),
        N::F2 => c(code::KEY_F2),
        N::F3 => c(code::KEY_F3),
        N::F4 => c(code::KEY_F4),
        N::F5 => c(code::KEY_F5),
        N::F6 => c(code::KEY_F6),
        N::F7 => c(code::KEY_F7),
        N::F8 => c(code::KEY_F8),
        N::F9 => c(code::KEY_F9),
        N::F10 => c(code::KEY_F10),
        N::F11 => c(code::KEY_F11),
        N::F12 => c(code::KEY_F12),
        N::F13 => c(code::KEY_F13),
        N::F14 => c(code::KEY_F14),
        N::F15 => c(code::KEY_F15),
        N::F16 => c(code::KEY_F16),
        N::F17 => c(code::KEY_F17),
        N::F18 => c(code::KEY_F18),
        N::F19 => c(code::KEY_F19),
        N::F20 => c(code::KEY_F20),
        N::F21 => c(code::KEY_F21),
        N::F22 => c(code::KEY_F22),
        N::F23 => c(code::KEY_F23),
        N::F24 => c(code::KEY_F24),
        N::NumLock => c(code::KEY_NUMLOCK),
        N::ScrollLock => c(code::KEY_SCROLL),
        N::Shift => c(code::KEY_SHIFT),
        N::Alt => c(code::KEY_ALT),
        N::Control => {
            if cfg!(target_os = "macos") {
                c(code::KEY_SUPER)
            } else {
                c(code::KEY_CONTROL)
            }
        }
        N::Meta => {
            if cfg!(target_os = "macos") {
                c(code::KEY_CONTROL)
            } else {
                c(code::KEY_SUPER)
            }
        }
        N::ContextMenu if cfg!(windows) => c(code::KEY_CONTEXTMENU),
        N::MediaPlay | N::MediaPlayPause => c(code::KEY_MEDIA_PLAY),
        N::MediaStop => c(code::KEY_MEDIA_STOP),
        N::MediaTrackPrevious => c(code::KEY_MEDIA_PREV),
        N::MediaTrackNext => c(code::KEY_MEDIA_NEXT),
        N::AudioVolumeUp => c(code::KEY_VOLUME_UP),
        N::AudioVolumeDown => c(code::KEY_VOLUME_DOWN),
        _ => 0,
    }
}

/// The code of a typed character, 0 where VST 3 has none.
fn character(ch: char, location: Location) -> i16 {
    if location == Location::Numpad {
        match ch {
            '0'..='9' => return c(code::KEY_NUMPAD0) + (ch as i16 - '0' as i16),
            '+' => return c(code::KEY_ADD),
            '-' => return c(code::KEY_SUBTRACT),
            '*' => return c(code::KEY_MULTIPLY),
            '/' => return c(code::KEY_DIVIDE),
            '.' => return c(code::KEY_DECIMAL),
            _ => {}
        }
    }
    match ch {
        ' ' => c(code::KEY_SPACE),
        '=' if cfg!(target_os = "macos") => c(code::KEY_EQUALS),
        '0'..='9' | 'A'..='Z' => ch as i16 - 0x30 + FIRST_ASCII,
        'a'..='z' => ch.to_ascii_uppercase() as i16 - 0x30 + FIRST_ASCII,
        _ => 0,
    }
}

/// The `KeyModifier` bits of `modifiers`.
fn modifier_bits(modifiers: Modifiers) -> i16 {
    let mut bits = 0;
    if modifiers.contains(Modifiers::SHIFT) {
        bits |= bit(kShiftKey);
    }
    if modifiers.contains(Modifiers::ALT) {
        bits |= bit(kAlternateKey);
    }
    let (control, meta) = if cfg!(target_os = "macos") {
        (bit(kControlKey), bit(kCommandKey))
    } else {
        (bit(kCommandKey), bit(kControlKey))
    };
    if modifiers.contains(Modifiers::CONTROL) {
        bits |= control;
    }
    if modifiers.contains(Modifiers::META) {
        bits |= meta;
    }
    bits
}

/// The three numbers of `event`.
///
/// # Errors
///
/// [`ErrorKind::InvalidInput`] for a character the `char16` of `onKeyDown` cannot hold: one outside
/// the Basic Multilingual Plane, or several characters.
pub(crate) fn raw(event: &KeyboardEvent) -> Result<Raw, Error> {
    let (key, code) = match &event.key {
        Key::Character(text) => {
            let mut chars = text.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                return Err(Error::new(
                    Call::ViewKey,
                    ErrorKind::InvalidInput,
                    "a key of VST 3 is one character, or a named key",
                ));
            };
            let Ok(unit) = u16::try_from(u32::from(ch)) else {
                return Err(Error::new(
                    Call::ViewKey,
                    ErrorKind::InvalidInput,
                    "the character is outside the Basic Multilingual Plane, which a char16 cannot hold",
                ));
            };
            (unit, character(ch, event.location))
        }
        Key::Named(key) => (0, named(*key, event.location)),
    };
    Ok(Raw {
        key,
        code,
        modifiers: modifier_bits(event.modifiers),
    })
}

#[cfg(test)]
mod tests {
    use keyboard_types::Code;

    use super::*;

    fn down(key: impl Into<Key>) -> KeyboardEvent {
        KeyboardEvent::key_down(key, Code::Unidentified)
    }

    #[test]
    fn a_letter_is_its_unit_and_its_upper_case_ascii_code() {
        let r = raw(&down(Key::Character("a".into()))).unwrap();
        assert_eq!(r.key, u16::from(b'a'));
        assert_eq!(r.code, i16::from(b'A') - 0x30 + FIRST_ASCII);
    }

    #[test]
    fn a_named_key_types_nothing() {
        let r = raw(&down(NamedKey::ArrowLeft)).unwrap();
        assert_eq!((r.key, r.code), (0, c(code::KEY_LEFT)));
    }

    #[test]
    fn the_numpad_has_codes_of_its_own() {
        let mut event = down(Key::Character("7".into()));
        event.location = Location::Numpad;
        assert_eq!(raw(&event).unwrap().code, c(code::KEY_NUMPAD0) + 7);
        event.key = NamedKey::Enter.into();
        assert_eq!(raw(&event).unwrap().code, c(code::KEY_ENTER));
    }

    #[test]
    fn a_key_the_char16_cannot_hold_is_refused() {
        for text in ["\u{1F600}", "ab", ""] {
            let error = raw(&down(Key::Character(text.into()))).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput, "{text:?}");
            assert!(error.reason().starts_with("send the view a key: "));
        }
    }

    #[test]
    fn the_command_and_control_bits_follow_the_os() {
        let mut event = down(Key::Character("s".into()));
        event.modifiers = Modifiers::CONTROL | Modifiers::SHIFT;
        let bits = raw(&event).unwrap().modifiers;
        let control = if cfg!(target_os = "macos") {
            bit(kControlKey)
        } else {
            bit(kCommandKey)
        };
        assert_eq!(bits, control | bit(kShiftKey));
        event.modifiers = Modifiers::META | Modifiers::ALT;
        let meta = if cfg!(target_os = "macos") {
            bit(kCommandKey)
        } else {
            bit(kControlKey)
        };
        assert_eq!(raw(&event).unwrap().modifiers, meta | bit(kAlternateKey));
    }

    #[test]
    fn two_codes_depend_on_the_os() {
        let context = raw(&down(NamedKey::ContextMenu)).unwrap().code;
        assert_eq!(
            context,
            if cfg!(windows) {
                c(code::KEY_CONTEXTMENU)
            } else {
                0
            }
        );
        let equals = raw(&down(Key::Character("=".into()))).unwrap().code;
        assert_eq!(
            equals,
            if cfg!(target_os = "macos") {
                c(code::KEY_EQUALS)
            } else {
                0
            }
        );
    }
}

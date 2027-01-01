//! Pure key tables for the iOS backend (TABULAR local patch, see `TABULAR_PATCHES.md`).
//!
//! `UIKey.keyCode` is a USB HID usage (page 0x07). Nothing here touches UIKit: the unit tests
//! run on every platform through Tabular's `tests/ios_winit_keys.rs`.
use crate::keyboard::{Key, KeyCode, NamedKey, NativeKeyCode, PhysicalKey, SmolStr};

/// HID usage of the V key.
pub(crate) const USAGE_V: isize = 0x19;

/// Keys for one character delivered through `insertText:`.
///
/// Return, Tab and Space arrive as plain characters; the application expects the named key.
/// Return and Tab carry no text so they are not inserted twice.
pub(crate) fn key_for_char(c: char) -> (Key, PhysicalKey, Option<SmolStr>) {
    match c {
        '\n' | '\r' => (
            Key::Named(NamedKey::Enter),
            PhysicalKey::Code(KeyCode::Enter),
            None,
        ),
        '\t' => (
            Key::Named(NamedKey::Tab),
            PhysicalKey::Code(KeyCode::Tab),
            None,
        ),
        ' ' => (
            Key::Named(NamedKey::Space),
            PhysicalKey::Code(KeyCode::Space),
            Some(SmolStr::new_inline(" ")),
        ),
        c => {
            let text = SmolStr::from_iter([c]);
            (
                Key::Character(text.clone()),
                PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
                Some(text),
            )
        }
    }
}

/// Modifier bit for a modifier key (HID 0xE0..=0xE7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Modifier {
    Control,
    Shift,
    Alt,
    Super,
}

pub(crate) fn modifier(usage: isize) -> Option<Modifier> {
    Some(match usage {
        0xE0 | 0xE4 => Modifier::Control,
        0xE1 | 0xE5 => Modifier::Shift,
        0xE2 | 0xE6 => Modifier::Alt,
        0xE3 | 0xE7 => Modifier::Super,
        _ => return None,
    })
}

/// Keys that never produce text, so UIKit would drop them instead of calling `insertText:`.
pub(crate) fn named_key(usage: isize) -> Option<(NamedKey, KeyCode)> {
    Some(match usage {
        0x28 | 0x58 => (NamedKey::Enter, KeyCode::Enter),
        0x29 => (NamedKey::Escape, KeyCode::Escape),
        0x2A => (NamedKey::Backspace, KeyCode::Backspace),
        0x2B => (NamedKey::Tab, KeyCode::Tab),
        0x3A => (NamedKey::F1, KeyCode::F1),
        0x3B => (NamedKey::F2, KeyCode::F2),
        0x3C => (NamedKey::F3, KeyCode::F3),
        0x3D => (NamedKey::F4, KeyCode::F4),
        0x3E => (NamedKey::F5, KeyCode::F5),
        0x3F => (NamedKey::F6, KeyCode::F6),
        0x40 => (NamedKey::F7, KeyCode::F7),
        0x41 => (NamedKey::F8, KeyCode::F8),
        0x42 => (NamedKey::F9, KeyCode::F9),
        0x43 => (NamedKey::F10, KeyCode::F10),
        0x44 => (NamedKey::F11, KeyCode::F11),
        0x45 => (NamedKey::F12, KeyCode::F12),
        0x49 => (NamedKey::Insert, KeyCode::Insert),
        0x4A => (NamedKey::Home, KeyCode::Home),
        0x4B => (NamedKey::PageUp, KeyCode::PageUp),
        0x4C => (NamedKey::Delete, KeyCode::Delete),
        0x4D => (NamedKey::End, KeyCode::End),
        0x4E => (NamedKey::PageDown, KeyCode::PageDown),
        0x4F => (NamedKey::ArrowRight, KeyCode::ArrowRight),
        0x50 => (NamedKey::ArrowLeft, KeyCode::ArrowLeft),
        0x51 => (NamedKey::ArrowDown, KeyCode::ArrowDown),
        0x52 => (NamedKey::ArrowUp, KeyCode::ArrowUp),
        _ => return None,
    })
}

/// Physical key of a text key, used as the layout-independent fallback of shortcuts.
pub(crate) fn text_key_code(usage: isize) -> Option<KeyCode> {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [KeyCode; 10] = [
        Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0,
    ];
    Some(match usage {
        0x04..=0x1D => LETTERS[usage as usize - 0x04],
        0x1E..=0x27 => DIGITS[usage as usize - 0x1E],
        0x2C => Space,
        0x2D => Minus,
        0x2E => Equal,
        0x2F => BracketLeft,
        0x30 => BracketRight,
        0x31 | 0x32 => Backslash,
        0x33 => Semicolon,
        0x34 => Quote,
        0x35 => Backquote,
        0x36 => Comma,
        0x37 => Period,
        0x38 => Slash,
        _ => return None,
    })
}

/// Whether a hardware key press is turned into a key event here (`true`) or left to UIKit,
/// which then calls `insertText:` / `deleteBackward` or feeds the input method (`false`).
///
/// Exactly one of the two paths may run, otherwise text is typed twice.
pub(crate) fn handles_press(usage: isize, command_or_control: bool, composing: bool) -> bool {
    if modifier(usage).is_some() {
        return true;
    }
    if composing && !command_or_control {
        // Arrows, Return and Escape drive the candidate window of the input method.
        return false;
    }
    // Plain Backspace stays with UIKit: it repeats by itself and edits the proxy document.
    command_or_control || (named_key(usage).is_some() && usage != 0x2A)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_and_tab_become_named_keys_without_text() {
        for c in ['\n', '\r'] {
            let (key, physical, text) = key_for_char(c);
            assert_eq!(key, Key::Named(NamedKey::Enter));
            assert_eq!(physical, PhysicalKey::Code(KeyCode::Enter));
            assert_eq!(text, None);
        }
        let (key, _, text) = key_for_char('\t');
        assert_eq!(key, Key::Named(NamedKey::Tab));
        assert_eq!(text, None);
    }

    #[test]
    fn printable_characters_keep_their_text() {
        for c in ['a', '\'', '-', 'é', ' '] {
            assert_eq!(key_for_char(c).2.as_deref(), Some(c.to_string().as_str()));
        }
    }

    #[test]
    fn hid_tables() {
        assert_eq!(text_key_code(0x04), Some(KeyCode::KeyA));
        assert_eq!(text_key_code(0x1D), Some(KeyCode::KeyZ));
        assert_eq!(text_key_code(0x1E), Some(KeyCode::Digit1));
        assert_eq!(text_key_code(0x27), Some(KeyCode::Digit0));
        assert_eq!(named_key(0x52), Some((NamedKey::ArrowUp, KeyCode::ArrowUp)));
        assert_eq!(modifier(0xE7), Some(Modifier::Super));
        assert_eq!(modifier(0x04), None);
    }

    #[test]
    fn typing_goes_to_uikit_and_shortcuts_do_not() {
        assert!(!handles_press(0x04, false, false)); // a
        assert!(handles_press(0x04, true, false)); // Cmd+A
        assert!(handles_press(0x52, false, false)); // arrow up
        assert!(!handles_press(0x52, false, true)); // arrow up while composing
        assert!(!handles_press(0x2A, false, false)); // Backspace
        assert!(handles_press(0x2A, true, false)); // Cmd+Backspace
        assert!(handles_press(0xE3, false, true)); // Cmd itself
    }
}

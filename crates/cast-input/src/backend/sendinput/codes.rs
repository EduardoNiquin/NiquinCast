//! The scan codes that Windows knows keys by.
//!
//! They are those of the first set, in the table "Scan Codes" of
//! [Keyboard Input Overview](https://learn.microsoft.com/windows/win32/inputdev/about-keyboard-input).
//! A key arrives as its USB HID usage; Windows turns the usages a keyboard
//! reports into the same codes. Which letter that is, is for the layout of
//! the program that is typed into.

use cast_frame::Key;

use super::event::Stroke;

/// What the pause key says while control is held: another key, which breaks
/// off what a console runs.
pub(super) const BREAK: Stroke = Stroke::Scan {
    code: 0x46,
    extended: true,
};

/// The pause key.
const PAUSE: Key = Key(0x48);

/// The control keys, on the left and on the right.
pub(super) const CONTROL: [Key; 2] = [Key(0xE0), Key(0xE4)];

/// How `key` is told to Windows, or none when it knows no such key.
pub(super) fn of_key(key: Key) -> Option<Stroke> {
    if key == PAUSE {
        return Some(Stroke::Pause);
    }
    let usage = usize::from(key.0);
    let code = match usage.checked_sub(FIRST_MODIFIER) {
        Some(modifier) => MODIFIERS.get(modifier),
        None => KEYS.get(usage),
    };
    let [prefix, code] = code.copied().filter(|&code| code != NONE)?.to_be_bytes();
    Some(Stroke::Scan {
        code,
        extended: prefix == EXTENDED,
    })
}

/// In the tables: no key of Windows.
const NONE: u16 = 0;

/// In the tables: what goes before the code of an extended key.
const EXTENDED: u8 = 0xE0;

/// The usage of the left control key, from which on the modifiers follow.
const FIRST_MODIFIER: usize = 0xE0;

/// The codes of the usages from 0xE0 on: control, shift, alt and the key
/// with the logo, on the left and then on the right.
const MODIFIERS: [u16; 8] = [0x1D, 0x2A, 0x38, 0xE05B, 0xE01D, 0x36, 0xE038, 0xE05C];

/// The codes of the usages from 0 on, eight in a row.
///
/// Left out are the power key, which is meant for the machine it is on, and
/// the usages that Windows gives no code. The three of the volume have one
/// there only as keys of another page of usages, and are the same keys.
#[rustfmt::skip]
const KEYS: [u16; 0x98] = [
    // 0x00: errors, then the letters from A on
    NONE,   NONE,   NONE,   NONE,   0x1E,   0x30,   0x2E,   0x20,
    0x12,   0x21,   0x22,   0x23,   0x17,   0x24,   0x25,   0x26,
    0x32,   0x31,   0x18,   0x19,   0x10,   0x13,   0x1F,   0x14,
    // 0x18: U to Z, then the digits from 1 on
    0x16,   0x2F,   0x11,   0x2D,   0x15,   0x2C,   0x02,   0x03,
    0x04,   0x05,   0x06,   0x07,   0x08,   0x09,   0x0A,   0x0B,
    // 0x28: enter, escape, backspace, tab, space, - = [
    0x1C,   0x01,   0x0E,   0x0F,   0x39,   0x0C,   0x0D,   0x1A,
    // 0x30: ] \, the key beside enter of an ISO keyboard, which is the same
    // to Windows, ; ' ` , .
    0x1B,   0x2B,   0x2B,   0x27,   0x28,   0x29,   0x33,   0x34,
    // 0x38: /, caps lock, F1 to F6
    0x35,   0x3A,   0x3B,   0x3C,   0x3D,   0x3E,   0x3F,   0x40,
    // 0x40: F7 to F12, print screen, scroll lock
    0x41,   0x42,   0x43,   0x44,   0x57,   0x58,   0xE037, 0x46,
    // 0x48: pause, which has no code of its own, insert, home, page up,
    // delete, end, page down, right
    NONE,   0xE052, 0xE047, 0xE049, 0xE053, 0xE04F, 0xE051, 0xE04D,
    // 0x50: left, down, up, num lock; on the keypad / * - +
    0xE04B, 0xE050, 0xE048, 0x45,   0xE035, 0x37,   0x4A,   0x4E,
    // 0x58: on the keypad enter, 1 to 7
    0xE01C, 0x4F,   0x50,   0x51,   0x4B,   0x4C,   0x4D,   0x47,
    // 0x60: on the keypad 8 9 0 .; the key beside the left shift of an ISO
    // keyboard, menu, power, = on the keypad
    0x48,   0x49,   0x52,   0x53,   0x56,   0xE05D, NONE,   0x59,
    // 0x68: F13 to F20
    0x64,   0x65,   0x66,   0x67,   0x68,   0x69,   0x6A,   0x6B,
    // 0x70: F21 to F24, and four keys without a code
    0x6C,   0x6D,   0x6E,   0x76,   NONE,   NONE,   NONE,   NONE,
    // 0x78: seven more, mute
    NONE,   NONE,   NONE,   NONE,   NONE,   NONE,   NONE,   0xE020,
    // 0x80: volume up and down, three keys that lock, the comma of the
    // keypad, a second = there, and from here on the keys of Japanese
    // keyboards: ro
    0xE030, 0xE02E, NONE,   NONE,   NONE,   0x7E,   NONE,   0x73,
    // 0x88: katakana and hiragana, yen, henkan, muhenkan, a comma
    0x70,   0x7D,   0x79,   0x7B,   0x5C,   NONE,   NONE,   NONE,
    // 0x90: hangul, hanja, katakana, hiragana, zenkaku and hankaku, which
    // has the code of F24
    0x72,   0x71,   0x78,   0x77,   0x76,   NONE,   NONE,   NONE,
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// The code of the key with this usage, with what goes before it.
    fn code_of(usage: u8) -> Option<u16> {
        match of_key(Key(usage))? {
            Stroke::Scan { code, extended } => {
                Some(u16::from_be_bytes([if extended { 0xE0 } else { 0 }, code]))
            }
            // What a keyboard says after 0xE1.
            Stroke::Pause => Some(0x1D45),
        }
    }

    #[test]
    fn keys_have_the_codes_of_windows() {
        // Copied from Microsoft's table, with its names.
        for (usage, code, name) in [
            (0x04, 0x1E, "A"),
            (0x14, 0x10, "Q"),
            (0x1D, 0x2C, "Z"),
            (0x1E, 0x02, "1 and Bang"),
            (0x27, 0x0B, "0 and Right Bracket"),
            (0x28, 0x1C, "Return Enter"),
            (0x29, 0x01, "Escape"),
            (0x2A, 0x0E, "Delete"),
            (0x2B, 0x0F, "Tab"),
            (0x2C, 0x39, "Spacebar"),
            (0x31, 0x2B, "Backslash and Pipe"),
            (0x32, 0x2B, "Non-US Hash and Tilde"),
            (0x33, 0x27, "SemiColon and Colon"),
            (0x35, 0x29, "Grave Accent and Tilde"),
            (0x38, 0x35, "ForwardSlash and QuestionMark"),
            (0x39, 0x3A, "Caps Lock"),
            (0x3A, 0x3B, "F1"),
            (0x43, 0x44, "F10"),
            (0x44, 0x57, "F11"),
            (0x45, 0x58, "F12"),
            (0x46, 0xE037, "PrintScreen"),
            (0x47, 0x46, "Scroll Lock"),
            (0x48, 0x1D45, "Pause"),
            (0x49, 0xE052, "Insert"),
            (0x4A, 0xE047, "Home"),
            (0x4B, 0xE049, "PageUp"),
            (0x4C, 0xE053, "Delete Forward"),
            (0x4D, 0xE04F, "End"),
            (0x4E, 0xE051, "PageDown"),
            (0x4F, 0xE04D, "RightArrow"),
            (0x50, 0xE04B, "LeftArrow"),
            (0x51, 0xE050, "DownArrow"),
            (0x52, 0xE048, "UpArrow"),
            (0x53, 0x45, "Keypad Num Lock and Clear"),
            (0x54, 0xE035, "Keypad Forward Slash"),
            (0x55, 0x37, "Keypad Star"),
            (0x58, 0xE01C, "Keypad ENTER"),
            (0x59, 0x4F, "Keypad 1 and End"),
            (0x61, 0x49, "Keypad 9 and PageUp"),
            (0x62, 0x52, "Keypad 0 and Insert"),
            (0x63, 0x53, "Keypad Period and Delete"),
            (0x64, 0x56, "Non-US Backslash and Pipe"),
            (0x65, 0xE05D, "Application"),
            (0x67, 0x59, "Keypad Equals"),
            (0x68, 0x64, "F13"),
            (0x73, 0x76, "F24"),
            (0x7F, 0xE020, "Mute"),
            (0x80, 0xE030, "Volume Increment"),
            (0x81, 0xE02E, "Volume Decrement"),
            (0x85, 0x7E, "Keypad Comma"),
            (0x87, 0x73, "International1"),
            (0x8C, 0x5C, "International6"),
            (0x90, 0x72, "LANG1"),
            (0x94, 0x76, "LANG5"),
            (0xE0, 0x1D, "LeftControl"),
            (0xE1, 0x2A, "LeftShift"),
            (0xE2, 0x38, "LeftAlt"),
            (0xE3, 0xE05B, "Left GUI"),
            (0xE4, 0xE01D, "RightControl"),
            (0xE5, 0x36, "RightShift"),
            (0xE6, 0xE038, "RightAlt"),
            (0xE7, 0xE05C, "Right GUI"),
        ] {
            assert_eq!(code_of(usage), Some(code), "{name}");
        }
    }

    #[test]
    fn no_two_keys_are_the_same_but_those_that_are_so_to_windows() {
        let mut usages = BTreeMap::<u16, Vec<u8>>::new();
        for usage in 0..=u8::MAX {
            if let Some(code) = code_of(usage) {
                usages.entry(code).or_default().push(usage);
            }
        }

        assert_eq!(usages.len(), 132);
        usages.retain(|_, usages| usages.len() > 1);
        let same = [(0x2B, vec![0x31, 0x32]), (0x76, vec![0x73, 0x94])];
        assert_eq!(usages, BTreeMap::from(same));
    }

    #[test]
    fn what_is_no_key_of_windows_has_no_code() {
        // No event, the power key, one without a code, the last of the
        // table, the one after it, the one before the modifiers, and those
        // after them.
        for usage in [0x00, 0x03, 0x66, 0x74, 0x97, 0x98, 0xDF, 0xE8, 0xFF] {
            assert_eq!(of_key(Key(usage)), None, "{usage:#04x}");
        }
    }
}

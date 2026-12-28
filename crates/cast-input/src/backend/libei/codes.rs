//! The numbers Linux gives buttons and keys.
//!
//! They are those of `linux/input-event-codes.h`, which the protocol of
//! libei speaks in. A key arrives as its USB HID usage; Linux turns the
//! usages a keyboard reports into the same numbers.

use cast_frame::{Button, Key};

/// Linux's number of `button`.
pub(super) const fn of_button(button: Button) -> u32 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        // The side and the extra button of a mouse, which desktops take for
        // back and forward.
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

/// Linux's number of `key`, or none when it has no such key.
pub(super) fn of_key(Key(usage): Key) -> Option<u32> {
    let usage = usize::from(usage);
    let code = match usage.checked_sub(FIRST_MODIFIER) {
        Some(modifier) => MODIFIERS.get(modifier),
        None => KEYS.get(usage),
    };
    code.copied().filter(|&code| code != NONE).map(u32::from)
}

/// In the tables: no key of Linux.
const NONE: u8 = 0;

/// The usage of the left control key, from which on the modifiers follow.
const FIRST_MODIFIER: usize = 0xE0;

/// Linux's numbers of the usages from 0xE0 on: control, shift, alt and the
/// key with the logo, on the left and then on the right.
const MODIFIERS: [u8; 8] = [29, 42, 56, 125, 97, 54, 100, 126];

/// Linux's numbers of the usages from 0 on, eight in a row.
///
/// Left out are the power key, which is meant for the machine it is on, and
/// the usages that no keyboard has.
#[rustfmt::skip]
const KEYS: [u8; 0x98] = [
    // 0x00: errors, then the letters from A on
    NONE, NONE, NONE, NONE,   30,   48,   46,   32,
      18,   33,   34,   35,   23,   36,   37,   38,
      50,   49,   24,   25,   16,   19,   31,   20,
    // 0x18: U to Z, then the digits from 1 on
      22,   47,   17,   45,   21,   44,    2,    3,
       4,    5,    6,    7,    8,    9,   10,   11,
    // 0x28: enter, escape, backspace, tab, space, - = [
      28,    1,   14,   15,   57,   12,   13,   26,
    // 0x30: ] \, the key beside enter of an ISO keyboard, which is the same
    // to Linux, ; ' ` , .
      27,   43,   43,   39,   40,   41,   51,   52,
    // 0x38: /, caps lock, F1 to F6
      53,   58,   59,   60,   61,   62,   63,   64,
    // 0x40: F7 to F12, print screen, scroll lock
      65,   66,   67,   68,   87,   88,   99,   70,
    // 0x48: pause, insert, home, page up, delete, end, page down, right
     119,  110,  102,  104,  111,  107,  109,  106,
    // 0x50: left, down, up, num lock; on the keypad / * - +
     105,  108,  103,   69,   98,   55,   74,   78,
    // 0x58: on the keypad enter, 1 to 7
      96,   79,   80,   81,   75,   76,   77,   71,
    // 0x60: on the keypad 8 9 0 .; the key beside the left shift of an ISO
    // keyboard, menu, power, = on the keypad
      72,   73,   82,   83,   86,  127, NONE,  117,
    // 0x68: F13 to F20
     183,  184,  185,  186,  187,  188,  189,  190,
    // 0x70: F21 to F24, open, help, props, front
     191,  192,  193,  194,  134,  138,  130,  132,
    // 0x78: stop, again, undo, cut, copy, paste, find, mute
     128,  129,  131,  137,  133,  135,  136,  113,
    // 0x80: volume up and down, three keys that lock, the comma of the
    // keypad, a second = there, and from here on the keys of Japanese
    // keyboards: ro
     115,  114, NONE, NONE, NONE,  121, NONE,   89,
    // 0x88: katakana and hiragana, yen, henkan, muhenkan, a comma
      93,  124,   92,   94,   95, NONE, NONE, NONE,
    // 0x90: hangul, hanja, katakana, hiragana, zenkaku and hankaku
     122,  123,   90,   91,   85, NONE, NONE, NONE,
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn keys_have_the_numbers_of_linux() {
        // The names are those of `linux/input-event-codes.h`.
        for (usage, code, name) in [
            (0x04, 30, "KEY_A"),
            (0x14, 16, "KEY_Q"),
            (0x1D, 44, "KEY_Z"),
            (0x1E, 2, "KEY_1"),
            (0x27, 11, "KEY_0"),
            (0x28, 28, "KEY_ENTER"),
            (0x29, 1, "KEY_ESC"),
            (0x2A, 14, "KEY_BACKSPACE"),
            (0x2B, 15, "KEY_TAB"),
            (0x2C, 57, "KEY_SPACE"),
            (0x31, 43, "KEY_BACKSLASH"),
            (0x32, 43, "KEY_BACKSLASH"),
            (0x33, 39, "KEY_SEMICOLON"),
            (0x35, 41, "KEY_GRAVE"),
            (0x39, 58, "KEY_CAPSLOCK"),
            (0x3A, 59, "KEY_F1"),
            (0x43, 68, "KEY_F10"),
            (0x44, 87, "KEY_F11"),
            (0x45, 88, "KEY_F12"),
            (0x46, 99, "KEY_SYSRQ"),
            (0x4C, 111, "KEY_DELETE"),
            (0x4F, 106, "KEY_RIGHT"),
            (0x50, 105, "KEY_LEFT"),
            (0x51, 108, "KEY_DOWN"),
            (0x52, 103, "KEY_UP"),
            (0x53, 69, "KEY_NUMLOCK"),
            (0x54, 98, "KEY_KPSLASH"),
            (0x58, 96, "KEY_KPENTER"),
            (0x59, 79, "KEY_KP1"),
            (0x61, 73, "KEY_KP9"),
            (0x62, 82, "KEY_KP0"),
            (0x63, 83, "KEY_KPDOT"),
            (0x64, 86, "KEY_102ND"),
            (0x65, 127, "KEY_COMPOSE"),
            (0x68, 183, "KEY_F13"),
            (0x73, 194, "KEY_F24"),
            (0x7F, 113, "KEY_MUTE"),
            (0x80, 115, "KEY_VOLUMEUP"),
            (0x81, 114, "KEY_VOLUMEDOWN"),
            (0x87, 89, "KEY_RO"),
            (0x94, 85, "KEY_ZENKAKUHANKAKU"),
            (0xE0, 29, "KEY_LEFTCTRL"),
            (0xE1, 42, "KEY_LEFTSHIFT"),
            (0xE2, 56, "KEY_LEFTALT"),
            (0xE3, 125, "KEY_LEFTMETA"),
            (0xE4, 97, "KEY_RIGHTCTRL"),
            (0xE5, 54, "KEY_RIGHTSHIFT"),
            (0xE6, 100, "KEY_RIGHTALT"),
            (0xE7, 126, "KEY_RIGHTMETA"),
        ] {
            assert_eq!(of_key(Key(usage)), Some(code), "{name}");
        }
    }

    #[test]
    fn no_two_keys_are_the_same_but_the_one_that_two_keyboards_place_apart() {
        let mut usages = BTreeMap::<u32, Vec<u8>>::new();
        for usage in 0..=u8::MAX {
            if let Some(code) = of_key(Key(usage)) {
                usages.entry(code).or_default().push(usage);
            }
        }

        assert_eq!(usages.len(), 144);
        usages.retain(|_, usages| usages.len() > 1);
        assert_eq!(usages, BTreeMap::from([(43, vec![0x31, 0x32])]));
    }

    #[test]
    fn what_is_no_key_of_linux_has_no_number() {
        // No event, the power key, the last of the table, the one after it,
        // the one before the modifiers, and those after them.
        for usage in [0x00, 0x03, 0x66, 0x97, 0x98, 0xDF, 0xE8, 0xFF] {
            assert_eq!(of_key(Key(usage)), None, "{usage:#04x}");
        }
    }
}

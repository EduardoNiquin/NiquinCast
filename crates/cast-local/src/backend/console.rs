//! The console that a system gives a program.

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use self::windows::without_selecting;

/// No other system stops a program whose terminal is clicked into.
#[cfg(not(windows))]
#[derive(Debug)]
pub(crate) enum Console {}

#[cfg(not(windows))]
impl Console {
    pub(crate) fn put_back(self) {
        match self {}
    }
}

/// See [`crate::ClicksIgnored`].
#[cfg(not(windows))]
pub(crate) fn without_selecting() -> Option<Console> {
    None
}

/// `ENABLE_QUICK_EDIT_MODE` of the Windows API: the mouse selects text.
#[cfg(any(windows, test))]
const QUICK_EDIT: u32 = 0x40;

/// `ENABLE_EXTENDED_FLAGS`: the bit above counts. Without this one it is left
/// as it is.
#[cfg(any(windows, test))]
const EXTENDED: u32 = 0x80;

/// The mode of a console that was in `mode` and whose text the mouse is not to
/// select.
#[cfg(any(windows, test))]
const fn unselected(mode: u32) -> u32 {
    (mode | EXTENDED) & !QUICK_EDIT
}

/// The mode that puts a console back which said that it was in `mode`.
#[cfg(any(windows, test))]
const fn put_back(mode: u32) -> u32 {
    mode | EXTENDED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mouse_selects_nothing_and_all_else_of_a_console_stays() {
        // As a console begins, and one in which it is turned off already.
        for mode in [0x1F7, 0x1B7, 0x47, 0] {
            let without = unselected(mode);

            assert_eq!(without & QUICK_EDIT, 0);
            assert_eq!(without & !QUICK_EDIT, mode & !QUICK_EDIT | EXTENDED);
            assert_eq!(put_back(mode) & QUICK_EDIT, mode & QUICK_EDIT);
            assert_eq!(put_back(mode) & EXTENDED, EXTENDED);
        }
    }
}

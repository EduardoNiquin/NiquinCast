//! The mode of a console of Windows.

use std::fs::{File, OpenOptions};
use std::os::windows::io::AsRawHandle;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{CONSOLE_MODE, GetConsoleMode, SetConsoleMode};

use super::{put_back, unselected};

/// By this name a program reaches the input of its console, also when its own
/// input is something else.
const INPUT: &str = "CONIN$";

/// A console whose mode was changed, until this is dropped.
#[derive(Debug)]
pub(crate) struct Console {
    input: File,
    before: u32,
}

/// See [`crate::ClicksIgnored`].
pub(crate) fn without_selecting() -> Option<Console> {
    // There is none for a program that the interface has started.
    let input = OpenOptions::new().read(true).write(true).open(INPUT).ok()?;
    let before = mode(&input).ok()?;
    match set_mode(&input, unselected(before)) {
        Ok(()) => Some(Console { input, before }),
        Err(error) => {
            tracing::debug!(%error, "a click into the console stops this program");
            None
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // The shell goes on in it.
        if let Err(error) = set_mode(&self.input, put_back(self.before)) {
            tracing::debug!(%error, "the console stays without selecting by the mouse");
        }
    }
}

#[allow(unsafe_code, reason = "FFI: asks for the mode of a console")]
fn mode(input: &File) -> windows::core::Result<u32> {
    let mut mode = CONSOLE_MODE::default();
    // SAFETY: the handle is open for as long as `input` is borrowed, and the
    // mode is written to a variable that outlives the call.
    unsafe { GetConsoleMode(HANDLE(input.as_raw_handle()), &raw mut mode)? };
    Ok(mode.0)
}

#[allow(unsafe_code, reason = "FFI: sets the mode of a console")]
fn set_mode(input: &File, mode: u32) -> windows::core::Result<()> {
    // SAFETY: the handle is open for as long as `input` is borrowed.
    unsafe { SetConsoleMode(HANDLE(input.as_raw_handle()), CONSOLE_MODE(mode)) }
}

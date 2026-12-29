//! The firewall that a system brings.

#[cfg(any(windows, test))]
mod rules;
#[cfg(windows)]
mod windows;

use std::io;
use std::path::Path;

/// See [`crate::firewall::remedy_for`].
#[cfg(windows)]
pub(crate) fn remedy_for(program: &Path) -> io::Result<Option<String>> {
    let program = program.to_string_lossy();
    let (rules, profiles) = windows::in_force()?;
    let is_blocked = rules::block(&rules, &program, &profiles);
    Ok(is_blocked.then(|| rules::remedy(&program, &profiles)))
}

/// Linux has none that knows of programs. The one of Fedora lets the ports in
/// that NiquinCast takes.
#[cfg(not(windows))]
#[allow(
    clippy::unnecessary_wraps,
    reason = "on Windows it may fail, and may know something"
)]
pub(crate) fn remedy_for(_program: &Path) -> io::Result<Option<String>> {
    Ok(None)
}

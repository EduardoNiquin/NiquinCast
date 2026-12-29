//! One window for one user, however often the interface is started.
//!
//! The icon of a host starts it, and so does the menu of the desktop. Two of
//! them would show the same and keep each other's settings from being kept.

use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use cast_identity::private;

use super::host::lock;
use super::{DeskError, about};

/// Name of the file that the window has locked.
const LOCK: &str = "window.lock";
/// Name of the file by which the window is called to the front.
const CALL: &str = "window.call";

/// The leave to be the window.
#[derive(Debug)]
pub struct OnlyWindow {
    call: PathBuf,
    /// Locked for as long as this is there.
    _lock: File,
}

impl OnlyWindow {
    /// The leave to be the one window by the desk in `directory`, or nothing
    /// if there is one. That one is called to the front then.
    ///
    /// # Errors
    ///
    /// Returns a [`DeskError`] when it is not known whether there is one.
    pub fn in_directory(directory: &Path) -> Result<Option<Self>, DeskError> {
        private::make_dir(directory).map_err(about(directory))?;
        let call = directory.join(CALL);
        let Some(lock) = lock(&directory.join(LOCK))? else {
            private::write(&call, &[]).map_err(about(call))?;
            return Ok(None);
        };
        let window = Self { call, _lock: lock };
        // A call that nobody heard was for the one before.
        window.was_called();
        Ok(Some(window))
    }

    /// Whether it was called to the front since the last time.
    pub fn was_called(&self) -> bool {
        match std::fs::remove_file(&self.call) {
            Ok(()) => true,
            Err(error) => {
                if error.kind() != ErrorKind::NotFound {
                    tracing::debug!(%error, "it is not known whether the window was called");
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_window_calls_the_first_and_is_none_until_that_is_closed() {
        let directory = tempfile::tempdir().unwrap();
        let open = || OnlyWindow::in_directory(directory.path()).unwrap();

        let first = open().unwrap();
        assert!(!first.was_called());
        assert!(open().is_none());
        assert!(first.was_called());
        assert!(!first.was_called());

        assert!(open().is_none());
        drop(first);
        // It is not the one that was called.
        assert!(!open().unwrap().was_called());
    }
}

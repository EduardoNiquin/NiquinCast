//! Input implementations.

// Reached through `pointer` alone: an app that named it would build on one
// system only.
#[cfg(all(feature = "libei", target_os = "linux"))]
mod libei;
pub mod synthetic;

use std::path::Path;

use crate::{Injector, InputError};

/// Takes hold of this machine's pointer, with the backend this system has.
///
/// A system may ask its user before it lets a program move the pointer, and
/// this call then waits for the answer. What the backend learns from the
/// answer it keeps in the file `memory`, so that it need not ask again.
///
/// # Errors
///
/// Returns [`InputError::Unavailable`] when this build has no way of moving
/// the pointer of this system, [`InputError::Refused`] when the user does
/// not allow it, and another [`InputError`] when the backend fails.
pub fn pointer(memory: &Path) -> Result<Box<dyn Injector>, InputError> {
    #[cfg(all(feature = "libei", target_os = "linux"))]
    {
        Ok(Box::new(libei::LibeiInjector::open(memory)?))
    }
    #[cfg(not(all(feature = "libei", target_os = "linux")))]
    {
        let _ = memory;
        Err(InputError::Unavailable)
    }
}

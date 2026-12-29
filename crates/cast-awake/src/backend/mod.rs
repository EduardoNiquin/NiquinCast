//! How systems are told to stay awake.

// Reached through `hold` alone: an app that named one of them would build on
// one system only.
#[cfg(all(feature = "portal", target_os = "linux"))]
mod portal;
#[cfg(all(feature = "powerrequest", target_os = "windows"))]
mod powerrequest;

use crate::{AwakeError, Extent, Hold};

/// Keeps `extent` of this machine from going to sleep until what is returned
/// is dropped. `why` is what the system shows its user who asks it what keeps
/// it awake.
///
/// A system may be set not to listen to this, by its user or by whoever
/// administers it, and does not say so.
///
/// # Errors
///
/// Returns an [`AwakeError`] when the system cannot be told.
pub fn hold(extent: Extent, why: &str) -> Result<Box<dyn Hold>, AwakeError> {
    #[cfg(all(feature = "portal", target_os = "linux"))]
    {
        Ok(Box::new(portal::Inhibition::of(extent, why)?))
    }
    #[cfg(all(feature = "powerrequest", target_os = "windows"))]
    {
        Ok(Box::new(powerrequest::PowerRequest::of(extent, why)?))
    }
    #[cfg(not(any(
        all(feature = "portal", target_os = "linux"),
        all(feature = "powerrequest", target_os = "windows")
    )))]
    {
        let _ = (extent, why);
        Err(AwakeError::Unavailable)
    }
}

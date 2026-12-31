//! How systems put a thread first.

// Reached through `put_first` alone: an app that named one of them would build
// on one system only.
#[cfg(all(feature = "realtimekit", target_os = "linux"))]
mod realtimekit;
#[cfg(all(feature = "threadpriority", target_os = "windows"))]
mod threadpriority;

use crate::PriorityError;

/// What puts the thread that calls it before others, for as long as that
/// thread lives. It says in the log, once, if the system refuses.
///
/// To be called once, early: before other libraries of the program ask the
/// system for the same.
///
/// # Errors
///
/// Returns a [`PriorityError`] when it is known already that no thread can be.
pub fn put_first() -> Result<impl Fn() + Send + Sync + 'static, PriorityError> {
    #[cfg(all(feature = "realtimekit", target_os = "linux"))]
    {
        let asking = realtimekit::Asking::begin()?;
        Ok(move || asking.for_this_thread())
    }
    #[cfg(all(feature = "threadpriority", target_os = "windows"))]
    {
        Ok(threadpriority::put_first)
    }
    #[cfg(not(any(
        all(feature = "realtimekit", target_os = "linux"),
        all(feature = "threadpriority", target_os = "windows")
    )))]
    {
        Err::<fn(), _>(PriorityError::Unavailable)
    }
}

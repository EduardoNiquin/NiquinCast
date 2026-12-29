//! How desktops show icons.

// Reached through `icon` alone: an app that named one of them would build on
// one system only.
#[cfg(all(feature = "notificationarea", target_os = "windows"))]
mod notificationarea;
#[cfg(all(feature = "statusnotifier", target_os = "linux"))]
mod statusnotifier;

use std::sync::mpsc::Sender;

use crate::{Icon, Labels, Seen, TrayError, Wish};

/// Shows an icon on the desktop of this machine that says `seen`, with a menu
/// of `labels`. What its user wishes there is sent to `wishes`.
///
/// A desktop that has no place for icons is no error: it may get one.
///
/// # Errors
///
/// Returns a [`TrayError`] when there is no desktop to show one on.
pub fn icon(seen: &Seen, labels: Labels, wishes: Sender<Wish>) -> Result<Box<dyn Icon>, TrayError> {
    #[cfg(all(feature = "statusnotifier", target_os = "linux"))]
    {
        Ok(Box::new(statusnotifier::Item::shown(seen, labels, wishes)?))
    }
    #[cfg(all(feature = "notificationarea", target_os = "windows"))]
    {
        Ok(Box::new(notificationarea::AreaIcon::shown(
            seen, labels, wishes,
        )?))
    }
    #[cfg(not(any(
        all(feature = "statusnotifier", target_os = "linux"),
        all(feature = "notificationarea", target_os = "windows")
    )))]
    {
        let _ = (seen, labels, wishes);
        Err(TrayError::Unavailable)
    }
}

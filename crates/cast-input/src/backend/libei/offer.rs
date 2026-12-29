//! What the desktop portal offers, read without asking for any of it: its
//! user sees nothing.

use std::time::Duration;

use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop};

use super::portal::WANTED;
use crate::InputError;

/// The version of the portal that hands out a socket for libei.
const WITH_LIBEI: u32 = 2;

/// How long the portal gets to answer. It may have to be started first.
const PATIENCE: Duration = Duration::from_secs(5);

/// Finds out whether the desktop offers its pointer and its keyboard to
/// programs, through libei.
///
/// # Errors
///
/// Returns [`InputError::Backend`] when it does not, or cannot be asked.
pub(in crate::backend) fn offered() -> Result<(), InputError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| InputError::Backend(Box::new(error)))?;
    let (version, devices) = runtime
        .block_on(async { tokio::time::timeout(PATIENCE, devices()).await })
        .map_err(|_| InputError::Backend("the desktop portal does not answer".into()))?
        .map_err(|error| InputError::Backend(Box::new(error)))?;
    enough(version, devices)
}

/// The version of the portal, and what it says it can hand over.
async fn devices() -> Result<(u32, DeviceType), ashpd::Error> {
    let desktop = ashpd::zbus::Connection::session().await?;
    let portal = RemoteDesktop::with_connection(desktop).await?;
    // Asked first: what the desktop has not got at all answers this with why.
    let devices = portal.available_device_types().await?;
    Ok((portal.version(), devices))
}

/// Whether that is what this backend needs.
fn enough(version: u32, devices: DeviceType) -> Result<(), InputError> {
    let lacks = if version < WITH_LIBEI {
        "the desktop portal is too old for libei"
    } else if !devices.contains(WANTED) {
        "the desktop does not offer both the pointer and the keyboard"
    } else {
        return Ok(());
    };
    Err(InputError::Backend(lacks.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_has_to_offer_both_and_a_socket_for_libei() {
        let all = WANTED | DeviceType::TOUCHSCREEN;

        assert!(enough(2, all).is_ok());
        assert!(enough(1, all).is_err());
        assert!(enough(2, DeviceType::POINTER).is_err());
        assert!(enough(2, DeviceType::KEYBOARD).is_err());
    }
}

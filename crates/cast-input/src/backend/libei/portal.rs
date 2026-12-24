//! The request to the desktop portal: whether this program may move the
//! pointer.

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use ashpd::desktop::remote_desktop::{
    ConnectToEISOptions, DeviceType, RemoteDesktop, SelectDevicesOptions, StartOptions,
};
use ashpd::desktop::{CreateSessionOptions, PersistMode, ResponseError, Session};
use cast_core::answers;
use tokio::runtime::Runtime;

use crate::InputError;

/// How long the portal gets to end a session when it is given up.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(1);

/// The leave to move the pointer, for as long as this lives or until the
/// user of the desktop takes it back.
#[derive(Debug)]
pub(super) struct Allowed {
    /// Runs the conversation with the portal.
    runtime: Runtime,
    session: Session<RemoteDesktop>,
}

impl Allowed {
    /// Asks the desktop for its pointer, which may make it ask its user,
    /// and returns the socket on which it takes input.
    ///
    /// What the user answered is remembered in the file `memory`.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Refused`] when the user says no, and another
    /// [`InputError`] when the portal cannot be reached or fails.
    pub(super) fn ask(memory: &Path) -> Result<(Self, UnixStream), InputError> {
        // One thread is plenty: it only carries a few messages.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-portal")
            .enable_all()
            .build()
            .map_err(|error| InputError::Backend(Box::new(error)))?;
        let (session, socket) = runtime.block_on(negotiate(memory)).map_err(refusal)?;
        Ok((Self { runtime, session }, socket))
    }
}

impl Drop for Allowed {
    /// Ends the session, so that the desktop no longer shows its user that
    /// it is controlled.
    fn drop(&mut self) {
        let goodbye = async { tokio::time::timeout(GOODBYE_TIMEOUT, self.session.close()).await };
        // The desktop ends the session by itself when this program goes
        // away, so a failure here costs nothing.
        let _ = self.runtime.block_on(goodbye);
    }
}

/// Goes through the steps of the portal that end with a socket for input.
async fn negotiate(memory: &Path) -> Result<(Session<RemoteDesktop>, UnixStream), ashpd::Error> {
    // A connection of its own, made on the runtime of this injector. The
    // one the bindings would share between all their users belongs to the
    // runtime that first asked for it, and stops answering when that
    // runtime is gone.
    let desktop = ashpd::zbus::Connection::session().await?;
    let portal = RemoteDesktop::with_connection(desktop).await?;
    let session = portal
        .create_session(CreateSessionOptions::default())
        .await?;

    let remembered = answers::remembered_in(memory);
    let wanted = SelectDevicesOptions::default()
        .set_devices(DeviceType::POINTER)
        .set_restore_token(remembered.as_deref())
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    portal.select_devices(&session, wanted).await?.response()?;

    tracing::info!("asking the desktop for its pointer; it may ask its user");
    let allowed = portal
        .start(&session, None, StartOptions::default())
        .await?
        .response()?;
    if let Some(token) = allowed.restore_token() {
        answers::remember_in(memory, token);
    }

    let socket = portal
        .connect_to_eis(&session, ConnectToEISOptions::default())
        .await?;
    Ok((session, UnixStream::from(socket)))
}

fn refusal(error: ashpd::Error) -> InputError {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled) => InputError::Refused,
        other => InputError::Backend(Box::new(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_who_says_no_is_not_a_failure_of_the_backend() {
        let said_no = refusal(ashpd::Error::Response(ResponseError::Cancelled));
        let broke = refusal(ashpd::Error::NoResponse);

        assert!(matches!(said_no, InputError::Refused), "got {said_no:?}");
        assert!(matches!(broke, InputError::Backend(_)), "got {broke:?}");
    }
}

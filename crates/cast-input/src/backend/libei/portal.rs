//! The request to the desktop portal: whether this program may use the
//! pointer and the keyboard.

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use ashpd::desktop::remote_desktop::{
    ConnectToEISOptions, DeviceType, RemoteDesktop, SelectDevicesOptions, SelectedDevices,
    StartOptions,
};
use ashpd::desktop::{CreateSessionOptions, PersistMode, ResponseError, Session};
use cast_core::answers;
use tokio::runtime::Runtime;

use crate::InputError;

/// What the desktop is asked for. One without the other is no control.
pub(super) const WANTED: DeviceType = DeviceType::POINTER.union(DeviceType::KEYBOARD);

/// How long the portal gets to end a session when it is given up.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(1);

/// The leave to use the pointer and the keyboard, for as long as this lives
/// or until the user of the desktop takes it back.
#[derive(Debug)]
pub(super) struct Allowed {
    /// Runs the conversation with the portal.
    runtime: Runtime,
    session: Session<RemoteDesktop>,
}

impl Allowed {
    /// Asks the desktop for its pointer and its keyboard, which may make it
    /// ask its user, and returns the socket on which it takes input.
    ///
    /// What the user answered is remembered in the file `memory`.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Refused`] when the user says no to either, and
    /// another [`InputError`] when the portal cannot be reached or fails.
    pub(super) fn ask(memory: &Path) -> Result<(Self, UnixStream), InputError> {
        // One thread is plenty: it only carries a few messages.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-portal")
            .enable_all()
            .build()
            .map_err(|error| InputError::Backend(Box::new(error)))?;
        let (session, socket) = runtime.block_on(negotiate(memory))?;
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
async fn negotiate(memory: &Path) -> Result<(Session<RemoteDesktop>, UnixStream), InputError> {
    // A connection of its own, made on the runtime of this injector. The
    // one the bindings would share between all their users belongs to the
    // runtime that first asked for it, and stops answering when that
    // runtime is gone.
    let desktop = ashpd::zbus::Connection::session()
        .await
        .map_err(|error| refusal(error.into()))?;
    let portal = RemoteDesktop::with_connection(desktop)
        .await
        .map_err(refusal)?;

    let mut remembered = answers::remembered_in(memory);
    let (session, answer) = loop {
        let asked = ask(&portal, remembered.as_deref()).await;
        let (session, answer) = asked.map_err(refusal)?;
        match judge(answer.devices(), remembered.is_some()) {
            Verdict::Enough => break (session, answer),
            Verdict::AskAnew => {
                tracing::info!("the desktop remembers an answer about less: it is asked anew");
                remembered = None;
            }
            Verdict::Refused => return Err(InputError::Refused),
        }
        // It ends with this program at the latest.
        let _ = session.close().await;
    };
    if let Some(token) = answer.restore_token() {
        answers::remember_in(memory, token);
    }

    let socket = portal
        .connect_to_eis(&session, ConnectToEISOptions::default())
        .await
        .map_err(refusal)?;
    Ok((session, UnixStream::from(socket)))
}

/// Asks the desktop for what is wanted, with the token of an answer it may
/// remember, and returns what it answers and the session that is for.
async fn ask(
    portal: &RemoteDesktop,
    remembered: Option<&str>,
) -> Result<(Session<RemoteDesktop>, SelectedDevices), ashpd::Error> {
    let session = portal
        .create_session(CreateSessionOptions::default())
        .await?;
    let wanted = SelectDevicesOptions::default()
        .set_devices(WANTED)
        .set_restore_token(remembered)
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    portal.select_devices(&session, wanted).await?.response()?;

    tracing::info!("asking the desktop for its pointer and keyboard; it may ask its user");
    let answer = portal
        .start(&session, None, StartOptions::default())
        .await?
        .response()?;
    Ok((session, answer))
}

/// What to make of an answer of the desktop.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Enough,
    /// It covers less than is wanted because it was given to an earlier
    /// question: the user has not been asked this one.
    AskAnew,
    /// The user was asked, and did not agree to all of it.
    Refused,
}

/// Judges an answer that hands over `devices`, which the desktop may have
/// `remembered`. An answer from before this program asked for the keyboard
/// covers the pointer alone. KDE asks its user again by itself then, as its
/// portal compares the two; others may not.
fn judge(devices: DeviceType, remembered: bool) -> Verdict {
    if devices.contains(WANTED) {
        Verdict::Enough
    } else if remembered {
        Verdict::AskAnew
    } else {
        Verdict::Refused
    }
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

    #[test]
    fn half_of_what_was_asked_for_is_never_taken() {
        let half = [
            DeviceType::POINTER,
            DeviceType::KEYBOARD,
            DeviceType::empty(),
        ];

        for remembered in [false, true] {
            assert_eq!(judge(WANTED, remembered), Verdict::Enough);
        }
        for devices in half {
            // Remembered, it answers another question than this one.
            assert_eq!(judge(devices, true), Verdict::AskAnew);
            assert_eq!(judge(devices, false), Verdict::Refused);
        }
    }
}

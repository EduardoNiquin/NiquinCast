//! The request to the desktop portal: which screen may be captured.
//!
//! A program on a Linux desktop cannot read the screen. It asks the portal,
//! the desktop asks its user, and what the user picks is offered through a
//! connection to PipeWire made for this program alone.
//!
//! The desktop hands out a token with its answer. Shown again the next
//! time, it lets the desktop give the same answer without asking, so the
//! token is kept in a file.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
    StartCastOptions,
};
use ashpd::desktop::{CreateSessionOptions, PersistMode, ResponseError, Session};
use futures_util::StreamExt;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::frames::Frames;
use super::stream::Source;
use crate::CaptureError;

/// How long the portal gets to end a session when it is given up.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(1);

/// A screen that the desktop shares with this program, for as long as this
/// lives.
#[derive(Debug)]
pub(super) struct Shared {
    /// Runs the conversation with the portal.
    runtime: Runtime,
    /// Tells the task that holds the session to end it.
    give_up: Option<oneshot::Sender<()>>,
    watching: Option<JoinHandle<()>>,
}

impl Shared {
    /// Asks the desktop for a screen, which may make it ask its user, and
    /// returns where the screen is offered.
    ///
    /// What the user answered is remembered in the file `memory`. Once the
    /// screen is no longer shared, `frames` is told that the stream is over.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::Refused`] when the user says no, and another
    /// [`CaptureError`] when the portal cannot be reached or fails.
    pub(super) fn ask(memory: &Path, frames: Arc<Frames>) -> Result<(Self, Source), CaptureError> {
        // One thread is plenty: it only carries a few messages.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-portal")
            .enable_all()
            .build()
            .map_err(|error| CaptureError::Backend(Box::new(error)))?;

        // Dropped without a word if the negotiation fails, which ends the
        // session as giving it up does.
        let (give_up, leaving) = oneshot::channel();
        let (watching, source) = runtime
            .block_on(negotiate(memory, leaving, frames))
            .map_err(refusal)?;
        let shared = Self {
            runtime,
            give_up: Some(give_up),
            watching: Some(watching),
        };
        Ok((shared, source))
    }
}

impl Drop for Shared {
    /// Ends the session, so the desktop stops sharing at once and no longer
    /// shows its user that it does.
    fn drop(&mut self) {
        if let Some(give_up) = self.give_up.take() {
            // The task is gone already if the desktop ended the session.
            let _ = give_up.send(());
        }
        if let Some(watching) = self.watching.take() {
            let goodbye = async { tokio::time::timeout(GOODBYE_TIMEOUT, watching).await };
            // Too late to do anything about a portal that does not answer.
            let _ = self.runtime.block_on(goodbye);
        }
    }
}

/// Goes through the steps of the portal that end with a shared screen.
///
/// Returns the task that holds the session, which `leaving` ends, and where
/// the screen is offered.
async fn negotiate(
    memory: &Path,
    leaving: oneshot::Receiver<()>,
    frames: Arc<Frames>,
) -> Result<(JoinHandle<()>, Source), ashpd::Error> {
    // A connection of its own, made on the runtime of this capturer. The
    // one the bindings would share between all their users belongs to the
    // runtime that first asked for it, and stops answering when that
    // runtime is gone: with the first capturer that is dropped.
    let desktop = ashpd::zbus::Connection::session().await?;
    let portal = Screencast::with_connection(desktop).await?;
    let session = portal
        .create_session(CreateSessionOptions::default())
        .await?;
    let session = Arc::new(session);

    // The session is watched from before it starts, so that its end is
    // never missed, however soon it comes.
    let (watched, watching_began) = oneshot::channel();
    let watching = tokio::spawn(watch(Arc::clone(&session), watched, leaving, frames));
    // The task says so, or is gone: either way there is nothing to wait for.
    let _ = watching_began.await;

    let remembered = remembered_in(memory);
    let wanted = SelectSourcesOptions::default()
        .set_sources(SourceType::MONITOR)
        .set_multiple(false)
        // The pointer is drawn into the picture, like everything else the
        // user sees.
        .set_cursor_mode(CursorMode::EMBEDDED)
        .set_restore_token(remembered.as_deref())
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    portal.select_sources(&*session, wanted).await?.response()?;

    tracing::info!("asking the desktop for a screen; it may ask its user");
    let shared = portal
        .start(&*session, None, StartCastOptions::default())
        .await?
        .response()?;
    // A token is good for one use: each answer brings the next one.
    if let Some(token) = shared.restore_token() {
        remember_in(memory, token);
    }
    let screen = shared.streams().first().ok_or(ashpd::Error::NoResponse)?;
    let node = screen.pipe_wire_node_id();

    let remote = portal
        .open_pipe_wire_remote(&*session, OpenPipeWireRemoteOptions::default())
        .await?;
    let source = Source {
        remote: Some(remote),
        node,
    };
    Ok((watching, source))
}

/// Holds `session` until the desktop ends it, which ends the stream of
/// `frames`, or until this side gives it up, which ends the session. Says
/// through `watched` when it has begun to listen for the first.
async fn watch(
    session: Arc<Session<Screencast>>,
    watched: oneshot::Sender<()>,
    leaving: oneshot::Receiver<()>,
    frames: Arc<Frames>,
) {
    let closed = session.receive_closed().await;
    // Nobody waits if the negotiation has already failed.
    let _ = watched.send(());
    let ended_by_the_desktop = async {
        match closed {
            Ok(closed) => {
                std::pin::pin!(closed).next().await;
            }
            // Without the signal there is no way to know: the session is
            // taken to last until this side ends it.
            Err(_) => std::future::pending().await,
        }
    };

    tokio::select! {
        () = ended_by_the_desktop => {
            tracing::info!("the desktop stopped sharing the screen");
            frames.end();
        }
        _ = leaving => {
            // The desktop ends the session by itself when this program
            // goes away, so a failure here costs nothing.
            let _ = session.close().await;
        }
    }
}

/// The token of the last answer, if one was kept in `memory`.
fn remembered_in(memory: &Path) -> Option<String> {
    let token = std::fs::read_to_string(memory).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// Keeps `token` in `memory` for the next time. If it cannot be kept, the
/// desktop asks its user again, which is all that is lost.
fn remember_in(memory: &Path, token: &str) {
    let kept = memory
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(memory, token));
    if let Err(error) = kept {
        tracing::warn!(
            file = %memory.display(),
            %error,
            "the answer of the desktop could not be remembered"
        );
    }
}

fn refusal(error: ashpd::Error) -> CaptureError {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled) => CaptureError::Refused,
        other => CaptureError::Backend(Box::new(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_remembered_from_one_run_to_the_next() {
        let directory = tempfile::tempdir().unwrap();
        // In a directory that does not exist yet, as on a first run.
        let memory = directory.path().join("state").join("screen");
        assert_eq!(remembered_in(&memory), None);

        remember_in(&memory, "first");
        remember_in(&memory, "second");

        assert_eq!(remembered_in(&memory).as_deref(), Some("second"));
    }

    #[test]
    fn a_file_that_holds_no_token_remembers_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let memory = directory.path().join("screen");
        std::fs::write(&memory, " \n").unwrap();

        assert_eq!(remembered_in(&memory), None);
    }

    #[test]
    fn a_user_who_says_no_is_not_a_failure_of_the_backend() {
        let said_no = refusal(ashpd::Error::Response(ResponseError::Cancelled));
        let broke = refusal(ashpd::Error::NoResponse);

        assert!(matches!(said_no, CaptureError::Refused), "got {said_no:?}");
        assert!(matches!(broke, CaptureError::Backend(_)), "got {broke:?}");
    }
}

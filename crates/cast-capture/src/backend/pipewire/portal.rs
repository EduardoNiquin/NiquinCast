//! The request to the desktop portal: which screen may be captured.
//!
//! A program on a Linux desktop cannot read the screen. It asks the portal,
//! the desktop asks its user, and what the user picks is offered through a
//! connection to PipeWire made for this program alone.
//!
//! The answer is remembered, so that the next time nobody is asked.

use std::sync::Arc;
use std::time::Duration;

use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
    StartCastOptions,
};
use ashpd::desktop::{CreateSessionOptions, PersistMode, ResponseError, Session};
use cast_core::answers;
use cast_frame::Size;
use futures_util::StreamExt;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::frames::Frames;
use super::stream::Source;
use crate::backend::Wanted;
use crate::{CaptureError, Region};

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
    /// Where on the desktop the screen is, if the desktop said so.
    region: Option<Region>,
}

impl Shared {
    /// Asks the desktop for a screen, which may make it ask its user, and
    /// returns where the screen is offered.
    ///
    /// What the user answered is remembered where `wanted` says. If it asks
    /// for that, they are asked anew; what they answered before counts again
    /// the next time if they say no. Once the screen is no longer shared,
    /// `frames` is told that the stream is over.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::Refused`] when the user says no, and another
    /// [`CaptureError`] when the portal cannot be reached or fails.
    pub(super) fn ask(
        wanted: &Wanted,
        frames: Arc<Frames>,
    ) -> Result<(Self, Source), CaptureError> {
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
        let (watching, source, region) = runtime
            .block_on(negotiate(wanted, leaving, frames))
            .map_err(refusal)?;
        let shared = Self {
            runtime,
            give_up: Some(give_up),
            watching: Some(watching),
            region,
        };
        Ok((shared, source))
    }

    /// Where on the desktop the screen is, if the desktop said so.
    pub(super) const fn region(&self) -> Option<Region> {
        self.region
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
/// Returns the task that holds the session, which `leaving` ends, where the
/// screen is offered, and where it is on the desktop.
async fn negotiate(
    wanted: &Wanted,
    leaving: oneshot::Receiver<()>,
    frames: Arc<Frames>,
) -> Result<(JoinHandle<()>, Source, Option<Region>), ashpd::Error> {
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

    let cursor_mode = cursor_mode(portal.available_cursor_modes().await);
    let remembered = answer_to_show(wanted);
    let sources = SelectSourcesOptions::default()
        .set_sources(SourceType::MONITOR)
        .set_multiple(false)
        .set_cursor_mode(cursor_mode)
        .set_restore_token(remembered.as_deref())
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    portal
        .select_sources(&*session, sources)
        .await?
        .response()?;

    tracing::info!("asking the desktop for a screen; it may ask its user");
    let shared = portal
        .start(&*session, None, StartCastOptions::default())
        .await?
        .response()?;
    if let Some(token) = shared.restore_token() {
        answers::remember_in(&wanted.memory, token);
    }
    let screen = shared.streams().first().ok_or(ashpd::Error::NoResponse)?;
    let node = screen.pipe_wire_node_id();
    let region = region_of(screen.position(), screen.size());

    let remote = portal
        .open_pipe_wire_remote(&*session, OpenPipeWireRemoteOptions::default())
        .await?;
    let source = Source {
        remote: Some(remote),
        node,
        pointer_beside: cursor_mode == CursorMode::METADATA,
    };
    Ok((watching, source, region))
}

/// The answer that the desktop is shown, so that it asks nobody, unless they
/// are to be asked anew.
fn answer_to_show(wanted: &Wanted) -> Option<String> {
    let remembered = || answers::remembered_in(&wanted.memory);
    (!wanted.asks_anew).then(remembered).flatten()
}

/// How the desktop is to show its pointer, of the ways it says it has:
/// beside the picture, so that a client can draw it where the hand of its
/// user is by then (ADR 0053). On a desktop that cannot do that, or does not
/// say, it is drawn into the picture, like everything else the user sees.
fn cursor_mode(available: Result<CursorMode, ashpd::Error>) -> CursorMode {
    if available.is_ok_and(|modes| modes.contains(CursorMode::METADATA)) {
        CursorMode::METADATA
    } else {
        tracing::info!("the desktop draws its pointer into the picture and nowhere else");
        CursorMode::EMBEDDED
    }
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

/// The part of the desktop at `position` and of `size`, as the portal says
/// them. It need not say either, and a size is nothing it could get wrong
/// but by leaving it out.
fn region_of(position: Option<(i32, i32)>, size: Option<(i32, i32)>) -> Option<Region> {
    let ((x, y), (width, height)) = position.zip(size)?;
    let size = Size::new(width.try_into().ok()?, height.try_into().ok()?);
    (!size.is_empty()).then_some(Region { x, y, size })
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
    fn a_screen_is_on_the_desktop_only_where_the_portal_says_so() {
        let known = region_of(Some((1_080, 0)), Some((2_560, 1_440)));

        let expected = Region {
            x: 1_080,
            y: 0,
            size: Size::new(2_560, 1_440),
        };
        assert_eq!(known, Some(expected));
        assert_eq!(region_of(None, Some((2_560, 1_440))), None);
        assert_eq!(region_of(Some((1_080, 0)), None), None);
        assert_eq!(region_of(Some((0, 0)), Some((-1, 5))), None);
        assert_eq!(region_of(Some((0, 0)), Some((0, 0))), None);
    }

    #[test]
    fn the_pointer_comes_beside_the_picture_where_the_desktop_can_do_that() {
        let all = CursorMode::HIDDEN | CursorMode::EMBEDDED | CursorMode::METADATA;

        assert_eq!(cursor_mode(Ok(all)), CursorMode::METADATA);
        let fewer = CursorMode::HIDDEN | CursorMode::EMBEDDED;
        assert_eq!(cursor_mode(Ok(fewer)), CursorMode::EMBEDDED);
        let old = Err(ashpd::Error::RequiresVersion(2, 1));
        assert_eq!(cursor_mode(old), CursorMode::EMBEDDED);
    }

    #[test]
    fn the_desktop_asks_anew_only_when_it_is_to_and_the_answer_before_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        let memory = directory.path().join("screen");
        answers::remember_in(&memory, "the left one");
        let wanted = |asks_anew| Wanted {
            display: None,
            memory: memory.clone(),
            asks_anew,
        };

        assert_eq!(answer_to_show(&wanted(true)), None);

        let shown = answer_to_show(&wanted(false));
        assert_eq!(shown.as_deref(), Some("the left one"));
    }

    #[test]
    fn a_user_who_says_no_is_not_a_failure_of_the_backend() {
        let said_no = refusal(ashpd::Error::Response(ResponseError::Cancelled));
        let broke = refusal(ashpd::Error::NoResponse);

        assert!(matches!(said_no, CaptureError::Refused), "got {said_no:?}");
        assert!(matches!(broke, CaptureError::Backend(_)), "got {broke:?}");
    }
}

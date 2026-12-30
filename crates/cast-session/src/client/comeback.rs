//! How a client whose connection was lost gets another one to its host.
//!
//! An attempt takes as long as the network has it take, and the window has a
//! user meanwhile. So each is made on a thread of its own, which is left
//! behind when the user does not want to wait for it any more.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::thread;
use std::time::Instant;

use cast_core::app;
use cast_proto::Refusal;
use cast_render::{Renderer, SurfaceState};
use cast_transport::{Connection, TransportError};

use super::ATTEND_INTERVAL;
use super::patience::Patience;
use crate::{NoConnection, SessionError, StopSignal};

/// Connects a client to its host once more, by whichever way there is.
type Way = dyn Fn() -> Result<Connection, NoConnection> + Send + Sync;

/// Gets a client back to its host.
pub(super) struct Comeback {
    way: Arc<Way>,
    /// What is left of its patience, once a connection was lost.
    patience: Option<Patience>,
}

/// What came of trying to get back.
pub(super) enum Back {
    /// There is another connection.
    Connected(Connection),
    /// The user closed the window, or a stop was requested.
    NotWanted,
    /// There will be none, for the reason given.
    Gone(SessionError),
}

impl Comeback {
    /// By `way`, which is called on a thread of its own for each attempt.
    pub(super) fn by(
        way: impl Fn() -> Result<Connection, NoConnection> + Send + Sync + 'static,
    ) -> Self {
        Self {
            way: Arc::new(way),
            patience: None,
        }
    }

    /// Whether a stream that ended with `error` is to be taken up again. The
    /// host greeted this client at `greeted`, if it did: one that never has
    /// may not want to.
    ///
    /// It is if the connection was lost, or the host has lost the graphics card
    /// of its screen, or lets the client do something else from now on: it asks
    /// the client to connect again then. One that refuses its client for
    /// anything else has said why, and one that breaks the protocol would do so
    /// again.
    pub(super) const fn is_for(&self, error: &SessionError, greeted: Option<Instant>) -> bool {
        let is_lost = matches!(
            error,
            SessionError::Transport(TransportError::Lost(_) | TransportError::Closed)
                | SessionError::ClosedBeforeHandshake
                | SessionError::HandshakeTimedOut(_)
                | SessionError::Refused(Refusal::ScreenLost | Refusal::RightsChanged)
        );
        is_lost && (greeted.is_some() || self.patience.is_some())
    }

    /// Connects to the host again, as often as it takes and for as long as it
    /// is reasonable, given that a stream has just ended with `error`, which
    /// began when the host had `greeted` this client, if it did. Meanwhile
    /// `renderer` is attended to. `failed` hears of each attempt that was in
    /// vain.
    pub(super) fn connect(
        &mut self,
        mut error: SessionError,
        greeted: Option<Instant>,
        renderer: &mut dyn Renderer,
        stop: &StopSignal,
        mut failed: impl FnMut(&mut dyn Renderer) -> Result<(), SessionError>,
    ) -> Result<Back, SessionError> {
        let lost = Instant::now();
        let patience = self.patience.get_or_insert(Patience::from(lost));
        let mut next = patience.lost(greeted, lost);
        loop {
            let attempt = loop {
                if is_left(renderer, stop)? {
                    return Ok(Back::NotWanted);
                }
                let now = Instant::now();
                if patience.is_over(now) {
                    // Nobody was there for as long as it is worth waiting for.
                    return Ok(Back::Gone(error));
                }
                if now >= next {
                    break begin(&self.way)?;
                }
                thread::sleep(ATTEND_INTERVAL);
            };
            let outcome = loop {
                match attempt.recv_timeout(ATTEND_INTERVAL) {
                    Ok(outcome) => break outcome,
                    // It panicked, and the panic was reported there.
                    Err(RecvTimeoutError::Disconnected) => return Ok(Back::Gone(error)),
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if is_left(renderer, stop)? {
                    return Ok(Back::NotWanted);
                }
            };
            match outcome {
                Ok(connection) => {
                    let without = lost.elapsed();
                    tracing::info!(?without, "connected to the host again");
                    return Ok(Back::Connected(connection));
                }
                Err(why) => {
                    // Only a user can say that it is the same one, set up anew.
                    let is_another = matches!(
                        why,
                        NoConnection::AtItsAddress(TransportError::AnotherHost { .. })
                    );
                    error = SessionError::NotReachedAgain(why);
                    if is_another {
                        return Ok(Back::Gone(error));
                    }
                    let error = app::chain(&error);
                    tracing::info!(error, "the host is tried again");
                }
            }
            next = patience.next_attempt(Instant::now());
            failed(renderer)?;
        }
    }
}

/// Begins an attempt by `way`. Nobody has to wait for what comes of it: a
/// connection that nobody takes ends.
fn begin(way: &Arc<Way>) -> Result<Receiver<Result<Connection, NoConnection>>, SessionError> {
    let (outcome, attempt) = sync_channel(1);
    let way = Arc::clone(way);
    thread::Builder::new()
        .name("cast-return".to_owned())
        .spawn(move || drop(outcome.send(way())))
        .map_err(SessionError::Thread)?;
    Ok(attempt)
}

/// Attends to `renderer`, and says whether nobody waits for a stream on it any
/// more.
fn is_left(renderer: &mut dyn Renderer, stop: &StopSignal) -> Result<bool, SessionError> {
    Ok(renderer.attend()? == SurfaceState::Closed || stop.is_requested())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cast_frame::Frame;
    use cast_render::RenderError;

    use super::*;

    /// A window that stays open.
    struct Open;

    impl Renderer for Open {
        fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
            unreachable!("there is no stream")
        }

        fn attend(&mut self) -> Result<SurfaceState, RenderError> {
            Ok(SurfaceState::Open)
        }
    }

    #[test]
    fn a_client_whose_patience_is_over_says_what_happened_last() {
        let attempts = Arc::<AtomicUsize>::default();
        let counted = Arc::clone(&attempts);
        let mut comeback = Comeback::by(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            panic!("there is no use in another attempt")
        });
        comeback.patience = Some(Patience::used_up(Instant::now()));
        let nobody = NoConnection::AtItsAddress(TransportError::Closed);
        let last = SessionError::NotReachedAgain(nobody);

        let back = comeback.connect(last, None, &mut Open, &StopSignal::new(), |_| Ok(()));

        assert!(matches!(
            back,
            Ok(Back::Gone(SessionError::NotReachedAgain(_)))
        ));
        assert_eq!(attempts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_host_that_broke_the_rules_is_not_connected_to_again() {
        let comeback = Comeback::by(|| panic!("nobody asked for a connection"));
        let greeted = Some(Instant::now());
        let is_for = |error: TransportError| comeback.is_for(&error.into(), greeted);

        assert!(is_for(TransportError::Lost("timed out".to_owned())));
        assert!(!is_for(TransportError::BrokenRules("no such message")));
    }

    #[test]
    fn a_stop_ends_the_wait() {
        let mut comeback = Comeback::by(|| panic!("nobody wants another attempt"));
        let stop = StopSignal::new();
        stop.request();
        let lost = TransportError::Closed.into();

        let back = comeback.connect(lost, Some(Instant::now()), &mut Open, &stop, |_| Ok(()));

        assert!(matches!(back, Ok(Back::NotWanted)));
    }
}

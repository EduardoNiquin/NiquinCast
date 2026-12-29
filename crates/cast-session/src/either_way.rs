//! A client that knows an address of its host, and a server to ask for it.
//!
//! The address is worth most where both are on one network: nobody else has
//! to be there, and nobody else hears of it. It is worth nothing anywhere
//! else, where the server finds the host. The client cannot know which of the
//! two it is, and its user should not have to say.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use cast_transport::{Connection, TransportError};

use crate::SearchError;

/// How long the host has to answer at its address before it is looked for
/// through the server too. A host at the other end of a VPN that leads the
/// long way round answers in less; and nobody who is away from home waits
/// for an address to be given up on, which takes five seconds or more.
const HEAD_START: Duration = Duration::from_secs(1);

/// Reasons why a client is not connected to its host.
#[derive(Debug, thiserror::Error)]
pub enum NoConnection {
    /// It was tried at its address alone, and not reached there.
    #[error("the host was not reached at its address")]
    AtItsAddress(#[from] TransportError),
    /// It was tried at its address and through a server.
    #[error(transparent)]
    NeitherWay(#[from] NeitherWay),
}

/// The host was neither at its address nor reached through the server.
#[derive(Debug, thiserror::Error)]
#[error("the host was not reached at its address ({at_its_address}), nor through the server")]
pub struct NeitherWay {
    /// What came of its address.
    pub at_its_address: Box<TransportError>,
    /// What came of the server.
    #[source]
    pub through_the_server: SearchError,
}

/// What came of one of the ways.
enum Came<T> {
    AtItsAddress(Result<T, TransportError>),
    ThroughTheServer(Result<T, SearchError>),
}

/// Connects to a host by whichever of two ways gets there first: straight
/// `at_its_address`, and, if that has not come about within a second,
/// `through_the_server` as well. Each is called on a thread of its own.
///
/// What comes second is let go of before a word is said on it, and so takes
/// nothing from the connection that is used.
///
/// # Errors
///
/// Returns [`NeitherWay`] when both have failed.
pub fn reach_either_way(
    at_its_address: impl FnOnce() -> Result<Connection, TransportError> + Send + 'static,
    through_the_server: impl FnOnce() -> Result<Connection, SearchError> + Send + 'static,
) -> Result<Connection, NeitherWay> {
    first_of(at_its_address, through_the_server, HEAD_START)
}

fn first_of<T: Send + 'static>(
    at_its_address: impl FnOnce() -> Result<T, TransportError> + Send + 'static,
    through_the_server: impl FnOnce() -> Result<T, SearchError> + Send + 'static,
    head_start: Duration,
) -> Result<T, NeitherWay> {
    let (sender, came) = mpsc::channel();
    let by_address = sender.clone();
    // A connection that nobody waits for any more is dropped there.
    thread::spawn(move || by_address.send(Came::AtItsAddress(at_its_address())));
    let mut next = came.recv_timeout(head_start).ok();
    if let Some(Came::AtItsAddress(Ok(connection))) = next {
        return Ok(connection);
    }
    tracing::info!("the host is looked for through the server");
    thread::spawn(move || sender.send(Came::ThroughTheServer(through_the_server())));

    let (mut no_address, mut no_server) = (None, None);
    loop {
        match next {
            Some(Came::AtItsAddress(Ok(connection)) | Came::ThroughTheServer(Ok(connection))) => {
                return Ok(connection);
            }
            Some(Came::AtItsAddress(Err(error))) => no_address = Some(error),
            Some(Came::ThroughTheServer(Err(error))) => no_server = Some(error),
            None => {}
        }
        // Nothing more comes once both have ended.
        let Ok(more) = came.recv() else {
            let gone = || TransportError::Connect("it was not tried to the end".to_owned());
            return Err(NeitherWay {
                at_its_address: Box::new(no_address.unwrap_or_else(gone)),
                through_the_server: no_server.unwrap_or_else(|| gone().into()),
            });
        };
        next = Some(more);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    use cast_rendezvous::FindError;

    use super::*;

    /// Longer than anything here takes, unless it is wrong.
    const PATIENCE: Duration = Duration::from_secs(20);
    const SOON: Duration = Duration::from_millis(20);

    fn nobody_there<T>() -> Result<T, TransportError> {
        Err(TransportError::Connect("nobody there".to_owned()))
    }

    fn not_found<T>() -> Result<T, SearchError> {
        Err(FindError::NotThere.into())
    }

    /// Waits until `gate` opens, or for long.
    fn wait_for(gate: &mpsc::Receiver<()>) {
        let _ = gate.recv_timeout(PATIENCE);
    }

    #[test]
    fn a_host_that_answers_at_its_address_is_not_asked_for_at_the_server() {
        let was_asked = Arc::new(AtomicBool::new(false));
        let asked = Arc::clone(&was_asked);

        let way = first_of(
            || {
                // Long enough for the server to be first, were it asked.
                thread::sleep(SOON);
                Ok("address")
            },
            move || {
                asked.store(true, Ordering::Release);
                Ok("server")
            },
            PATIENCE,
        );

        assert_eq!(way.unwrap(), "address");
        assert!(!was_asked.load(Ordering::Acquire));
    }

    #[test]
    fn who_is_away_from_home_does_not_wait_for_the_address_to_be_given_up_on() {
        let (home, gate) = mpsc::channel();
        let started = Instant::now();

        let at_its_address = move || {
            wait_for(&gate);
            nobody_there()
        };
        let way = first_of(at_its_address, || Ok("server"), SOON);

        assert_eq!(way.unwrap(), "server");
        assert!(started.elapsed() < PATIENCE / 2);
        drop(home);
    }

    #[test]
    fn the_server_is_asked_at_once_when_the_address_leads_nowhere() {
        let started = Instant::now();

        let way = first_of(nobody_there, || Ok("server"), PATIENCE);

        assert_eq!(way.unwrap(), "server");
        assert!(started.elapsed() < PATIENCE / 2);
    }

    #[test]
    fn an_address_that_answers_late_still_counts_when_the_server_fails() {
        let (failed, gate) = mpsc::channel();

        let at_its_address = move || {
            wait_for(&gate);
            Ok("address")
        };
        let through_the_server = move || {
            drop(failed);
            not_found()
        };
        let way = first_of(at_its_address, through_the_server, SOON);

        assert_eq!(way.unwrap(), "address");
    }

    #[test]
    fn who_gets_there_neither_way_hears_what_came_of_both() {
        let way = first_of::<()>(nobody_there, not_found, PATIENCE).unwrap_err();

        let said = cast_core::app::chain(&way);
        for part in ["nobody there", "the host was not found", "is not there"] {
            assert!(said.contains(part), "{said}");
        }
    }
}

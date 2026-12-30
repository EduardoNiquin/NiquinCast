//! How a host parts with a client it does not stream to, or no longer.
//!
//! A connection that is dropped takes with it what was still on its way,
//! and the client is left with a lost connection for a reason. So the host
//! says why, and waits for the client to be the one that hangs up: by then
//! it has read it.

use std::time::{Duration, Instant};

use cast_capture::CaptureError;
use cast_proto::{Message, Refusal};
use cast_transport::{Connection, Received};

use crate::{SessionError, StopSignal, messaging};

/// How long a client may take to hang up once it was told why. As long as a
/// greeting may take: both are a way there and back, and a client that
/// means to stay is not kept company.
const PATIENCE: Duration = Duration::from_secs(5);

/// Tells the client at the other end of `connection` why it is refused,
/// and lets go of it once it has hung up, or has had the time to.
pub(crate) fn refuse(mut connection: Connection, why: Refusal, stop: &StopSignal) {
    let told = messaging::send(connection.sender.as_mut(), &Message::Refused(why));
    // A client that cannot be told is gone already.
    if told.is_ok() {
        let_hang_up(connection, stop);
    }
}

/// Lets go of the client at the other end of `connection`, which was told
/// all there is, once it has hung up, or has had the time to.
pub(crate) fn let_hang_up(connection: Connection, stop: &StopSignal) {
    wait_until_it_hangs_up(connection, PATIENCE, stop);
}

/// Parts with a client whose session came to `error`: tells it why where
/// that is for it to know, and drops the connection where the client broke
/// the protocol or is no longer there.
pub(crate) fn after(error: &SessionError, connection: Connection, stop: &StopSignal) {
    match error {
        // The greeting of this host has said it: it names the version and
        // the codecs. Only it has to arrive.
        SessionError::IncompatibleVersion { .. } | SessionError::NoCommonCodec { .. } => {
            let_hang_up(connection, stop);
        }
        SessionError::Capture(CaptureError::CardLost(_)) => {
            refuse(connection, Refusal::ScreenLost, stop);
        }
        SessionError::Capture(_) | SessionError::Codec(_) => {
            refuse(connection, Refusal::NoScreen, stop);
        }
        _ => {}
    }
}

/// Waits for the client to end the connection, until `patience` runs out or
/// `stop` is requested. What it still says is not listened to.
fn wait_until_it_hangs_up(mut connection: Connection, patience: Duration, stop: &StopSignal) {
    let deadline = Instant::now() + patience;
    while !stop.is_requested() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        match connection
            .receiver
            .recv(left.min(StopSignal::CHECK_INTERVAL))
        {
            Ok(Received::Message(..) | Received::TimedOut) => {}
            Ok(Received::Ended) | Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testing::ScriptedPeer;

    #[test]
    fn a_client_that_hangs_up_is_let_go_at_once_whatever_it_said_before() {
        let said = Received::Message(Message::KeyframeRequest.encode(), Instant::now());
        let client = ScriptedPeer::saying([said, Received::Ended]);
        let waits = Arc::clone(&client.waits);

        refuse(client.connection(), Refusal::Busy, &StopSignal::new());

        assert_eq!(waits.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_client_that_does_not_hang_up_is_let_go_of_all_the_same() {
        let patience = Duration::from_millis(120);
        let client = ScriptedPeer::silent().connection();
        let started = Instant::now();

        wait_until_it_hangs_up(client, patience, &StopSignal::new());

        assert!(started.elapsed() >= patience);
    }

    #[test]
    fn a_stop_does_not_wait_for_a_client_to_hang_up() {
        let stop = StopSignal::new();
        stop.request();
        let client = ScriptedPeer::silent();
        let waits = Arc::clone(&client.waits);

        refuse(client.connection(), Refusal::Busy, &stop);

        assert!(waits.lock().unwrap().is_empty());
    }

    #[test]
    fn the_time_to_hang_up_is_the_one_the_protocol_document_gives() {
        assert_eq!(PATIENCE, Duration::from_secs(5));
    }
}

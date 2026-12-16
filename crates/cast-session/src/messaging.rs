//! Puts protocol messages on a transport and takes them off it.

use std::time::{Duration, Instant};

use cast_proto::Message;
use cast_transport::{Delivery, MessageReceiver, MessageSender, Received, TransportError};

use crate::{SessionError, StopSignal};

/// The longest a pipeline waits for its peer before it looks at its stop
/// signal again.
const STOP_CHECK_INTERVAL: Duration = Duration::from_millis(50);

/// How a wait for a message ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Incoming {
    /// A message arrived. With it, the number of bytes it took on the
    /// transport.
    Message(Message, usize),
    /// The peer closed the connection in an orderly way.
    Ended,
    /// The deadline passed first.
    TimedOut,
    /// A stop was requested first.
    Stopped,
}

/// Sends `message` with the delivery class the protocol assigns to it and
/// returns the number of bytes handed to the transport.
pub(crate) fn send(
    sender: &mut dyn MessageSender,
    message: &Message,
) -> Result<usize, TransportError> {
    let bytes = message.encode();
    let len = bytes.len();
    sender.send(delivery_of(message), bytes)?;
    Ok(len)
}

/// Waits for the next message until `deadline`, if there is one, or until
/// `stop` is requested.
///
/// A requested stop is noticed before a message that is already waiting, so
/// a peer that never pauses cannot keep a pipeline running.
pub(crate) fn recv(
    receiver: &mut dyn MessageReceiver,
    deadline: Option<Instant>,
    stop: &StopSignal,
) -> Result<Incoming, SessionError> {
    loop {
        if stop.is_requested() {
            return Ok(Incoming::Stopped);
        }
        let timeout = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(Incoming::TimedOut);
                }
                left.min(STOP_CHECK_INTERVAL)
            }
            None => STOP_CHECK_INTERVAL,
        };

        match receiver.recv(timeout)? {
            Received::Message(bytes) => {
                return Ok(Incoming::Message(Message::decode(&bytes)?, bytes.len()));
            }
            Received::Ended => return Ok(Incoming::Ended),
            Received::TimedOut => {}
        }
    }
}

/// The delivery class of each message, as specified in `docs/protocol.md`.
const fn delivery_of(message: &Message) -> Delivery {
    match message {
        Message::Hello { .. } => Delivery::Reliable,
        // A frame that arrives late is worthless: a newer one replaces it.
        Message::Video(_) => Delivery::Unreliable,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use super::*;
    use crate::testing::ScriptedPeer;

    /// Longer than anything here takes: a test that waits it out has failed.
    const PATIENCE: Duration = Duration::from_secs(10);

    fn greeting() -> Message {
        Message::Hello { version: 7 }
    }

    #[test]
    fn a_message_comes_decoded_with_the_size_it_had_on_the_transport() {
        let bytes = greeting().encode();
        let len = bytes.len();
        let mut peer = ScriptedPeer::saying([Received::Message(bytes)]);

        let incoming = recv(&mut peer, None, &StopSignal::new()).unwrap();

        assert_eq!(incoming, Incoming::Message(greeting(), len));
    }

    #[test]
    fn a_wait_ends_at_its_deadline() {
        const WAIT: Duration = Duration::from_millis(40);
        let mut peer = ScriptedPeer::silent();
        let started = Instant::now();

        let incoming = recv(&mut peer, Some(started + WAIT), &StopSignal::new()).unwrap();

        assert_eq!(incoming, Incoming::TimedOut);
        assert!(started.elapsed() >= WAIT, "the wait ended early");
    }

    #[test]
    fn a_wait_without_a_deadline_ends_when_a_stop_is_requested() {
        let mut peer = ScriptedPeer::silent();
        let waits = Arc::clone(&peer.waits);
        let stop = StopSignal::new();
        let requester = thread::spawn({
            let stop = stop.clone();
            move || {
                thread::sleep(Duration::from_millis(20));
                stop.request();
            }
        });

        let incoming = recv(&mut peer, None, &stop).unwrap();

        assert_eq!(incoming, Incoming::Stopped);
        requester.join().unwrap();
        let waits = waits.lock().unwrap();
        assert!(
            waits.iter().all(|wait| *wait <= STOP_CHECK_INTERVAL),
            "a stop would have gone unnoticed for one of {waits:?}"
        );
    }

    #[test]
    fn a_requested_stop_is_noticed_before_a_message_that_is_waiting() {
        let mut peer = ScriptedPeer::saying([Received::Message(greeting().encode())]);
        let stop = StopSignal::new();
        stop.request();

        let incoming = recv(&mut peer, Some(Instant::now() + PATIENCE), &stop).unwrap();

        assert_eq!(incoming, Incoming::Stopped);
    }

    #[test]
    fn no_wait_on_the_transport_runs_past_the_deadline() {
        // Closer than the next look at the stop signal, so that the deadline
        // is what bounds the wait.
        const WAIT: Duration = Duration::from_millis(20);
        let mut peer = ScriptedPeer::silent();
        let waits = Arc::clone(&peer.waits);

        recv(&mut peer, Some(Instant::now() + WAIT), &StopSignal::new()).unwrap();

        let waits = waits.lock().unwrap();
        assert!(!waits.is_empty(), "the transport was never asked");
        assert!(
            waits.iter().all(|wait| *wait <= WAIT),
            "one of {waits:?} ran past the deadline"
        );
    }

    #[test]
    fn the_orderly_end_of_the_connection_ends_the_wait() {
        let mut peer = ScriptedPeer::saying([Received::Ended]);

        let incoming = recv(&mut peer, None, &StopSignal::new()).unwrap();

        assert_eq!(incoming, Incoming::Ended);
    }
}

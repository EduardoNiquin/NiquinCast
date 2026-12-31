//! Puts protocol messages on a transport and takes them off it.

use std::time::{Duration, Instant};

use cast_proto::Message;
use cast_transport::{
    Delivery, MessageReceiver, MessageSender, ReceiveLimits, Received, TransportError,
};

use crate::{SessionError, StopSignal};

/// Largest message of each delivery class, as specified in
/// `docs/protocol.md`.
const MAX_RELIABLE_LEN: usize = 64 * 1024;
/// The same of what a host sends: the largest shape of a pointer, and room
/// for what is said of it.
const MAX_RELIABLE_FROM_A_HOST: usize = 96 * 1024;
const MAX_UNRELIABLE_LEN: usize = 64 * 1024 * 1024;

/// What a host accepts from a client, which sends it no video.
pub(crate) const HOST_RECEIVES: ReceiveLimits = ReceiveLimits {
    reliable: MAX_RELIABLE_LEN,
    unreliable: 0,
    tailroom: 0,
};

/// What a client accepts from a host. A frame reaches the decoder in the
/// memory of its message, which has the room a decoder reads past the end
/// of a bitstream.
pub(crate) const CLIENT_RECEIVES: ReceiveLimits = ReceiveLimits {
    reliable: MAX_RELIABLE_FROM_A_HOST,
    unreliable: MAX_UNRELIABLE_LEN,
    tailroom: cast_codec::BITSTREAM_PADDING,
};

/// How long a side waits to learn from the receiving half how a connection
/// ended, once sending on it has failed.
pub(crate) const VERDICT_PATIENCE: Duration = Duration::from_secs(1);

/// How a wait for a message ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Incoming {
    /// A message arrived. With it, the number of bytes it took on the
    /// transport and the moment the transport had all of them.
    Message(Message, usize, Instant),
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
/// a peer that never pauses cannot keep a pipeline running. A message that
/// is already waiting is taken even when the deadline has passed, so a
/// deadline of now asks what the peer has said so far.
pub(crate) fn recv(
    receiver: &mut dyn MessageReceiver,
    deadline: Option<Instant>,
    stop: &StopSignal,
) -> Result<Incoming, SessionError> {
    loop {
        if stop.is_requested() {
            return Ok(Incoming::Stopped);
        }
        let timeout = deadline.map_or(StopSignal::CHECK_INTERVAL, |deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            left.min(StopSignal::CHECK_INTERVAL)
        });

        match receiver.recv(timeout)? {
            Received::Message(bytes, arrived) => {
                let len = bytes.len();
                let message = Message::decode(bytes)?;
                return Ok(Incoming::Message(message, len, arrived));
            }
            Received::Ended => return Ok(Incoming::Ended),
            // Decided by the clock, not by the wait that just ended: a
            // transport may give up a moment early.
            Received::TimedOut => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Ok(Incoming::TimedOut);
                }
            }
        }
    }
}

/// The delivery class of each message, as specified in `docs/protocol.md`.
const fn delivery_of(message: &Message) -> Delivery {
    match message {
        Message::Hello { .. }
        | Message::KeyframeRequest
        | Message::Missing { .. }
        | Message::Ping { .. }
        | Message::Pong { .. }
        // What a client decodes holds until it says otherwise: it must
        // arrive, and after what it said before.
        | Message::DecodeRate { .. }
        | Message::DisplayRate { .. }
        | Message::Control { .. }
        // What the pointer looks like holds until it changes, and a number
        // means nothing before the shape it stands for.
        | Message::HostPointer(_)
        // A button that is let go of has to come up, and the last place is
        // where the pointer stays: all of it must arrive, in order.
        | Message::Input(_)
        // Each step waits for the one before it.
        | Message::Pairing(_)
        // A gamepad told to stop has to.
        | Message::Rumble(..)
        // The last word of a host: the client waits for nothing after it.
        | Message::Refused(_) => Delivery::Reliable,
        // A frame that arrives late is worthless: a newer one replaces it.
        // So is sound, which leaves through a `PromptSender` for that: here
        // it would wait behind the frames.
        Message::Video(_) | Message::Sound(_) => Delivery::Unreliable,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use cast_frame::{PointerShape, Size};
    use cast_proto::HostPointer;

    use super::*;
    use crate::testing::ScriptedPeer;

    /// Longer than anything here takes: a test that waits it out has failed.
    const PATIENCE: Duration = Duration::from_secs(10);

    #[test]
    fn a_client_accepts_the_largest_shape_of_a_pointer() {
        let side = PointerShape::MOST_SIDE;
        let pixels = vec![0xFF; 4 * 128 * 128];
        let shape = PointerShape::new(Size::new(side, side), (0, 0), pixels).unwrap();
        let message = Message::HostPointer(HostPointer::LooksNew { number: 0, shape });

        assert!(message.encode().len() <= CLIENT_RECEIVES.reliable);
    }

    fn greeting() -> Message {
        Message::Hello {
            version: 7,
            codecs: Vec::new(),
            window: None,
        }
    }

    #[test]
    fn a_message_comes_decoded_with_its_size_and_the_moment_it_arrived() {
        let bytes = greeting().encode();
        let len = bytes.len();
        let arrived = Instant::now();
        let mut peer = ScriptedPeer::saying([Received::Message(bytes, arrived)]);

        let incoming = recv(&mut peer, None, &StopSignal::new()).unwrap();

        assert_eq!(incoming, Incoming::Message(greeting(), len, arrived));
    }

    #[test]
    fn a_message_that_is_waiting_is_taken_although_the_deadline_has_passed() {
        let mut peer =
            ScriptedPeer::saying([Received::Message(greeting().encode(), Instant::now())]);

        let incoming = recv(&mut peer, Some(Instant::now()), &StopSignal::new()).unwrap();

        assert!(
            matches!(incoming, Incoming::Message(..)),
            "the peer was not heard: {incoming:?}"
        );
    }

    #[test]
    fn a_deadline_that_has_passed_asks_once_and_does_not_wait() {
        let mut peer = ScriptedPeer::silent();
        let waits = Arc::clone(&peer.waits);

        let incoming = recv(&mut peer, Some(Instant::now()), &StopSignal::new()).unwrap();

        assert_eq!(incoming, Incoming::TimedOut);
        assert_eq!(*waits.lock().unwrap(), [Duration::ZERO]);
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
            waits.iter().all(|wait| *wait <= StopSignal::CHECK_INTERVAL),
            "a stop would have gone unnoticed for one of {waits:?}"
        );
    }

    #[test]
    fn a_requested_stop_is_noticed_before_a_message_that_is_waiting() {
        let mut peer =
            ScriptedPeer::saying([Received::Message(greeting().encode(), Instant::now())]);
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

//! In-process transport backed by bounded queues.
//!
//! It connects a host and a client pipeline living in the same process, which
//! is what tests and CI need: no sockets, no ports, no flakiness.
//! Both delivery classes behave as reliable: nothing is ever lost or
//! reordered. A direction is congested while its queue is full, and has
//! no limit on the bytes it carries.

mod listener;

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

pub use self::listener::{LoopbackAddress, LoopbackListener, listen};
use crate::{Connection, Delivery, MessageReceiver, MessageSender, Received, TransportError};

/// Creates the two ends of a connection.
///
/// Each direction holds at most `capacity` unread messages; when it is full,
/// sending blocks until the peer catches up.
#[must_use]
pub fn pair(capacity: NonZeroUsize) -> (Connection, Connection) {
    let (first_sender, second_receiver) = half(capacity);
    let (second_sender, first_receiver) = half(capacity);
    (
        connection(first_sender, first_receiver),
        connection(second_sender, second_receiver),
    )
}

fn half(capacity: NonZeroUsize) -> (LoopbackSender, LoopbackReceiver) {
    let (sender, receiver) = sync_channel(capacity.get());
    let state = Arc::new(QueueState::default());
    (
        LoopbackSender {
            queue: Some(sender),
            state: Arc::clone(&state),
            capacity: capacity.get(),
        },
        LoopbackReceiver {
            queue: receiver,
            state,
            ended: false,
        },
    )
}

fn connection(sender: LoopbackSender, receiver: LoopbackReceiver) -> Connection {
    Connection {
        sender: Box::new(sender),
        receiver: Box::new(receiver),
    }
}

/// What the sender of a queue needs to know about its other end.
#[derive(Default)]
struct QueueState {
    /// Messages sent that the receiver has not taken yet.
    unread: AtomicUsize,
    receiver_gone: AtomicBool,
}

/// What travels through a queue.
enum Item {
    /// A message, and when it was sent: in one process, that is when it
    /// arrived.
    Message(Vec<u8>, Instant),
    /// The sender closed the connection in an orderly way.
    Closed,
}

struct LoopbackSender {
    /// `None` once the connection has been closed from this side.
    queue: Option<SyncSender<Item>>,
    state: Arc<QueueState>,
    capacity: usize,
}

impl MessageSender for LoopbackSender {
    fn send(&mut self, _delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        let queue = self.queue.as_ref().ok_or(TransportError::Closed)?;
        queue
            .send(Item::Message(message, Instant::now()))
            .map_err(|_| peer_gone())?;
        self.state.unread.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn is_congested(&mut self) -> bool {
        !self.state.receiver_gone.load(Ordering::Relaxed)
            && self.state.unread.load(Ordering::Relaxed) >= self.capacity
    }

    /// A queue in memory carries messages of any size as fast as they
    /// come: it has no limit in bytes to find.
    fn capacity(&self) -> Option<u64> {
        None
    }

    fn close(&mut self) -> Result<(), TransportError> {
        match self.queue.take() {
            Some(queue) => queue.send(Item::Closed).map_err(|_| peer_gone()),
            None => Ok(()),
        }
    }
}

fn peer_gone() -> TransportError {
    TransportError::Lost("the peer is gone".to_owned())
}

struct LoopbackReceiver {
    queue: Receiver<Item>,
    state: Arc<QueueState>,
    ended: bool,
}

impl Drop for LoopbackReceiver {
    fn drop(&mut self) {
        self.state.receiver_gone.store(true, Ordering::Relaxed);
    }
}

impl MessageReceiver for LoopbackReceiver {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        if self.ended {
            return Ok(Received::Ended);
        }
        match self.queue.recv_timeout(timeout) {
            Ok(Item::Message(message, arrived)) => {
                self.state.unread.fetch_sub(1, Ordering::Relaxed);
                Ok(Received::Message(message, arrived))
            }
            Ok(Item::Closed) => {
                self.ended = true;
                Ok(Received::Ended)
            }
            Err(RecvTimeoutError::Timeout) => Ok(Received::TimedOut),
            Err(RecvTimeoutError::Disconnected) => Err(TransportError::Lost(
                "the peer went away without closing".to_owned(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::testing::{PATIENCE, bounded};

    const ONE: NonZeroUsize = NonZeroUsize::MIN;

    fn recv(connection: &mut Connection) -> Result<Received, TransportError> {
        connection.receiver.recv(PATIENCE)
    }

    /// The next message `connection` receives, which must come.
    fn message(connection: &mut Connection) -> Vec<u8> {
        match recv(connection) {
            Ok(Received::Message(message, _)) => message,
            other => panic!("expected a message, got {other:?}"),
        }
    }

    fn send(connection: &mut Connection, message: &[u8]) -> Result<(), TransportError> {
        connection.sender.send(Delivery::Reliable, message.to_vec())
    }

    #[test]
    fn messages_arrive_intact_and_in_order_in_both_directions() {
        let (mut host, mut client) = pair(NonZeroUsize::new(2).unwrap());

        send(&mut host, &[1, 2]).unwrap();
        send(&mut host, &[]).unwrap();
        send(&mut client, &[3]).unwrap();

        assert_eq!(message(&mut client), &[1, 2]);
        assert_eq!(message(&mut client), b"");
        assert_eq!(message(&mut host), &[3]);
    }

    #[test]
    fn a_wait_for_a_message_ends_when_its_time_is_up() {
        const TIMEOUT: Duration = Duration::from_millis(30);
        let (mut host, mut client) = pair(ONE);

        let (outcome, waited, mut client) = bounded(move || {
            let started = Instant::now();
            let outcome = client.receiver.recv(TIMEOUT);
            (outcome, started.elapsed(), client)
        });

        assert_eq!(outcome.unwrap(), Received::TimedOut);
        assert!(waited >= TIMEOUT, "the wait ended after {waited:?}");
        // The connection is as good as before.
        send(&mut host, &[7]).unwrap();
        assert_eq!(message(&mut client), &[7]);
    }

    #[test]
    fn a_message_that_is_waiting_is_taken_without_any_time_to_wait() {
        let (mut host, mut client) = pair(ONE);
        send(&mut host, &[7]).unwrap();

        let outcome = client.receiver.recv(Duration::ZERO).unwrap();

        assert!(
            matches!(&outcome, Received::Message(message, _) if message == &[7]),
            "receiving gave {outcome:?}"
        );
    }

    #[test]
    fn a_message_arrived_when_it_was_sent_however_late_it_is_taken() {
        const LATE: Duration = Duration::from_millis(30);
        let (mut host, mut client) = pair(ONE);
        let before = Instant::now();
        send(&mut host, &[7]).unwrap();
        let after = Instant::now();

        std::thread::sleep(LATE);
        let Received::Message(_, arrived) = recv(&mut client).unwrap() else {
            panic!("the message did not arrive");
        };

        assert!(before <= arrived && arrived <= after);
    }

    #[test]
    fn an_orderly_close_ends_the_stream_after_the_queued_messages() {
        let (mut host, mut client) = pair(NonZeroUsize::new(2).unwrap());

        send(&mut host, &[7]).unwrap();
        host.sender.close().unwrap();
        drop(host);

        assert_eq!(message(&mut client), &[7]);
        assert_eq!(recv(&mut client).unwrap(), Received::Ended);
        assert_eq!(recv(&mut client).unwrap(), Received::Ended);
    }

    #[test]
    fn a_peer_that_goes_away_without_closing_is_reported_as_lost() {
        let (mut host, mut client) = pair(ONE);

        send(&mut host, &[7]).unwrap();
        drop(host);

        assert_eq!(message(&mut client), &[7]);
        assert!(matches!(recv(&mut client), Err(TransportError::Lost(_))));
    }

    #[test]
    fn sending_after_closing_fails() {
        let (mut host, _client) = pair(ONE);

        host.sender.close().unwrap();

        assert!(matches!(send(&mut host, &[7]), Err(TransportError::Closed)));
        assert!(
            host.sender.close().is_ok(),
            "closing twice must be harmless"
        );
    }

    #[test]
    fn closing_towards_a_peer_that_is_gone_fails() {
        let (mut host, client) = pair(ONE);

        drop(client);

        assert!(matches!(host.sender.close(), Err(TransportError::Lost(_))));
    }

    #[test]
    fn a_connection_in_memory_has_no_limit_on_its_rate() {
        let (mut host, _client) = pair(ONE);
        assert_eq!(host.sender.capacity(), None);

        send(&mut host, &vec![0; 100_000]).unwrap();

        assert!(host.sender.is_congested());
        assert_eq!(host.sender.capacity(), None);
    }

    #[test]
    fn a_connection_is_congested_while_its_queue_is_full() {
        let (mut host, mut client) = pair(NonZeroUsize::new(2).unwrap());
        assert!(!host.sender.is_congested());

        send(&mut host, &[1]).unwrap();
        assert!(!host.sender.is_congested());
        send(&mut host, &[2]).unwrap();
        assert!(host.sender.is_congested());

        recv(&mut client).unwrap();
        assert!(!host.sender.is_congested());
    }

    #[test]
    fn a_full_queue_nobody_reads_any_more_is_not_congested() {
        let (mut host, client) = pair(ONE);
        send(&mut host, &[1]).unwrap();
        assert!(host.sender.is_congested());

        drop(client);

        // So that the next send is attempted and reports the loss.
        assert!(!host.sender.is_congested());
        assert!(matches!(
            send(&mut host, &[2]),
            Err(TransportError::Lost(_))
        ));
    }

    #[test]
    fn sending_to_a_peer_that_is_gone_fails() {
        let (mut host, client) = pair(ONE);

        drop(client);

        assert!(matches!(
            send(&mut host, &[7]),
            Err(TransportError::Lost(_))
        ));
    }

    #[test]
    fn a_full_queue_blocks_the_sender_until_the_receiver_reads() {
        let (mut host, mut client) = pair(ONE);
        send(&mut host, &[1]).unwrap();

        let blocked = std::thread::spawn(move || send(&mut host, &[2]).map(|()| host));
        // Long enough for the send to finish if the queue wrongly had room.
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            !blocked.is_finished(),
            "the sender did not wait for room in the queue"
        );

        assert_eq!(message(&mut client), &[1]);
        assert_eq!(message(&mut client), &[2]);
        assert!(blocked.join().unwrap().is_ok());
    }
}

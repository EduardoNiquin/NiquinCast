//! In-process transport backed by bounded queues.
//!
//! It connects a host and a client pipeline living in the same process, which
//! is what tests and CI need: no sockets, no ports, no flakiness.
//! Both delivery classes behave as reliable: nothing is ever lost or
//! reordered. A direction is congested while its queue is full, and has
//! no limit on the bytes it carries.

mod listener;
mod queue;

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use self::listener::{LoopbackAddress, LoopbackListener, listen};
use self::queue::{End, Next, Queue};
use crate::{
    Connection, Delivery, HangUp, MessageReceiver, MessageSender, PromptSender, Received, Route,
    TransportError,
};

/// Creates the two ends of a connection.
///
/// Each direction holds at most `capacity` unread messages; when it is full,
/// sending blocks until the peer catches up. Prompt messages are held apart
/// from them.
#[must_use]
pub fn pair(capacity: NonZeroUsize) -> (Connection, Connection) {
    let (first, second, _) = pair_to_hang_up(capacity);
    (first, second)
}

/// Like [`pair`], with what ends the connection from outside.
fn pair_to_hang_up(capacity: NonZeroUsize) -> (Connection, Connection, LoopbackHangUp) {
    let queues = [(); 2].map(|()| Arc::new(Queue::holding(capacity)));
    let [there, back] = &queues;
    (
        connection(there, back),
        connection(back, there),
        LoopbackHangUp(queues.clone()),
    )
}

/// The end of a connection that sends to the queue `to` and receives from the
/// queue `from`.
fn connection(to: &Arc<Queue>, from: &Arc<Queue>) -> Connection {
    Connection {
        sender: Box::new(LoopbackSender {
            queue: Arc::clone(to),
            other: Arc::clone(from),
            closed: false,
        }),
        receiver: Box::new(LoopbackReceiver {
            queue: Arc::clone(from),
        }),
        route: Route::default(),
    }
}

struct LoopbackSender {
    queue: Arc<Queue>,
    /// That of the other direction.
    other: Arc<Queue>,
    /// Whether the connection has been closed from this side.
    closed: bool,
}

impl MessageSender for LoopbackSender {
    fn send(&mut self, _delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        self.queue
            .put(message, Instant::now())
            .map_err(|_| peer_gone())
    }

    fn is_congested(&mut self) -> bool {
        self.queue.is_full()
    }

    /// A queue in memory carries messages of any size as fast as they
    /// come: it has no limit in bytes to find.
    fn capacity(&self) -> Option<u64> {
        None
    }

    fn was_interrupted(&mut self) -> bool {
        false
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        Box::new(LoopbackPromptSender(Arc::clone(&self.queue)))
    }

    fn hang_up(&self) -> Box<dyn HangUp> {
        Box::new(LoopbackHangUp([&self.queue, &self.other].map(Arc::clone)))
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }
        self.queue.end(End::InOrder).map_err(|_| peer_gone())
    }
}

impl Drop for LoopbackSender {
    fn drop(&mut self) {
        // Changes nothing if it was closed. A peer that is gone does not
        // need to hear of it.
        let _ = self.queue.end(End::Dropped);
    }
}

/// Sends what goes ahead of all else in the queue.
struct LoopbackPromptSender(Arc<Queue>);

impl PromptSender for LoopbackPromptSender {
    fn send(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        self.0.put_first(message, Instant::now()).map_err(|ended| {
            if ended.in_order {
                TransportError::Closed
            } else {
                peer_gone()
            }
        })
    }
}

/// Ends both directions of a connection.
struct LoopbackHangUp([Arc<Queue>; 2]);

impl HangUp for LoopbackHangUp {
    fn hang_up(&self) {
        for queue in &self.0 {
            // Changes nothing if it has ended already.
            let _ = queue.end(End::Dropped);
        }
    }
}

fn peer_gone() -> TransportError {
    TransportError::Lost("the peer is gone".to_owned())
}

struct LoopbackReceiver {
    queue: Arc<Queue>,
}

impl Drop for LoopbackReceiver {
    fn drop(&mut self) {
        self.queue.abandon();
    }
}

impl MessageReceiver for LoopbackReceiver {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        match self.queue.take(timeout) {
            Next::Message(message, sent) => Ok(Received::Message(message, sent)),
            Next::Nothing => Ok(Received::TimedOut),
            Next::End(End::InOrder) => Ok(Received::Ended),
            Next::End(End::Dropped) => Err(TransportError::Lost(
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
    fn either_side_can_be_hung_up_on_by_what_its_sender_gives() {
        for of_the_host in [true, false] {
            let (mut host, mut client) = pair(ONE);
            let one = if of_the_host { &host } else { &client };

            one.sender.hang_up().hang_up();

            for end in [&mut host, &mut client] {
                let received = recv(end);
                assert!(
                    matches!(received, Err(TransportError::Lost(_))),
                    "{received:?}"
                );
            }
        }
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

    #[test]
    fn a_connection_that_is_hung_up_lets_go_of_whoever_waits_on_it() {
        let (mut host, mut client, hang_up) = pair_to_hang_up(ONE);
        send(&mut host, &[1]).unwrap();
        let Connection {
            mut sender,
            mut receiver,
            ..
        } = host;
        let sending = std::thread::spawn(move || sender.send(Delivery::Reliable, vec![2]));
        let receiving = std::thread::spawn(move || receiver.recv(PATIENCE));
        // Long enough for both to wait.
        std::thread::sleep(Duration::from_millis(50));

        hang_up.hang_up();

        let sent = bounded(move || sending.join().unwrap());
        assert!(matches!(sent, Err(TransportError::Lost(_))), "{sent:?}");
        let received = bounded(move || receiving.join().unwrap());
        assert!(matches!(received, Err(TransportError::Lost(_))));
        assert!(matches!(
            send(&mut client, &[3]),
            Err(TransportError::Lost(_))
        ));
    }

    #[test]
    fn a_prompt_message_goes_ahead_of_those_that_wait() {
        let (mut host, mut client) = pair(ONE);
        let mut prompt = host.sender.prompt();

        send(&mut host, &[1]).unwrap();
        prompt.send(vec![2]).unwrap();
        prompt.send(vec![3]).unwrap();

        assert_eq!(message(&mut client), &[2]);
        assert_eq!(message(&mut client), &[3]);
        assert_eq!(message(&mut client), &[1]);
    }

    #[test]
    fn prompt_messages_neither_wait_nor_congest_a_connection_nobody_reads() {
        let (host, mut client) = pair(ONE);

        let mut host = bounded(move || {
            let mut prompt = host.sender.prompt();
            for number in 0..100 {
                prompt.send(vec![number]).unwrap();
            }
            host
        });

        assert!(!host.sender.is_congested());
        host.sender.close().unwrap();
        // The newest of them are those that are kept.
        for number in 92..100 {
            assert_eq!(message(&mut client), &[number]);
        }
        assert_eq!(recv(&mut client).unwrap(), Received::Ended);
    }

    #[test]
    fn prompt_messages_end_with_their_connection() {
        let (mut host, client) = pair(ONE);
        let mut prompt = host.sender.prompt();
        host.sender.close().unwrap();
        assert!(matches!(prompt.send(vec![1]), Err(TransportError::Closed)));
        drop(client);

        let (host, client) = pair(ONE);
        let mut prompt = host.sender.prompt();
        drop(client);
        assert!(matches!(prompt.send(vec![1]), Err(TransportError::Lost(_))));
    }
}

//! In-process transport backed by bounded queues.
//!
//! It connects a host and a client pipeline living in the same process, which
//! is what tests, CI and benchmarks need: no sockets, no ports, no flakiness.
//! Both delivery classes behave as reliable: nothing is ever lost or
//! reordered.

use std::num::NonZeroUsize;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use crate::{Connection, Delivery, MessageReceiver, MessageSender, TransportError};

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
    (
        LoopbackSender {
            queue: Some(sender),
        },
        LoopbackReceiver {
            queue: receiver,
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

/// What travels through a queue.
enum Item {
    Message(Vec<u8>),
    /// The sender closed the connection in an orderly way.
    Closed,
}

struct LoopbackSender {
    /// `None` once the connection has been closed from this side.
    queue: Option<SyncSender<Item>>,
}

impl MessageSender for LoopbackSender {
    fn send(&mut self, _delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        let queue = self.queue.as_ref().ok_or(TransportError::Closed)?;
        queue
            .send(Item::Message(message))
            .map_err(|_| TransportError::Lost("the peer is gone".to_owned()))
    }

    fn close(&mut self) {
        if let Some(queue) = self.queue.take() {
            // If the peer is already gone there is nobody left to tell.
            let _ = queue.send(Item::Closed);
        }
    }
}

struct LoopbackReceiver {
    queue: Receiver<Item>,
    ended: bool,
}

impl MessageReceiver for LoopbackReceiver {
    fn recv(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        if self.ended {
            return Ok(None);
        }
        match self.queue.recv() {
            Ok(Item::Message(message)) => Ok(Some(message)),
            Ok(Item::Closed) => {
                self.ended = true;
                Ok(None)
            }
            Err(_) => Err(TransportError::Lost(
                "the peer went away without closing".to_owned(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const ONE: NonZeroUsize = NonZeroUsize::MIN;

    fn send(connection: &mut Connection, message: &[u8]) -> Result<(), TransportError> {
        connection.sender.send(Delivery::Reliable, message.to_vec())
    }

    #[test]
    fn messages_arrive_intact_and_in_order_in_both_directions() {
        let (mut host, mut client) = pair(NonZeroUsize::new(2).unwrap());

        send(&mut host, &[1, 2]).unwrap();
        send(&mut host, &[]).unwrap();
        send(&mut client, &[3]).unwrap();

        assert_eq!(client.receiver.recv().unwrap(), Some(vec![1, 2]));
        assert_eq!(client.receiver.recv().unwrap(), Some(Vec::new()));
        assert_eq!(host.receiver.recv().unwrap(), Some(vec![3]));
    }

    #[test]
    fn an_orderly_close_ends_the_stream_after_the_queued_messages() {
        let (mut host, mut client) = pair(NonZeroUsize::new(2).unwrap());

        send(&mut host, &[7]).unwrap();
        host.sender.close();
        drop(host);

        assert_eq!(client.receiver.recv().unwrap(), Some(vec![7]));
        assert_eq!(client.receiver.recv().unwrap(), None);
        assert_eq!(client.receiver.recv().unwrap(), None);
    }

    #[test]
    fn a_peer_that_goes_away_without_closing_is_reported_as_lost() {
        let (mut host, mut client) = pair(ONE);

        send(&mut host, &[7]).unwrap();
        drop(host);

        assert_eq!(client.receiver.recv().unwrap(), Some(vec![7]));
        assert!(matches!(
            client.receiver.recv(),
            Err(TransportError::Lost(_))
        ));
    }

    #[test]
    fn sending_after_closing_fails() {
        let (mut host, _client) = pair(ONE);

        host.sender.close();

        assert!(matches!(send(&mut host, &[7]), Err(TransportError::Closed)));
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

        assert_eq!(client.receiver.recv().unwrap(), Some(vec![1]));
        assert_eq!(client.receiver.recv().unwrap(), Some(vec![2]));
        assert!(blocked.join().unwrap().is_ok());
    }
}

//! In-process transport backed by a bounded queue.
//!
//! It connects a host and a client pipeline living in the same process, which
//! is what tests, CI and benchmarks need: no sockets, no ports, no flakiness.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use crate::{MessageReceiver, MessageSender, TransportError};

/// Creates a one-way connection that holds at most `capacity` unread messages.
///
/// When the queue is full, sending blocks until the receiver catches up.
/// Dropping either half closes the connection.
#[must_use]
pub fn channel(capacity: usize) -> (LoopbackSender, LoopbackReceiver) {
    let (sender, receiver) = sync_channel(capacity);
    (
        LoopbackSender { queue: sender },
        LoopbackReceiver { queue: receiver },
    )
}

/// Sending half of a loopback [`channel`].
#[derive(Debug)]
pub struct LoopbackSender {
    queue: SyncSender<Vec<u8>>,
}

impl MessageSender for LoopbackSender {
    fn send(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        self.queue.send(message).map_err(|_| TransportError::Closed)
    }
}

/// Receiving half of a loopback [`channel`].
#[derive(Debug)]
pub struct LoopbackReceiver {
    queue: Receiver<Vec<u8>>,
}

impl MessageReceiver for LoopbackReceiver {
    fn recv(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        // The only receive error is "every sender is gone": a clean close.
        Ok(self.queue.recv().ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_arrive_intact_and_in_order() {
        let (mut sender, mut receiver) = channel(2);

        sender.send(vec![1, 2]).unwrap();
        sender.send(Vec::new()).unwrap();

        assert_eq!(receiver.recv().unwrap(), Some(vec![1, 2]));
        assert_eq!(receiver.recv().unwrap(), Some(Vec::new()));
    }

    #[test]
    fn queued_messages_survive_the_sender_and_then_the_stream_ends() {
        let (mut sender, mut receiver) = channel(1);

        sender.send(vec![7]).unwrap();
        drop(sender);

        assert_eq!(receiver.recv().unwrap(), Some(vec![7]));
        assert_eq!(receiver.recv().unwrap(), None);
    }

    #[test]
    fn sending_to_a_dropped_receiver_fails() {
        let (mut sender, receiver) = channel(1);

        drop(receiver);

        assert_eq!(sender.send(vec![7]), Err(TransportError::Closed));
    }

    #[test]
    fn a_full_queue_blocks_the_sender_until_the_receiver_reads() {
        let (mut sender, mut receiver) = channel(1);
        sender.send(vec![1]).unwrap();

        let blocked = std::thread::spawn(move || sender.send(vec![2]));
        // Long enough for the send to finish if the queue wrongly had room.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !blocked.is_finished(),
            "the sender did not wait for room in the queue"
        );

        assert_eq!(receiver.recv().unwrap(), Some(vec![1]));
        assert_eq!(receiver.recv().unwrap(), Some(vec![2]));
        assert_eq!(blocked.join().unwrap(), Ok(()));
    }
}

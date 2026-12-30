//! What waits between the task that reads a connection and the receiver.
//!
//! It is bounded twice. A few messages may wait, and no more bytes than the
//! largest message takes: a peer that sends the largest there are would
//! otherwise have this side hold as many times that as messages may wait.

use std::sync::Arc;
use std::time::Instant;

use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use super::config::RECEIVE_QUEUE_CAPACITY;
use super::line::Loss;
use crate::ReceiveLimits;

/// What the receiving half of a connection is told.
pub(super) enum Event {
    /// A message.
    Message(Message),
    /// The connection ended in an orderly way.
    Ended,
    /// The connection ended any other way, for the reason given.
    Lost(Loss),
}

/// A message that has waited for the receiver.
pub(super) struct Message {
    pub(super) bytes: Vec<u8>,
    /// When the last of it was read off the connection.
    pub(super) arrived: Instant,
    /// Lets another one wait once this one is taken.
    _room: OwnedSemaphorePermit,
}

/// Where what is read is left for the receiver.
#[derive(Debug, Clone)]
pub(super) struct Queue {
    events: mpsc::Sender<Event>,
    /// Bytes that may still come to wait.
    room: Arc<Semaphore>,
    /// As many as there are when nothing waits.
    most: u32,
}

/// Room in a queue for one message.
pub(super) struct Place<'a> {
    event: mpsc::Permit<'a, Event>,
    room: OwnedSemaphorePermit,
}

impl Queue {
    /// A queue for messages within `limits`, and where they are taken from.
    pub(super) fn within(limits: ReceiveLimits) -> (Self, mpsc::Receiver<Event>) {
        let (events, taken) = mpsc::channel(RECEIVE_QUEUE_CAPACITY);
        // At least one, for a side that accepts nothing but empty messages.
        let most = limits.reliable.max(limits.unreliable).max(1);
        let most = u32::try_from(most).unwrap_or(u32::MAX);
        let room = usize::try_from(most).unwrap_or(usize::MAX);
        let queue = Self {
            events,
            room: Arc::new(Semaphore::new(room.min(Semaphore::MAX_PERMITS))),
            most,
        };
        (queue, taken)
    }

    /// Waits for room for a message of `len` bytes, while the receiver falls
    /// behind. None if it is gone.
    pub(super) async fn place_for(&self, len: usize) -> Option<Place<'_>> {
        // One that is larger than all the room there is waits for all of it.
        let len = u32::try_from(len).unwrap_or(u32::MAX).min(self.most);
        let room = Arc::clone(&self.room).acquire_many_owned(len).await.ok()?;
        let event = self.events.reserve().await.ok()?;
        Some(Place { event, room })
    }

    /// Leaves `event`, which is no message, and waits for it to have a place.
    pub(super) async fn say(&self, event: Event) {
        // Nobody is listening if the receiver is already gone.
        let _ = self.events.send(event).await;
    }
}

impl Place<'_> {
    /// Leaves the message `bytes` here, which `arrived` then.
    pub(super) fn leave(self, bytes: Vec<u8>, arrived: Instant) {
        self.event.send(Event::Message(Message {
            bytes,
            arrived,
            _room: self.room,
        }));
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;

    use super::*;

    const LIMITS: ReceiveLimits = ReceiveLimits {
        reliable: 10,
        unreliable: 1_000,
        tailroom: 0,
    };

    /// Leaves messages of `len` bytes until one has to wait, and says how many
    /// did not.
    fn fill(queue: &Queue, len: usize) -> usize {
        let left = std::iter::from_fn(|| {
            let place = queue.place_for(len).now_or_never()??;
            place.leave(vec![0; len], Instant::now());
            Some(())
        });
        left.count()
    }

    #[test]
    fn no_more_bytes_wait_than_the_largest_message_takes() {
        let (queue, mut taken) = Queue::within(LIMITS);

        assert_eq!(fill(&queue, 1_000), 1);
        // Not even a small one beside it, until it is taken.
        assert_eq!(fill(&queue, 1), 0);
        drop(taken.try_recv());
        assert_eq!(fill(&queue, 300), 3);
    }

    #[test]
    fn no_more_than_a_few_messages_wait_however_small_they_are() {
        let (queue, _taken) = Queue::within(LIMITS);

        assert_eq!(fill(&queue, 0), RECEIVE_QUEUE_CAPACITY);
    }

    #[test]
    fn the_end_is_told_however_many_bytes_wait() {
        let (queue, mut taken) = Queue::within(LIMITS);
        fill(&queue, 1_000);

        assert!(queue.say(Event::Ended).now_or_never().is_some());

        assert!(matches!(taken.try_recv(), Ok(Event::Message(_))));
        assert!(matches!(taken.try_recv(), Ok(Event::Ended)));
    }

    #[test]
    fn nobody_waits_for_a_receiver_that_is_gone() {
        let (queue, taken) = Queue::within(LIMITS);
        fill(&queue, 1_000);

        drop(taken);

        let place = queue.place_for(1_000).now_or_never();
        assert!(place.is_some_and(|place| place.is_none()));
    }
}

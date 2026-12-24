//! The pointer of a client's user, on its way to the host.
//!
//! The thread that presents learns where the pointer is, and must not wait
//! for the connection; the one that receives may be decoding. So a third
//! one sends: only the newest place, since a pointer is wanted where it is
//! and not where it was.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cast_frame::Place;
use cast_proto::Message;

use super::voice::Voice;
use crate::latest::{Latest, Taken};

/// How long the thread that sends waits before it looks again. It is woken
/// by what it waits for, so this only has to end.
const PATIENCE: Duration = Duration::from_secs(1);

/// Where the user points, until the host is told.
pub(super) struct Steering {
    places: Latest<Place>,
    allowed: AtomicBool,
}

impl Steering {
    pub(super) fn new() -> Self {
        Self {
            places: Latest::new(),
            allowed: AtomicBool::new(false),
        }
    }

    /// Takes note of whether the host lets this client control it.
    pub(super) fn allow(&self, allowed: bool) {
        self.allowed.store(allowed, Ordering::Relaxed);
    }

    /// Whether the host lets this client control it now.
    pub(super) fn is_allowed(&self) -> bool {
        self.allowed.load(Ordering::Relaxed)
    }

    /// Takes note that the user points at `place`, which replaces one that
    /// was not sent yet.
    pub(super) fn point_at(&self, place: Place) {
        self.places.put(place);
    }

    /// Tells the host through `voice` where the user points, until this is
    /// finished or the connection has ended.
    pub(super) fn tell(&self, voice: &Voice) {
        loop {
            match self.places.take(PATIENCE) {
                Taken::Value(place) => {
                    // The thread that receives learns how the connection
                    // ended, and says so.
                    if voice.say(&Message::Pointer(place)).is_err() {
                        return;
                    }
                }
                Taken::Nothing => {}
                Taken::Finished => return,
            }
        }
    }

    /// Says that nothing more is to be told.
    pub(super) fn finish(&self) {
        self.places.finish();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;

    use cast_transport::{Delivery, MessageSender, TransportError};

    use super::*;

    /// A connection that takes a message each time its test lets it.
    struct Narrow {
        lets: mpsc::Receiver<()>,
        /// Told when a message waits to be taken.
        waits: mpsc::Sender<()>,
        took: Arc<Mutex<Vec<Message>>>,
    }

    impl MessageSender for Narrow {
        fn send(&mut self, _: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
            let _ = self.waits.send(());
            let let_through = self.lets.recv_timeout(Duration::from_secs(10));
            let_through.map_err(|_| TransportError::Closed)?;
            let message = Message::decode(message).unwrap();
            self.took.lock().unwrap().push(message);
            Ok(())
        }

        fn is_congested(&mut self) -> bool {
            false
        }

        fn capacity(&self) -> Option<u64> {
            None
        }

        fn close(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn a_slow_connection_is_told_the_newest_place_and_not_the_way_there() {
        let (let_through, lets) = mpsc::channel();
        let (waits, waiting) = mpsc::channel();
        let took = Arc::default();
        let voice = Voice::new(Box::new(Narrow {
            lets,
            waits,
            took: Arc::clone(&took),
        }));
        let steering = Steering::new();
        let place = |x: u16| Place { x, y: 0 };

        thread::scope(|threads| {
            threads.spawn(|| steering.tell(&voice));
            steering.point_at(place(0));
            // The first is on its way, and the others come meanwhile.
            let first = waiting.recv_timeout(Duration::from_secs(10));
            for x in 1..100 {
                steering.point_at(place(x));
            }
            let _ = let_through.send(());
            let _ = let_through.send(());
            steering.finish();
            drop(let_through);
            first.unwrap();
        });

        let expected = [place(0), place(99)].map(Message::Pointer);
        assert_eq!(*took.lock().unwrap(), expected);
    }
}

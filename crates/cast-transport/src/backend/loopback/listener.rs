//! A host in this process that waits for clients in the same one.

use std::num::NonZeroUsize;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use cast_identity::Fingerprint;

use super::pair_to_hang_up;
use crate::{Accepted, Connection, Listener};

/// Creates a listener and the address its clients connect to.
///
/// Its connections are those of [`pair`](super::pair), with room for `capacity` messages
/// each way. Any number of clients may wait: they are the program's own.
#[must_use]
pub fn listen(capacity: NonZeroUsize) -> (LoopbackListener, LoopbackAddress) {
    let (arriving, arrived) = channel();
    let address = LoopbackAddress {
        arriving: arriving.clone(),
        capacity,
    };
    let listener = LoopbackListener {
        arrived,
        _open: arriving,
    };
    (listener, address)
}

/// Accepts the clients that connect to its [`LoopbackAddress`].
#[derive(Debug)]
pub struct LoopbackListener {
    arrived: Receiver<Accepted>,
    /// Keeps a wait for a client a wait when every address is gone.
    _open: Sender<Accepted>,
}

impl Listener for LoopbackListener {
    fn accept(&mut self, timeout: Duration) -> Option<Accepted> {
        self.arrived.recv_timeout(timeout).ok()
    }
}

/// Where a [`LoopbackListener`] is reached.
#[derive(Debug, Clone)]
pub struct LoopbackAddress {
    arriving: Sender<Accepted>,
    capacity: NonZeroUsize,
}

impl LoopbackAddress {
    /// Connects as the client whose fingerprint is `client`, which is taken
    /// at its word. If the listener is gone, the connection is lost.
    #[must_use]
    pub fn connect(&self, client: Fingerprint) -> Connection {
        let (host, connection, hang_up) = pair_to_hang_up(self.capacity);
        // Not taken by anyone, the end of the host is dropped here.
        let _ = self.arriving.send(Accepted {
            connection: host,
            client,
            hang_up: Box::new(hang_up),
        });
        connection
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::testing::{PATIENCE, bounded};
    use crate::{Delivery, Received, TransportError};

    const ONE: NonZeroUsize = NonZeroUsize::MIN;

    #[test]
    fn clients_are_accepted_in_the_order_they_came_each_as_who_it_is() {
        let (mut listener, address) = listen(ONE);
        let names = [Fingerprint::from([1; 32]), Fingerprint::from([2; 32])];
        let mut clients = names.map(|name| address.connect(name));

        for (name, client) in names.into_iter().zip(&mut clients) {
            let mut accepted = listener.accept(PATIENCE).expect("no client arrived");
            assert_eq!(accepted.client, name);

            // And the connection is the one to that client.
            let hello = name.to_string().into_bytes();
            let sender = &mut accepted.connection.sender;
            sender.send(Delivery::Reliable, hello.clone()).unwrap();
            let received = client.receiver.recv(PATIENCE).unwrap();
            assert!(matches!(received, Received::Message(said, _) if said == hello));
        }
    }

    #[test]
    fn a_wait_for_a_client_takes_its_time_although_none_can_come_any_more() {
        const TIMEOUT: Duration = Duration::from_millis(30);
        let (mut listener, address) = listen(ONE);
        drop(address);

        let (nobody, waited) = bounded(move || {
            let started = Instant::now();
            let nobody = listener.accept(TIMEOUT);
            (nobody, started.elapsed())
        });

        assert!(nobody.is_none());
        assert!(waited >= TIMEOUT, "the wait ended after {waited:?}");
    }

    #[test]
    fn a_client_that_comes_when_nobody_listens_any_more_finds_its_connection_lost() {
        let (listener, address) = listen(ONE);
        drop(listener);

        let mut client = address.connect(Fingerprint::from([1; 32]));

        let received = client.receiver.recv(PATIENCE);
        assert!(matches!(received, Err(TransportError::Lost(_))));
    }
}

//! What a client says to its host, on whichever thread.

use std::sync::{Mutex, MutexGuard, PoisonError};

use cast_proto::Message;
use cast_transport::{MessageSender, TransportError};

use crate::messaging;

/// The sending half of a connection, which the threads of a client share.
/// One of them waits while another says something.
pub(super) struct Voice(Mutex<Box<dyn MessageSender>>);

impl Voice {
    pub(super) fn new(sender: Box<dyn MessageSender>) -> Self {
        Self(Mutex::new(sender))
    }

    /// Says `message` to the host.
    pub(super) fn say(&self, message: &Message) -> Result<(), TransportError> {
        messaging::send(self.sender().as_mut(), message).map(drop)
    }

    /// Ends the connection in an orderly way.
    pub(super) fn close(&self) -> Result<(), TransportError> {
        self.sender().close()
    }

    fn sender(&self) -> MutexGuard<'_, Box<dyn MessageSender>> {
        // A thread that panicked while it said something ends the stream.
        // What is said until then is no worse for it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

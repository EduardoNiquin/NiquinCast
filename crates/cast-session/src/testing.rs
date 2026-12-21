//! Scripted peers for the unit tests of this crate, which may not name a
//! transport backend.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cast_transport::{
    Connection, Delivery, MessageReceiver, MessageSender, Received, TransportError,
};

/// Longer than anything a test waits for: one that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(10);

/// More receives than any test makes. A caller that asks without ever
/// pausing gets here in no time, long before it could exhaust the memory
/// its waits are recorded in.
const MAX_RECEIVES: usize = 1_000;

/// A peer that says what its script holds and then stays silent, without
/// ever leaving.
///
/// It loses its own patience with a caller that never stops waiting for it,
/// or that asks again and again without waiting at all, so that such a
/// caller fails its test instead of hanging it.
pub(crate) struct ScriptedPeer {
    script: VecDeque<Received>,
    /// For how long it has been waited for in silence.
    silence: Duration,
    /// The time each receive was allowed to take, in the order they were
    /// made.
    pub(crate) waits: Arc<Mutex<Vec<Duration>>>,
}

impl ScriptedPeer {
    pub(crate) fn saying(script: impl IntoIterator<Item = Received>) -> Self {
        Self {
            script: script.into_iter().collect(),
            silence: Duration::ZERO,
            waits: Arc::default(),
        }
    }

    pub(crate) fn silent() -> Self {
        Self::saying([])
    }

    /// A connection to this peer, which takes whatever is sent to it.
    pub(crate) fn connection(self) -> Connection {
        Connection {
            sender: Box::new(Sink),
            receiver: Box::new(self),
        }
    }
}

impl MessageReceiver for ScriptedPeer {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        let receives = {
            let mut waits = self.waits.lock().unwrap();
            waits.push(timeout);
            waits.len()
        };
        assert!(
            receives <= MAX_RECEIVES,
            "asked {receives} times: the wait for this peer never ends"
        );
        if let Some(next) = self.script.pop_front() {
            return Ok(next);
        }
        self.silence = self.silence.saturating_add(timeout);
        assert!(
            self.silence < PATIENCE,
            "the wait for a silent peer never ended"
        );
        std::thread::sleep(timeout);
        Ok(Received::TimedOut)
    }
}

/// Takes every message and delivers none.
struct Sink;

impl MessageSender for Sink {
    fn send(&mut self, _delivery: Delivery, _message: Vec<u8>) -> Result<(), TransportError> {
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

//! The sending half of a connection that has more than one way.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;

use super::super::line::Loss;
use super::super::patience::{NOT_TAKING, while_acknowledging};
use super::super::prompt;
use super::super::sender::length_of;
use super::{Farewell, Owner, State, Way, Ways, WaysHangUp, Which};
use crate::{Delivery, HangUp, MessageSender, PromptSender, TransportError};

pub(super) struct WaysSender {
    owner: Arc<Owner>,
    closed: bool,
}

impl WaysSender {
    pub(super) fn new(owner: Arc<Owner>) -> Self {
        Self {
            owner,
            closed: false,
        }
    }
}

impl MessageSender for WaysSender {
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        length_of(&message)?;
        let Owner { ways, endpoint } = &*self.owner;
        endpoint.runtime.block_on(async {
            match delivery {
                Delivery::Reliable => ways.add(message).await,
                Delivery::Unreliable => {
                    let way = ways.current()?;
                    let sent = way.datagrams.lock().await.send(&message).await;
                    ways.unless_moved(&way, sent).await
                }
            }
        })
    }

    fn is_congested(&mut self) -> bool {
        // The next send says how the connection ended.
        let Ok(way) = self.owner.ways.current() else {
            return false;
        };
        way.datagrams.blocking_lock().is_congested()
    }

    fn capacity(&self) -> Option<u64> {
        let way = self.owner.ways.current().ok()?;
        let found = way.datagrams.blocking_lock().capacity();
        // Whoever sends would take a way of which nothing is known for one that
        // carries all it did before, and begin with a picture that takes this
        // one seconds.
        found.or_else(|| {
            let went_back =
                self.owner.ways.state().over > 0 && matches!(way.which, Which::First(_));
            went_back.then(|| let_through(&way.line.connection))
        })
    }

    fn was_interrupted(&mut self) -> bool {
        std::mem::take(&mut self.owner.ways.state().interrupted)
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        Box::new(WaysPromptSender(Arc::clone(&self.owner)))
    }

    fn hang_up(&self) -> Box<dyn HangUp> {
        Box::new(WaysHangUp(Arc::clone(&self.owner.ways)))
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }
        let Owner { ways, endpoint } = &*self.owner;
        endpoint.runtime.block_on(ways.deliver())?;
        ways.finish(Ok(()));
        Ok(())
    }
}

/// Bits a second that `connection` lets through while it has not found what
/// it carries. Its window is twice what leaves in a round trip.
fn let_through(connection: &quinn::Connection) -> u64 {
    let window = connection.congestion_state().window();
    let round_trip = connection.rtt().max(Duration::from_millis(1));
    let millis = u64::try_from(round_trip.as_millis()).unwrap_or(u64::MAX);
    window.saturating_mul(8 * 1_000 / 2) / millis
}

impl Drop for WaysSender {
    /// A sender dropped without being closed tells the peer right away that
    /// the connection is lost, even while the receiving half lives on.
    fn drop(&mut self) {
        if !self.closed {
            self.owner.let_go();
        }
    }
}

impl Ways {
    /// The way by which messages go now.
    ///
    /// # Errors
    ///
    /// Returns how the connection ended, once it has.
    fn current(&self) -> Result<Arc<Way>, TransportError> {
        let state = self.state();
        match state.error() {
            Some(error) => Err(error),
            None => state.current().cloned().ok_or(TransportError::Closed),
        }
    }

    /// Adds a reliable message to those the peer has to confirm. Waits
    /// while there is no room for it, as long as the peer goes on confirming.
    async fn add(&self, message: Vec<u8>) -> Result<(), TransportError> {
        let message = Bytes::from(message);
        loop {
            let mut oldest = None;
            let step = self.until(|state| {
                if let Some(error) = state.error() {
                    return Some(Err(error));
                }
                if state.unconfirmed.has_room_for(message.len()) {
                    state.unconfirmed.add(message.clone());
                    return Some(Ok(true));
                }
                let first = state.unconfirmed.first();
                (*oldest.get_or_insert(first) != first).then_some(Ok(false))
            });
            match tokio::time::timeout(self.stall_timeout, step).await {
                Ok(Ok(true)) => break,
                Ok(Ok(false)) => {}
                Ok(Err(error)) => return Err(error),
                Err(_) => return Err(self.current()?.line.give_up(Loss::gone(NOT_TAKING))),
            }
        }
        self.tell();
        Ok(())
    }

    /// What became of an unreliable message that `way` had `sent` so. If the
    /// way ended before it left, but not the connection, it was lost as any
    /// may be.
    async fn unless_moved(
        &self,
        way: &Way,
        sent: Result<(), TransportError>,
    ) -> Result<(), TransportError> {
        let Err(failure) = sent else { return Ok(()) };
        if matches!(failure, TransportError::MessageTooLarge { .. }) {
            return Err(failure);
        }
        self.until(|state| match state.error() {
            Some(error) => Some(Err(error)),
            None => (!state.goes_by(way.which)).then_some(Ok(())),
        })
        .await
    }

    /// Waits until everything sent has been delivered: the datagrams have
    /// left, and the peer has acknowledged the end of the reliable messages,
    /// by whichever way that takes.
    async fn deliver(&self) -> Result<(), TransportError> {
        let over = |state: &State| state.farewell == Farewell::Heard || state.ended.is_some();
        while !over(&self.state()) {
            let way = self.current()?;
            let drained = async { way.datagrams.lock().await.drained().await };
            while_acknowledging(&way.line, drained).await?;
            self.state().farewell.say();
            self.tell();
            let done = self.until(|state| (over(state) || !state.goes_by(way.which)).then_some(()));
            while_acknowledging(&way.line, done).await?;
        }
        match self.state().ended.clone() {
            Some(Err(loss)) => Err(loss.into()),
            Some(Ok(())) | None => Ok(()),
        }
    }
}

/// Sends prompt messages by the way that messages go by.
struct WaysPromptSender(Arc<Owner>);

impl PromptSender for WaysPromptSender {
    fn send(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        let ways = &self.0.ways;
        let way = ways.current()?;
        match prompt::send(&way.line, &way.outgoing, &message) {
            Err(failure @ TransportError::MessageTooLarge { .. }) => Err(failure),
            // One that is lost with its way is lost as any may be. If that was
            // the last way, the next message says so.
            Ok(()) | Err(_) => Ok(()),
        }
    }
}

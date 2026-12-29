//! The sending half of a connection that has more than one way.

use std::sync::{Arc, PoisonError};

use bytes::Bytes;

use super::super::patience::{NOT_TAKING, while_acknowledging};
use super::super::prompt;
use super::super::sender::length_of;
use super::{Owner, State, Way, Ways};
use crate::{Delivery, MessageSender, PromptSender, TransportError};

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
                    let mut datagrams =
                        way.datagrams.lock().unwrap_or_else(PoisonError::into_inner);
                    #[allow(
                        clippy::await_holding_lock,
                        reason = "only this half locks it, one call at a time"
                    )]
                    let sent = datagrams.send(&message).await;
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
        let mut datagrams = way.datagrams.lock().unwrap_or_else(PoisonError::into_inner);
        datagrams.is_congested()
    }

    fn capacity(&self) -> Option<u64> {
        let way = self.owner.ways.current().ok()?;
        let datagrams = way.datagrams.lock().unwrap_or_else(PoisonError::into_inner);
        datagrams.capacity()
    }

    fn was_interrupted(&mut self) -> bool {
        std::mem::take(&mut self.owner.ways.state().interrupted)
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        Box::new(WaysPromptSender(Arc::clone(&self.owner)))
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }
        let Owner { ways, endpoint } = &*self.owner;
        endpoint.runtime.block_on(ways.deliver())?;
        ways.finish(Ok(()));
        ways.state().close_what_is_left();
        Ok(())
    }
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
                Err(_) => return Err(self.current()?.line.give_up(NOT_TAKING)),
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
            None => (!state.goes_by(way.number)).then_some(Ok(())),
        })
        .await
    }

    /// Waits until everything sent has been delivered: the datagrams have
    /// left, and the peer has acknowledged the end of the reliable messages,
    /// by whichever way that takes.
    async fn deliver(&self) -> Result<(), TransportError> {
        let over = |state: &State| state.delivered || state.ended.is_some();
        while !over(&self.state()) {
            let way = self.current()?;
            let drained = async {
                #[allow(
                    clippy::await_holding_lock,
                    reason = "only this half locks it, one call at a time"
                )]
                way.datagrams
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drained()
                    .await;
            };
            while_acknowledging(&way.line, drained).await?;
            self.state().finishing = true;
            self.tell();
            let done =
                self.until(|state| (over(state) || !state.goes_by(way.number)).then_some(()));
            while_acknowledging(&way.line, done).await?;
        }
        match self.state().ended.clone() {
            Some(Err(reason)) => Err(TransportError::Lost(reason)),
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
            Ok(()) => Ok(()),
            Err(failure @ TransportError::MessageTooLarge { .. }) => Err(failure),
            // Lost with its way. If that was the last one, the next says so.
            Err(_) => Ok(()),
        }
    }
}

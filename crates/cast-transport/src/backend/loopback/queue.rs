//! What one end of a connection in memory has sent the other.

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Prompt messages that may wait. Beyond them the oldest is lost.
const MOST_PROMPT: usize = 8;

/// The messages one way, from one sending end to one receiving end.
#[derive(Debug)]
pub(super) struct Queue {
    capacity: usize,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    /// Messages, and when each was sent: in one process, that is when it
    /// arrived.
    messages: VecDeque<(Vec<u8>, Instant)>,
    /// The same of prompt messages, which are taken first.
    prompt: VecDeque<(Vec<u8>, Instant)>,
    /// How the sender ended the connection, once it has.
    ended: Option<End>,
    receiver_gone: bool,
}

/// How a sender ended the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    /// It closed it.
    InOrder,
    /// It went away without closing it.
    Dropped,
}

/// Nothing more can be sent.
#[derive(Debug)]
pub(super) struct Over {
    /// Whether that is because this side closed the connection.
    pub(super) in_order: bool,
}

/// What a wait for a message ended with.
#[derive(Debug)]
pub(super) enum Next {
    /// The next message, and when it was sent.
    Message(Vec<u8>, Instant),
    Nothing,
    /// Every message was taken, and no more will come.
    End(End),
}

impl Queue {
    /// A queue in which `capacity` messages may wait.
    pub(super) fn holding(capacity: NonZeroUsize) -> Self {
        Self {
            capacity: capacity.get(),
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    /// Adds `message`, once there is room for it.
    pub(super) fn put(&self, message: Vec<u8>, now: Instant) -> Result<(), Over> {
        let no_room =
            |state: &mut State| state.open().is_ok() && state.messages.len() >= self.capacity;
        let mut state = self
            .changed
            .wait_while(self.state(), no_room)
            .unwrap_or_else(PoisonError::into_inner);
        state.open()?;
        state.messages.push_back((message, now));
        drop(state);
        self.changed.notify_all();
        Ok(())
    }

    /// Adds `message` ahead of those that are not prompt, at once.
    pub(super) fn put_first(&self, message: Vec<u8>, now: Instant) -> Result<(), Over> {
        let mut state = self.state();
        state.open()?;
        if state.prompt.len() >= MOST_PROMPT {
            state.prompt.pop_front();
        }
        state.prompt.push_back((message, now));
        drop(state);
        self.changed.notify_all();
        Ok(())
    }

    /// Whether a message sent now would wait for room, and somebody may
    /// still make some.
    pub(super) fn is_full(&self) -> bool {
        let state = self.state();
        !state.receiver_gone && state.messages.len() >= self.capacity
    }

    /// Ends the connection for the sender, unless it has ended already.
    pub(super) fn end(&self, end: End) -> Result<(), Over> {
        let mut state = self.state();
        state.open()?;
        state.ended = Some(end);
        drop(state);
        self.changed.notify_all();
        Ok(())
    }

    /// Ends the connection for the receiver.
    pub(super) fn abandon(&self) {
        self.state().receiver_gone = true;
        self.changed.notify_all();
    }

    /// Takes the next message, waiting for it up to `timeout`.
    pub(super) fn take(&self, timeout: Duration) -> Next {
        let nothing_yet = |state: &mut State| {
            state.prompt.is_empty() && state.messages.is_empty() && state.ended.is_none()
        };
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.state(), timeout, nothing_yet)
            .unwrap_or_else(PoisonError::into_inner);
        let next = state.prompt.pop_front();
        let Some((message, sent)) = next.or_else(|| state.messages.pop_front()) else {
            return state.ended.map_or(Next::Nothing, Next::End);
        };
        drop(state);
        self.changed.notify_all();
        Next::Message(message, sent)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state whole, so it is usable even if a
        // thread panicked while it held it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Whether messages can still be sent.
    fn open(&self) -> Result<(), Over> {
        if self.ended.is_none() && !self.receiver_gone {
            return Ok(());
        }
        Err(Over {
            in_order: self.ended == Some(End::InOrder),
        })
    }
}

//! Whose turn it is between this side and an encoder that works on its own.
//!
//! An asynchronous transform of Media Foundation says when it wants a
//! picture and when it has a frame, and refuses either at any other time.
//! It says so whenever it likes: it may want the next picture before the
//! frame of the last one is ready, or several at once.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// What an encoder says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Event {
    /// It takes one more picture.
    WantsPicture,
    /// It has one more frame.
    HasFrame,
    /// It is broken, and why.
    Failed(String),
}

/// How long an encoder may take to say what is waited for. The first frame
/// of a stream takes a tenth of a second, any other some milliseconds; one
/// that takes this long holds pictures back, or is stuck.
const PATIENCE: Duration = Duration::from_secs(2);

/// What an encoder has said and nobody has acted on yet.
#[derive(Debug)]
pub(super) struct Turns {
    events: Receiver<Event>,
    /// The pictures it still takes.
    wanted: u32,
    /// The frames it still has.
    ready: u32,
    patience: Duration,
}

impl Turns {
    /// The turns of the encoder whose `events` these are.
    pub(super) const fn new(events: Receiver<Event>) -> Self {
        Self {
            events,
            wanted: 0,
            ready: 0,
            patience: PATIENCE,
        }
    }

    /// Waits until the encoder takes a picture, which it is then given.
    pub(super) fn wait_to_give(&mut self) -> Result<(), TurnError> {
        self.wait("ask for a picture", |turns| &mut turns.wanted)
    }

    /// Waits until the encoder has a frame, which is then taken.
    pub(super) fn wait_to_take(&mut self) -> Result<(), TurnError> {
        self.wait("make a frame of a picture", |turns| &mut turns.ready)
    }

    /// Waits until the encoder has said once more what `count` counts, and
    /// takes that one off.
    fn wait(
        &mut self,
        waited_for: &'static str,
        count: impl Fn(&mut Self) -> &mut u32,
    ) -> Result<(), TurnError> {
        let deadline = Instant::now() + self.patience;
        while *count(self) == 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(Event::WantsPicture) => self.wanted += 1,
                Ok(Event::HasFrame) => self.ready += 1,
                Ok(Event::Failed(why)) => return Err(TurnError::Failed(why)),
                Err(RecvTimeoutError::Timeout) => return Err(TurnError::Silent(waited_for)),
                Err(RecvTimeoutError::Disconnected) => return Err(TurnError::Gone),
            }
        }
        *count(self) -= 1;
        Ok(())
    }
}

/// Why an encoder's turn did not come.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum TurnError {
    /// It said that it failed.
    #[error("the encoder failed: {0}")]
    Failed(String),
    /// It did not say what was waited for.
    #[error("the encoder did not {0} within {PATIENCE:?}")]
    Silent(&'static str),
    /// Nobody listens to it any more.
    #[error("the encoder says nothing more")]
    Gone,
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// The turns of an encoder that has said `said`, and what it says more
    /// with. It is given little time.
    fn turns(said: &[Event]) -> (Turns, mpsc::Sender<Event>) {
        let (encoder, events) = mpsc::channel();
        for event in said {
            encoder.send(event.clone()).unwrap();
        }
        let turns = Turns {
            patience: Duration::from_millis(20),
            ..Turns::new(events)
        };
        (turns, encoder)
    }

    #[test]
    fn what_an_encoder_says_while_something_else_is_waited_for_is_kept() {
        // It wants two pictures before it has the frame of the first.
        let (mut turns, _encoder) =
            turns(&[Event::WantsPicture, Event::WantsPicture, Event::HasFrame]);

        assert_eq!(turns.wait_to_take(), Ok(()));
        assert_eq!(turns.wait_to_give(), Ok(()));
        assert_eq!(turns.wait_to_give(), Ok(()));
        // Each was said once, and is good for one turn.
        assert!(matches!(turns.wait_to_give(), Err(TurnError::Silent(_))));
        assert!(matches!(turns.wait_to_take(), Err(TurnError::Silent(_))));
    }

    #[test]
    fn an_encoder_that_holds_a_picture_back_is_not_waited_for_without_end() {
        let (mut turns, _encoder) = turns(&[Event::WantsPicture, Event::WantsPicture]);

        turns.wait_to_give().unwrap();

        assert_eq!(
            turns.wait_to_take(),
            Err(TurnError::Silent("make a frame of a picture"))
        );
    }

    #[test]
    fn an_encoder_that_fails_or_is_gone_ends_the_wait() {
        let (mut failed, _encoder) = turns(&[Event::Failed("out of memory".to_owned())]);
        let (mut gone, encoder) = turns(&[]);
        drop(encoder);

        assert_eq!(
            failed.wait_to_give(),
            Err(TurnError::Failed("out of memory".to_owned()))
        );
        assert_eq!(gone.wait_to_give(), Err(TurnError::Gone));
    }

    #[test]
    fn a_frame_that_takes_a_while_is_waited_for() {
        let (encoder, events) = mpsc::channel();
        let mut turns = Turns::new(events);
        let working = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            encoder.send(Event::HasFrame)
        });

        assert_eq!(turns.wait_to_take(), Ok(()));
        working.join().unwrap().unwrap();
    }
}

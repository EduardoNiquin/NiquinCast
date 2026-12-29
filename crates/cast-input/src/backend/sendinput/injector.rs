//! The hand on a Windows machine, and the thread that tends to it.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use super::hand::{Hand, Windows};
use super::repeat::Rhythm;
use crate::{Action, Injector, InputError};

/// Acts on a Windows machine.
///
/// All it holds down is let go of when this is dropped. What Windows does
/// not take then, the thread goes on trying: nobody else would.
#[derive(Debug)]
pub(super) struct TendedHand<W: Windows>(Arc<Tended<W>>);

/// A hand that two threads use in turns.
#[derive(Debug)]
struct Tended<W> {
    state: Mutex<State<W>>,
    /// Told when there may be something due sooner than there was.
    changed: Condvar,
}

#[derive(Debug)]
struct State<W> {
    hand: Hand<W>,
    /// Whether nobody acts any more.
    is_over: bool,
}

impl<W: Windows + Send + 'static> TendedHand<W> {
    /// Acts on `windows`, and has keys repeat by `rhythm`.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Backend`] when there is no thread to be had.
    pub(super) fn on(windows: W, rhythm: Rhythm) -> Result<Self, InputError> {
        let tended = Arc::new(Tended {
            state: Mutex::new(State {
                hand: Hand::on(windows, rhythm),
                is_over: false,
            }),
            changed: Condvar::new(),
        });
        thread::Builder::new()
            .name("cast-input".to_owned())
            .spawn({
                let tended = Arc::clone(&tended);
                move || tended.tend()
            })
            .map_err(|error| InputError::Backend(Box::new(error)))?;
        Ok(Self(tended))
    }
}

impl<W: Windows + Send> Injector for TendedHand<W> {
    fn inject(&mut self, action: Action) -> Result<bool, InputError> {
        let done = self.0.state().hand.act(action, Instant::now());
        if matches!(action, Action::Press(_) | Action::Release(_)) {
            self.0.changed.notify_one();
        }
        // Windows never says that it takes no more for good.
        Ok(done)
    }
}

impl<W: Windows> Drop for TendedHand<W> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.hand.let_go();
        state.is_over = true;
        drop(state);
        // The thread is not waited for: it may have to outlast this.
        self.0.changed.notify_one();
    }
}

impl<W: Windows> Tended<W> {
    fn state(&self) -> MutexGuard<'_, State<W>> {
        // Every change leaves a hand that can be used, so a panic leaves
        // none by halves.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does what the hand has to do by itself, until nobody acts any more
    /// and nothing is left to do.
    fn tend(&self) {
        let mut state = self.state();
        loop {
            state.hand.tend(Instant::now());
            let now = Instant::now();
            state = match state.hand.due(now) {
                Some(due) => {
                    let wait = due.saturating_duration_since(now);
                    let waited = self.changed.wait_timeout(state, wait);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None if state.is_over => return,
                None => {
                    let waited = self.changed.wait(state);
                    waited.unwrap_or_else(PoisonError::into_inner)
                }
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use cast_frame::{Key, Switch};

    use super::super::event::Event;
    use super::super::testing::PlayedWindows;
    use super::*;

    /// Longer than anything here takes: a test that waits it out has failed.
    const PATIENCE: Duration = Duration::from_secs(5);

    const KEY: Switch = Switch::Key(Key(0x04));

    /// Whether `condition` holds within the time a test has.
    fn eventually(condition: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            thread::sleep(Duration::from_millis(1));
        }
        false
    }

    /// A hand whose thread has nothing to do and waits to be told of more.
    fn hand_on(windows: &PlayedWindows) -> TendedHand<PlayedWindows> {
        let hand = TendedHand::on(windows.clone(), Rhythm::of(0, 31)).unwrap();
        thread::sleep(Duration::from_millis(50));
        hand
    }

    #[test]
    fn a_key_that_is_held_is_said_again_until_it_is_let_go_of() {
        let windows = PlayedWindows::default();
        let mut hand = hand_on(&windows);

        assert!(hand.inject(Action::Press(KEY)).unwrap());
        let repeated = eventually(|| windows.taken().len() >= 4);
        assert!(hand.inject(Action::Release(KEY)).unwrap());
        let taken = windows.taken();
        thread::sleep(Duration::from_millis(100));

        assert!(repeated);
        let (up, downs) = taken.split_last().unwrap();
        assert!(matches!(up, Event::Up(_)), "{taken:?}");
        assert!(downs.iter().all(|event| *event == downs[0]), "{taken:?}");
        assert!(matches!(downs[0], Event::Down(_)));
        assert_eq!(windows.taken(), taken);
    }

    #[test]
    fn what_is_held_comes_up_with_the_hand_though_windows_refuses_at_first() {
        let windows = PlayedWindows::default();
        let mut hand = hand_on(&windows);
        assert!(hand.inject(Action::Press(KEY)).unwrap());
        windows.refuse(true);

        drop(hand);
        let refused = windows.taken();
        windows.refuse(false);
        let let_go = eventually(|| windows.taken().len() == 2);
        // Once it has nothing left to do, the thread lets go of Windows.
        let ended = eventually(|| windows.is_let_go_of());

        assert_eq!(refused.len(), 1);
        assert!(let_go && ended, "{:?}", windows.taken());
        assert!(matches!(windows.taken()[1], Event::Up(_)));
    }

    #[test]
    fn a_hand_that_holds_nothing_ends_its_thread() {
        let windows = PlayedWindows::default();

        drop(hand_on(&windows));

        assert!(eventually(|| windows.is_let_go_of()));
    }
}

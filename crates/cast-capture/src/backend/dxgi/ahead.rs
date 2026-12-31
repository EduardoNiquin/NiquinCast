//! Takes the pictures of a display while whoever wants them is busy.
//!
//! A host captures and encodes on one thread. Were the display looked at on
//! that thread alone, a picture that comes while the one before is encoded
//! would wait for the end of that before it is even copied, and a frame would
//! last as long as both take together.
//!
//! So a second thread looks at the display while the first is away, and
//! leaves the newest picture for it. While the first one waits for a picture
//! it looks by itself, and the second does nothing: where the encoder is done
//! before the next picture is due, all is as if there were no second one, and
//! no picture waits for a thread to wake up.
//!
//! The second thread never waits at the display. Direct3D keeps the device to
//! a call that does, and the encoder works on that device meanwhile. It looks
//! and goes, once every [`PAUSE`].

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::follow::{Desktop, Follower};
use crate::{CaptureError, Captured};

/// How long the second thread leaves the display and its device alone
/// between two looks: the most that a picture waits to be noticed. As long is
/// what the first one is given to be back before the other begins.
const PAUSE: Duration = Duration::from_millis(1);

/// Follows a display on the thread that asks for its frames, and on one of its
/// own while nobody asks.
pub(super) struct Ahead<D: Desktop> {
    shared: Arc<Shared<D>>,
    /// Ends when this is dropped.
    thread: Option<JoinHandle<()>>,
}

struct Shared<D: Desktop> {
    state: Mutex<State<D>>,
    /// Told when the display is left alone, and at the end.
    changed: Condvar,
}

struct State<D: Desktop> {
    follower: Follower<D>,
    /// Since when nobody waits for a frame, if nobody does.
    alone_since: Option<Instant>,
    is_over: bool,
}

impl<D: Desktop + Send + 'static> Ahead<D>
where
    D::Screen: Send,
{
    /// Goes on with what `follower` follows.
    ///
    /// # Errors
    ///
    /// Returns a [`CaptureError`] when the system has no thread for it.
    pub(super) fn of(follower: Follower<D>) -> Result<Self, CaptureError> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                follower,
                alone_since: None,
                is_over: false,
            }),
            changed: Condvar::new(),
        });
        let thread = thread::Builder::new()
            .name("capture-ahead".to_owned())
            .spawn({
                let shared = Arc::clone(&shared);
                move || shared.look_ahead()
            })
            .map_err(|failure| CaptureError::Backend(failure.into()))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }
}

impl<D: Desktop> Ahead<D> {
    /// The next frame, or news of the pointer, as [`Follower::next_frame`]
    /// gives them: the newest picture there was meanwhile, if there was one.
    pub(super) fn next_frame(&self, timeout: Duration) -> Result<Captured, CaptureError> {
        // Kept until it is done, so that nobody else looks meanwhile.
        let mut state = self.shared.state();
        let captured = state.follower.next_frame(timeout);
        let now = Instant::now();
        state.follower.left_alone(now);
        state.alone_since = Some(now);
        drop(state);
        self.shared.changed.notify_one();
        captured
    }

    /// Has `with` do something with what follows the display.
    pub(super) fn with<T>(&self, with: impl FnOnce(&mut Follower<D>) -> T) -> T {
        with(&mut self.shared.state().follower)
    }
}

impl<D: Desktop> Drop for Ahead<D> {
    fn drop(&mut self) {
        self.shared.state().is_over = true;
        self.shared.changed.notify_one();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the thread that looks at the display ahead panicked");
        }
    }
}

impl<D: Desktop> Shared<D> {
    /// Looks at the display whenever it is left alone, until all is over.
    fn look_ahead(&self) {
        let mut state = self.state();
        let mut looked: Option<Instant> = None;
        loop {
            let is_idle = |state: &mut State<D>| !state.is_over && state.alone_since.is_none();
            state = self
                .changed
                .wait_while(state, is_idle)
                .unwrap_or_else(PoisonError::into_inner);
            if state.is_over {
                return;
            }
            let now = Instant::now();
            let Some(from) = state.follower.looks_ahead_from(now) else {
                // Until whoever asks next has been here.
                state.alone_since = None;
                continue;
            };
            let rested = looked.max(state.alone_since).map(|since| since + PAUSE);
            let from = rested.map_or(from, |rested| rested.max(from));
            if from > now {
                // Away from the lock: somebody may come for a frame.
                drop(state);
                thread::sleep(from - now);
                state = self.state();
                continue;
            }
            state.follower.look_ahead();
            looked = Some(Instant::now());
        }
    }

    fn state(&self) -> MutexGuard<'_, State<D>> {
        // Every change leaves the state consistent, so it is usable even if
        // the other thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread::ThreadId;

    use cast_frame::{Frame, PixelFormat, Size};

    use super::super::follow::{Failure, Screen, Shown};
    use super::*;
    use crate::{Pictures, Region};

    const NO_WAIT: Duration = Duration::ZERO;
    /// Longer than any of these tests waits: one that waits it out has
    /// failed.
    const PATIENCE: Duration = Duration::from_secs(10);
    /// More looks than there are in that time, one every [`PAUSE`].
    const MOST_LOOKED: usize = 20_000;

    /// What a display shows instead of pictures.
    const AWAY: u32 = u32::MAX;
    const BROKEN: u32 = u32::MAX - 1;

    /// A desktop whose display shows what its test says. A clone is the same.
    #[derive(Debug, Clone, Default)]
    struct Played {
        /// How many pictures it has shown, or what became of it.
        shown: Arc<AtomicU32>,
        looks: Arc<Mutex<Vec<Look>>>,
        /// Who asked for the display.
        asked: Arc<Mutex<Vec<ThreadId>>>,
        epoch: Option<Instant>,
    }

    /// The display was looked at.
    #[derive(Debug, Clone, Copy)]
    struct Look {
        by: ThreadId,
        at: Instant,
        timeout: Duration,
        /// How many pictures it had shown by then.
        seen: u32,
    }

    #[derive(Debug)]
    struct PlayedScreen {
        desktop: Played,
        taken: u32,
    }

    impl Desktop for Played {
        type Screen = PlayedScreen;

        fn open(&mut self) -> Result<PlayedScreen, Failure> {
            self.asked.lock().unwrap().push(thread::current().id());
            Ok(PlayedScreen {
                desktop: self.clone(),
                taken: 0,
            })
        }

        fn keep_to_memory(&mut self) -> bool {
            false
        }

        fn turn_to_the_next(&mut self) -> bool {
            false
        }

        fn turn_to(&mut self, _id: &str) -> bool {
            false
        }

        fn shown(&self) -> Option<&str> {
            None
        }
    }

    impl Screen for PlayedScreen {
        fn next(&mut self, timeout: Duration) -> Result<Shown, Failure> {
            let seen = self.desktop.shown.load(Ordering::SeqCst);
            {
                let mut looks = self.desktop.looks.lock().unwrap();
                assert!(looks.len() < MOST_LOOKED, "looked without end");
                looks.push(Look {
                    by: thread::current().id(),
                    at: Instant::now(),
                    timeout,
                    seen,
                });
            }
            match seen {
                AWAY => Err(Failure::Away("locked".into())),
                BROKEN => Err(Failure::CardLost("the card fell out".into())),
                seen if seen > self.taken => {
                    let pictures = seen - std::mem::replace(&mut self.taken, seen);
                    let pts = self.desktop.epoch.unwrap().elapsed();
                    let data = vec![0; usize::try_from(seen).unwrap() * 4];
                    let frame =
                        Frame::from_packed(Size::new(seen, 1), PixelFormat::Bgrx8, data, pts);
                    Ok(Shown {
                        frame: Some(frame.unwrap()),
                        pictures,
                        pointer: vec![],
                    })
                }
                _ => {
                    thread::sleep(timeout.min(PAUSE));
                    Ok(Shown::default())
                }
            }
        }

        fn region(&self) -> Option<Region> {
            None
        }

        fn refresh_rate(&self) -> Option<NonZeroU32> {
            None
        }
    }

    impl Played {
        /// Shows its first picture, and is followed.
        fn followed() -> (Self, Ahead<Self>) {
            let epoch = Instant::now();
            let desktop = Self {
                epoch: Some(epoch),
                ..Self::default()
            };
            desktop.show(1);
            let follower = Follower::start(desktop.clone(), epoch).unwrap();
            (desktop, Ahead::of(follower).unwrap())
        }

        fn show(&self, what: u32) {
            self.shown.store(what, Ordering::SeqCst);
        }

        /// The looks of the thread that looks ahead.
        fn looks_ahead(&self) -> Vec<Look> {
            let mut looks = self.looks.lock().unwrap().clone();
            looks.retain(|look| look.by != thread::current().id());
            looks
        }

        /// Shows `what`, and waits until it was seen by the thread that looks
        /// ahead, while nobody asks for a frame.
        fn show_and_be_seen(&self, what: u32) {
            self.show(what);
            let until = Instant::now() + PATIENCE;
            while !self.looks_ahead().iter().any(|look| look.seen == what) {
                assert!(Instant::now() < until, "nobody looked ahead");
                thread::sleep(PAUSE);
            }
        }
    }

    /// Which picture is given next.
    fn next(ahead: &Ahead<Played>, timeout: Duration) -> Option<u32> {
        match ahead.next_frame(timeout).unwrap() {
            Captured::Frame(frame) => Some(frame.size().width),
            Captured::TimedOut => None,
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    #[test]
    fn a_picture_that_comes_while_its_taker_is_busy_is_there_when_they_are_back() {
        let (desktop, ahead) = Played::followed();
        assert_eq!(next(&ahead, PATIENCE), Some(1));

        desktop.show_and_be_seen(2);

        // It is not looked for any more: the display is away by now.
        desktop.show(AWAY);
        assert_eq!(next(&ahead, NO_WAIT), Some(2));
    }

    #[test]
    fn the_newest_picture_is_the_next_one_and_no_other_waits() {
        let (desktop, ahead) = Played::followed();
        assert_eq!(next(&ahead, PATIENCE), Some(1));
        ahead.with(Follower::pictures);

        for picture in 2..=4 {
            desktop.show_and_be_seen(picture);
        }

        assert_eq!(next(&ahead, NO_WAIT), Some(4));
        assert_eq!(next(&ahead, NO_WAIT), None);
        let lost = Pictures {
            shown: 3,
            beyond_rate: 0,
            missed: 2,
        };
        assert_eq!(ahead.with(Follower::pictures), lost);
    }

    #[test]
    fn who_looks_ahead_never_waits_at_the_display_nor_looks_before_a_picture_is_due() {
        let (desktop, ahead) = Played::followed();
        let Captured::Frame(first) = ahead.next_frame(PATIENCE).unwrap() else {
            panic!("the first picture did not come");
        };
        let taken = desktop.epoch.unwrap() + first.pts();

        desktop.show_and_be_seen(2);

        let looks = desktop.looks_ahead();
        // The encoder would have to wait for the device as long.
        assert!(looks.iter().all(|look| look.timeout.is_zero()));
        assert!(looks[0].at >= taken + Duration::from_millis(15));
        for pair in looks.windows(2) {
            assert!(pair[1].at - pair[0].at >= PAUSE);
        }
    }

    #[test]
    fn who_waits_for_a_picture_looks_by_themselves() {
        let (desktop, ahead) = Played::followed();
        assert_eq!(next(&ahead, PATIENCE), Some(1));
        let before = desktop.looks_ahead().len();

        // Longer than until the next one is due.
        assert_eq!(next(&ahead, Duration::from_millis(60)), None);

        let own = desktop.looks.lock().unwrap().clone();
        let waited = |look: &&Look| look.by == thread::current().id() && !look.timeout.is_zero();
        assert!(own.iter().filter(waited).count() > 1);
        // One may have been about to begin.
        let after = desktop.looks_ahead();
        let during = after[before..].iter().filter(|look| {
            let next = own.iter().find(|other| other.at > look.at);
            next.is_some_and(|next| next.by == thread::current().id())
        });
        assert!(during.count() <= 1);
    }

    #[test]
    fn a_card_that_was_lost_meanwhile_is_told_to_who_asks_next() {
        let (desktop, ahead) = Played::followed();
        assert_eq!(next(&ahead, PATIENCE), Some(1));

        desktop.show_and_be_seen(BROKEN);
        // The card is back, but the encoder has lost what it had there.
        desktop.show(2);

        let failure = ahead.next_frame(PATIENCE).unwrap_err();
        assert!(
            matches!(&failure, CaptureError::CardLost(cause) if cause.to_string().contains("fell out")),
            "got {failure:?}"
        );
    }

    #[test]
    fn a_display_that_goes_away_meanwhile_is_asked_for_by_who_wants_a_frame() {
        let (desktop, ahead) = Played::followed();
        assert_eq!(next(&ahead, PATIENCE), Some(1));

        desktop.show_and_be_seen(AWAY);
        desktop.show(1);
        // Time enough to ask for it many times.
        thread::sleep(20 * PAUSE);

        assert_eq!(next(&ahead, PATIENCE), Some(1));
        let asked = desktop.asked.lock().unwrap().clone();
        assert_eq!(asked, [thread::current().id(); 2]);
    }
}

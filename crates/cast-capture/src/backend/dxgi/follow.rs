//! Follows a display through what happens to it.
//!
//! Windows takes the picture of a display away from a program whenever
//! something else is shown there: when the display changes its mode or is
//! unplugged, when a program takes the whole of it, and while the desktop
//! is locked or asks for an administrator. The program has to ask for it
//! anew, and is refused for as long as it lasts. To whoever captures, a
//! display that is away is a screen that stands still.

use std::error::Error;
use std::thread;
use std::time::{Duration, Instant};

use cast_frame::Frame;

use super::pace::Pace;
use crate::backend::SCREEN_FRAME_RATE;
use crate::{CaptureError, Captured, Region};

/// How long after asking for a display it is asked for again, while it is
/// away.
const RETRY_AFTER: Duration = Duration::from_millis(100);

/// Where a display is asked for.
pub(super) trait Desktop {
    type Screen: Screen;

    /// Asks for the display anew. The one it gave before is gone by then.
    fn open(&mut self) -> Result<Self::Screen, Failure>;

    /// Gives displays whose pictures are in memory from now on, and says
    /// whether those before may have been others.
    fn keep_to_memory(&mut self) -> bool;
}

/// A display that is there.
pub(super) trait Screen {
    /// The next picture, if one comes within `timeout`. It may give up
    /// sooner. The first picture is what the display shows now, whether or
    /// not it changes.
    fn next(&mut self, timeout: Duration) -> Result<Option<Frame>, Failure>;

    /// The part of the desktop it shows, if the system says.
    fn region(&self) -> Option<Region>;
}

/// Why a display gives no pictures.
#[derive(Debug)]
pub(super) enum Failure {
    /// Something else is shown there. It may come back.
    Away(Box<dyn Error + Send + Sync>),
    /// The graphics card is gone, and all that was made on it.
    Broken(Box<dyn Error + Send + Sync>),
}

impl From<Failure> for CaptureError {
    fn from(failure: Failure) -> Self {
        let (Failure::Away(cause) | Failure::Broken(cause)) = failure;
        Self::Backend(cause)
    }
}

/// Gives the frames of a display, for as long as it is there and every
/// time it comes back.
#[derive(Debug)]
pub(super) struct Follower<D: Desktop> {
    desktop: D,
    /// The display, unless it is away.
    screen: Option<D::Screen>,
    /// The part of the desktop it showed when it was last there.
    region: Option<Region>,
    /// What the timestamps of the frames count from.
    epoch: Instant,
    pace: Pace,
    /// When the display was last asked for.
    asked: Instant,
    /// When it may be asked for again, if not at once.
    retry_at: Option<Instant>,
}

impl<D: Desktop> Follower<D> {
    /// Follows the display of `desktop`, whose frames count from `epoch`.
    /// It has to be there to begin with.
    pub(super) fn start(mut desktop: D, epoch: Instant) -> Result<Self, CaptureError> {
        let asked = Instant::now();
        let screen = desktop.open()?;
        Ok(Self {
            region: screen.region(),
            desktop,
            screen: Some(screen),
            epoch,
            pace: Pace::of(SCREEN_FRAME_RATE),
            asked,
            retry_at: None,
        })
    }

    pub(super) const fn region(&self) -> Option<Region> {
        self.region
    }

    /// Waits up to `timeout` for the next frame. A display that is away
    /// has none.
    pub(super) fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        let started = Instant::now();
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            let early = self.due_in(Instant::now());
            if !early.is_zero() {
                thread::sleep(early.min(left));
                if early >= left {
                    return Ok(Captured::TimedOut);
                }
                continue;
            }
            if let Some(frame) = self.look(left)? {
                return Ok(Captured::Frame(frame));
            }
            if started.elapsed() >= timeout {
                return Ok(Captured::TimedOut);
            }
        }
    }

    /// Takes frames in memory alone from now on. The display is asked for
    /// anew, which gives the picture it shows once more, there.
    pub(super) fn keep_to_memory(&mut self) {
        if self.desktop.keep_to_memory() {
            self.screen = None;
        }
    }

    /// How long from `now` there is no use in looking for a frame.
    fn due_in(&self, now: Instant) -> Duration {
        let retry_at = self.retry_at.filter(|_| self.screen.is_none());
        self.pace
            .due()
            .max(retry_at)
            .map_or(Duration::ZERO, |due| due.saturating_duration_since(now))
    }

    /// Looks for a frame for up to `timeout`, or for the display if it is
    /// away.
    fn look(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        let Some(screen) = &mut self.screen else {
            self.reopen()?;
            return Ok(None);
        };
        match screen.next(timeout) {
            Ok(Some(frame)) => {
                self.pace.taken(self.epoch + frame.pts());
                Ok(Some(frame))
            }
            Ok(None) => Ok(None),
            Err(Failure::Away(cause)) => {
                tracing::info!(%cause, "the display shows something else: it is asked for anew");
                self.screen = None;
                // At once, unless it was only just asked for: one that goes
                // away each time it comes must not keep a processor busy.
                self.retry_at = Some(self.asked + RETRY_AFTER);
                Ok(None)
            }
            Err(broken @ Failure::Broken(_)) => Err(broken.into()),
        }
    }

    /// Asks for the display, which may still be away.
    fn reopen(&mut self) -> Result<(), CaptureError> {
        self.asked = Instant::now();
        match self.desktop.open() {
            Ok(screen) => {
                self.region = screen.region();
                self.screen = Some(screen);
                self.retry_at = None;
                Ok(())
            }
            Err(Failure::Away(cause)) => {
                tracing::debug!(%cause, "the display is still away");
                self.retry_at = Some(self.asked + RETRY_AFTER);
                Ok(())
            }
            Err(broken @ Failure::Broken(_)) => Err(broken.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use cast_frame::{PixelFormat, Size};

    use super::*;

    const NO_WAIT: Duration = Duration::ZERO;
    /// Longer than any of these tests waits: one that waits it out has
    /// failed.
    const PATIENCE: Duration = Duration::from_secs(10);
    /// How often a desktop may be asked for its display. A follower that
    /// never stops asking runs into it.
    const MOST_ASKED: usize = 50;
    /// How often a display that shows nothing new may be looked at, for a
    /// follower that never stops looking.
    const MOST_LOOKED: usize = 1_000;

    /// What happens when a display is asked for something.
    #[derive(Debug, Clone, Copy)]
    enum Event {
        /// It is there, that many pixels wide.
        There(u32),
        /// It shows a new picture.
        Picture,
        /// Nothing new comes.
        Still,
        Away,
        Broken,
    }
    use Event::{Away, Broken, Picture, Still, There};

    /// A desktop on which `events` happen one after the other, whatever is
    /// asked, and then nothing more.
    #[derive(Debug)]
    struct Played {
        events: VecDeque<Event>,
        epoch: Instant,
        in_memory: bool,
        asked: Vec<Instant>,
    }

    #[derive(Debug)]
    struct PlayedScreen {
        width: u32,
        /// What happens until the display is asked for again.
        events: VecDeque<Event>,
        epoch: Instant,
        /// How often it was looked at with nothing left to happen.
        looked: usize,
    }

    fn failure(event: Event) -> Failure {
        match event {
            Away => Failure::Away("locked".into()),
            Broken => Failure::Broken("the card fell out".into()),
            other => panic!("{other:?} is no failure"),
        }
    }

    impl Desktop for Played {
        type Screen = PlayedScreen;

        fn open(&mut self) -> Result<PlayedScreen, Failure> {
            self.asked.push(Instant::now());
            assert!(self.asked.len() <= MOST_ASKED, "asked without end");
            match self.events.pop_front() {
                Some(There(width)) => {
                    let next = self
                        .events
                        .iter()
                        .position(|event| matches!(event, Away))
                        .map_or(self.events.len(), |away| away + 1);
                    Ok(PlayedScreen {
                        width,
                        events: self.events.drain(..next).collect(),
                        epoch: self.epoch,
                        looked: 0,
                    })
                }
                Some(event) => Err(failure(event)),
                None => Err(failure(Away)),
            }
        }

        fn keep_to_memory(&mut self) -> bool {
            !std::mem::replace(&mut self.in_memory, true)
        }
    }

    impl Screen for PlayedScreen {
        fn next(&mut self, timeout: Duration) -> Result<Option<Frame>, Failure> {
            match self.events.pop_front() {
                Some(Picture) => {
                    let data = vec![0; usize::try_from(self.width).unwrap() * 4];
                    let size = Size::new(self.width, 1);
                    let pts = self.epoch.elapsed();
                    Ok(Some(
                        Frame::from_packed(size, PixelFormat::Bgrx8, data, pts).unwrap(),
                    ))
                }
                Some(Still) => Ok(None),
                Some(event) => Err(failure(event)),
                None => {
                    self.looked += 1;
                    assert!(self.looked <= MOST_LOOKED, "looked without end");
                    thread::sleep(timeout);
                    Ok(None)
                }
            }
        }

        fn region(&self) -> Option<Region> {
            Some(Region {
                x: 0,
                y: 0,
                size: Size::new(self.width, 1),
            })
        }
    }

    fn following(events: &[Event]) -> Result<Follower<Played>, CaptureError> {
        let epoch = Instant::now();
        let desktop = Played {
            events: events.iter().copied().collect(),
            epoch,
            in_memory: false,
            asked: Vec::new(),
        };
        Follower::start(desktop, epoch)
    }

    /// How wide the next frame is.
    fn width_of_next(follower: &mut Follower<Played>) -> u32 {
        match follower.next_frame(PATIENCE).unwrap() {
            Captured::Frame(frame) => frame.size().width,
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    #[test]
    fn what_is_no_new_picture_is_waited_through() {
        let mut follower = following(&[There(8), Still, Still, Picture]).unwrap();

        assert_eq!(width_of_next(&mut follower), 8);
    }

    #[test]
    fn a_wait_ends_when_its_time_is_up() {
        const TIMEOUT: Duration = Duration::from_millis(50);
        let mut follower = following(&[There(8)]).unwrap();

        let started = Instant::now();
        let nothing = follower.next_frame(TIMEOUT).unwrap();

        assert!(matches!(nothing, Captured::TimedOut), "got {nothing:?}");
        assert!(started.elapsed() >= TIMEOUT);
    }

    #[test]
    fn a_picture_that_is_there_is_given_to_a_caller_that_does_not_wait() {
        let mut follower = following(&[There(8), Picture]).unwrap();

        let captured = follower.next_frame(NO_WAIT).unwrap();

        assert!(matches!(captured, Captured::Frame(_)), "got {captured:?}");
    }

    #[test]
    fn frames_come_no_faster_than_they_are_asked_for() {
        let mut follower = following(&[There(8), Picture, Picture, Picture]).unwrap();

        let started = Instant::now();
        for _ in 0..3 {
            width_of_next(&mut follower);
        }

        // Two intervals of 63 frames a second.
        assert!(started.elapsed() >= Duration::from_millis(31));
    }

    #[test]
    fn a_display_that_changes_its_size_is_followed_on() {
        let mut follower = following(&[There(8), Picture, Away, There(16), Picture]).unwrap();
        assert_eq!(width_of_next(&mut follower), 8);
        assert_eq!(follower.region().unwrap().size.width, 8);

        assert_eq!(width_of_next(&mut follower), 16);

        assert_eq!(follower.region().unwrap().size.width, 16);
    }

    #[test]
    fn a_display_that_is_away_stands_still_until_it_is_back() {
        let locked = [There(8), Away, Away, Away, There(8), Picture];
        let mut follower = following(&locked).unwrap();

        // Sooner than it is asked for again.
        let away = follower.next_frame(Duration::from_millis(1)).unwrap();
        assert!(matches!(away, Captured::TimedOut), "got {away:?}");
        // Where it is shown is still known.
        assert!(follower.region().is_some());

        assert_eq!(width_of_next(&mut follower), 8);
        // It was asked for now and then, not all the time.
        let asked = &follower.desktop.asked;
        assert_eq!(asked.len(), 4);
        for pair in asked.windows(2) {
            assert!(pair[1] - pair[0] >= RETRY_AFTER);
        }
    }

    #[test]
    fn a_display_lost_long_after_it_was_asked_for_is_asked_for_at_once() {
        let mut follower = following(&[There(8), Away, There(16), Picture]).unwrap();
        thread::sleep(RETRY_AFTER);

        // One look loses it and the next asks for it: no wait between.
        assert!(follower.look(NO_WAIT).unwrap().is_none());

        assert_eq!(follower.due_in(Instant::now()), Duration::ZERO);
    }

    #[test]
    fn a_card_that_is_gone_ends_the_capture() {
        for events in [&[There(8), Broken][..], &[There(8), Away, Broken]] {
            let mut follower = following(events).unwrap();

            let failure = follower.next_frame(PATIENCE).unwrap_err();

            assert!(
                matches!(&failure, CaptureError::Backend(cause) if cause.to_string().contains("fell out")),
                "got {failure:?}"
            );
        }
    }

    #[test]
    fn a_display_that_is_away_to_begin_with_is_not_followed() {
        let refused = following(&[Away]).unwrap_err();

        assert!(
            matches!(&refused, CaptureError::Backend(cause) if cause.to_string() == "locked"),
            "got {refused:?}"
        );
    }

    #[test]
    fn a_display_is_asked_for_once_more_when_its_pictures_go_to_memory() {
        // What the display that was there would have said next is not seen.
        let mut follower = following(&[There(8), Away, There(16), Picture, Picture]).unwrap();
        follower.screen.as_mut().unwrap().events.clear();

        follower.keep_to_memory();
        assert_eq!(width_of_next(&mut follower), 16);
        // It is in memory already.
        follower.keep_to_memory();
        width_of_next(&mut follower);

        assert_eq!(follower.desktop.asked.len(), 2);
    }
}

//! Follows a display through what happens to it.
//!
//! Windows takes the picture of a display away from a program whenever
//! something else is shown there: when the display changes its mode or is
//! unplugged, when a program takes the whole of it, and while the desktop
//! is locked or asks for an administrator. The program has to ask for it
//! anew, and is refused for as long as it lasts. To whoever captures, a
//! display that is away is a screen that stands still, and nothing is said
//! of its pointer: the one who sees the picture goes on with what they were
//! told. All there is to say of it is said again once the display is back.

use std::error::Error;
use std::num::NonZeroU32;
use std::thread;
use std::time::{Duration, Instant};

use cast_frame::{Frame, PointerNews, UntoldPointer};

use super::pace::Pace;
use crate::backend::SCREEN_FRAME_RATE;
use crate::{CaptureError, Captured, Pictures, Region};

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

    /// Gives the next of the displays there are from now on, and says whether
    /// that is another one.
    fn turn_to_the_next(&mut self) -> bool;

    /// Gives the display with this `id` from now on, and says whether that is
    /// another one.
    fn turn_to(&mut self, id: &str) -> bool;

    /// The id of the display that it gave last.
    fn shown(&self) -> Option<&str>;
}

/// A display that is there.
pub(super) trait Screen {
    /// What the display shows next, if anything new comes within `timeout`.
    /// It may give up sooner. The first time, it is what the display shows
    /// now, whether or not that changes.
    fn next(&mut self, timeout: Duration) -> Result<Shown, Failure>;

    /// The part of the desktop it shows, if the system says.
    fn region(&self) -> Option<Region>;

    /// How often it refreshes a second, if the system says.
    fn refresh_rate(&self) -> Option<NonZeroU32>;
}

/// What is new on a display.
#[derive(Debug, Default)]
pub(super) struct Shown {
    /// The picture, if it changed. A pointer that moved changes none.
    pub(super) frame: Option<Frame>,
    /// How many pictures it has had since the last one it gave, this one
    /// included.
    pub(super) pictures: u32,
    pub(super) pointer: Vec<PointerNews>,
}

/// Why a display gives no pictures.
#[derive(Debug)]
pub(super) enum Failure {
    /// Something else is shown there. It may come back.
    Away(Box<dyn Error + Send + Sync>),
    /// The graphics card is gone, and all that was made on it.
    CardLost(Box<dyn Error + Send + Sync>),
    /// What it gives makes no picture, and would not the next time.
    Unusable(Box<dyn Error + Send + Sync>),
}

impl From<Failure> for CaptureError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::CardLost(cause) => Self::CardLost(cause),
            Failure::Away(cause) | Failure::Unusable(cause) => Self::Backend(cause),
        }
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
    /// What the display has shown and nobody was given yet.
    frame: Option<Frame>,
    pointer: UntoldPointer,
    /// What the timestamps of the frames count from.
    epoch: Instant,
    /// The most frames a second it was asked for.
    asked_for: NonZeroU32,
    pace: Pace,
    /// When the frame that comes next was asked for.
    wanted: Option<Instant>,
    /// What became of the pictures of the display that nobody was told of.
    pictures: Pictures,
    /// When the display was last asked for.
    asked: Instant,
    /// When it may be asked for again, if not at once.
    retry_at: Option<Instant>,
    /// Why there is nothing more to give, if that was found out while nobody
    /// asked for a frame.
    failed: Option<CaptureError>,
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
            frame: None,
            pointer: UntoldPointer::default(),
            epoch,
            asked_for: SCREEN_FRAME_RATE,
            pace: Pace::of(SCREEN_FRAME_RATE),
            wanted: None,
            pictures: Pictures::default(),
            asked,
            retry_at: None,
            failed: None,
        })
    }

    pub(super) const fn region(&self) -> Option<Region> {
        self.region
    }

    /// Gives no more than `most` frames a second from now on, or than it gave
    /// at first.
    pub(super) fn keep_to_rate(&mut self, most: Option<NonZeroU32>) {
        let most = most.unwrap_or(SCREEN_FRAME_RATE);
        if most != self.asked_for {
            self.asked_for = most;
            self.pace.keep_to(most);
        }
    }

    /// The most frames a second it gives now. A display that is away has as
    /// many as it was asked for.
    pub(super) fn frame_rate(&self) -> NonZeroU32 {
        let refreshes = self.screen.as_ref().and_then(Screen::refresh_rate);
        refreshes.map_or(self.asked_for, |refreshes| refreshes.min(self.asked_for))
    }

    /// What became of the pictures of the display since this was last asked.
    pub(super) fn pictures(&mut self) -> Pictures {
        std::mem::take(&mut self.pictures)
    }

    /// Waits up to `timeout` for the next frame, or for news of the pointer.
    /// A display that is away has neither.
    ///
    /// The pointer is told before a frame that came with it. Until the next
    /// frame is due the display is not looked at, for the pointer neither:
    /// only a screen that changes makes it wait, and the next picture of it
    /// is less than a frame away then.
    pub(super) fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        if let Some(waiting) = self.waiting() {
            return Ok(waiting);
        }
        if let Some(failure) = self.failed.take() {
            return Err(failure);
        }
        let started = Instant::now();
        // Anew at each wait: after one that gave no frame the caller may have
        // been busy, and what the display had meanwhile was missed.
        self.wanted = Some(started);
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
            self.look(left)?;
            if let Some(new) = self.waiting() {
                return Ok(new);
            }
            if started.elapsed() >= timeout {
                return Ok(Captured::TimedOut);
            }
        }
    }

    /// Takes what waits to be given: the pointer first, which is said in no
    /// time.
    fn waiting(&mut self) -> Option<Captured> {
        if let Some(news) = self.pointer.take() {
            return Some(Captured::Pointer(news));
        }
        let frame = self.frame.take()?;
        self.pace.taken(self.epoch + frame.pts());
        Some(Captured::Frame(frame))
    }

    /// Takes note that nobody waits for a frame from `now` on, and that
    /// somebody [looks ahead](Self::look_ahead) instead.
    pub(super) fn left_alone(&mut self, now: Instant) {
        self.wanted = Some(now);
    }

    /// From when on it is worth looking ahead: once the next frame is due, and
    /// at any time while one waits, so that it is always the newest. None
    /// while the display is away: asking for it takes long, and is left to
    /// whoever wants a frame.
    pub(super) fn looks_ahead_from(&self, now: Instant) -> Option<Instant> {
        self.screen.as_ref()?;
        let due = self.pace.due().filter(|_| self.frame.is_none());
        Some(due.map_or(now, |due| due.max(now)))
    }

    /// Takes what is new on the display by now, for whoever asks next, in
    /// place of a frame that waits. It waits for nothing. Only for when it
    /// [is worth it](Self::looks_ahead_from).
    pub(super) fn look_ahead(&mut self) {
        if let Err(failure) = self.look(Duration::ZERO) {
            self.screen = None;
            self.failed = Some(failure);
        }
    }

    /// Takes frames in memory alone from now on. The display is asked for
    /// anew, which gives the picture it shows once more, there. One that
    /// waits is left out.
    pub(super) fn keep_to_memory(&mut self) {
        if self.desktop.keep_to_memory() {
            self.ask_anew();
        }
    }

    /// Follows the next of the displays there are from now on. A frame of the
    /// one before that waits is left out.
    pub(super) fn turn_to_the_next(&mut self) {
        if self.desktop.turn_to_the_next() {
            self.ask_anew();
        }
    }

    /// Follows the display with this `id`, as [the next](Self::turn_to_the_next).
    pub(super) fn turn_to(&mut self, id: &str) {
        if self.desktop.turn_to(id) {
            self.ask_anew();
        }
    }

    /// The id of the display it follows.
    pub(super) fn shown(&self) -> Option<&str> {
        self.desktop.shown()
    }

    /// Lets go of the display, to ask for it as the desktop gives it now.
    fn ask_anew(&mut self) {
        self.screen = None;
        self.frame = None;
    }

    /// How long from `now` there is no use in looking for a frame.
    fn due_in(&self, now: Instant) -> Duration {
        let retry_at = self.retry_at.filter(|_| self.screen.is_none());
        self.pace
            .due()
            .max(retry_at)
            .map_or(Duration::ZERO, |due| due.saturating_duration_since(now))
    }

    /// Looks for something new for up to `timeout`, which then waits to be
    /// given, or for the display if it is away.
    fn look(&mut self, timeout: Duration) -> Result<(), CaptureError> {
        let Some(screen) = &mut self.screen else {
            return self.reopen();
        };
        match screen.next(timeout) {
            Ok(Shown {
                frame,
                pictures,
                pointer,
            }) => {
                for news in pointer {
                    tracing::trace!(?news, "the pointer changed");
                    self.pointer.add(news);
                }
                if let Some(frame) = frame {
                    self.count(pictures);
                    // Nobody took the one before.
                    let replaced = self.frame.replace(frame);
                    self.pictures.missed += u64::from(replaced.is_some());
                }
                Ok(())
            }
            Err(Failure::Away(cause)) => {
                tracing::info!(%cause, "the display shows something else: it is asked for anew");
                self.screen = None;
                // At once, unless it was only just asked for: one that goes
                // away each time it comes must not keep a processor busy.
                self.retry_at = Some(self.asked + RETRY_AFTER);
                Ok(())
            }
            Err(failure) => Err(failure.into()),
        }
    }

    /// Counts the `pictures` the display has had since the last one it gave, of
    /// which the newest is one.
    fn count(&mut self, pictures: u32) {
        let left_out = u64::from(pictures.saturating_sub(1));
        self.pictures.shown += left_out + 1;
        // Somebody who asked before a frame was due would have had the others
        // too, had the display been asked sooner.
        let in_time = |wanted: Instant| self.pace.due().is_some_and(|due| wanted <= due);
        if self.wanted.take().is_some_and(in_time) {
            self.pictures.beyond_rate += left_out;
        } else {
            self.pictures.missed += left_out;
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
            Err(failure) => Err(failure.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use cast_frame::{PixelFormat, Place, Size};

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
        /// Its pointer moved, that many parts from the left.
        Moved(u16),
        /// It shows a new picture, after others that nobody took.
        PictureAfter(u32),
        /// It shows a new picture, and its pointer moved too.
        PictureAndMoved(u16),
        /// Nothing new comes.
        Still,
        Away,
        Broken,
        /// It shows what makes no picture.
        Useless,
    }
    use Event::{
        Away, Broken, Moved, Picture, PictureAfter, PictureAndMoved, Still, There, Useless,
    };

    /// A desktop on which `events` happen one after the other, whatever is
    /// asked, and then nothing more.
    #[derive(Debug)]
    struct Played {
        events: VecDeque<Event>,
        epoch: Instant,
        in_memory: bool,
        /// Whether it has more than one display.
        has_another: bool,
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
            Broken => Failure::CardLost("the card fell out".into()),
            Useless => Failure::Unusable("too few rows".into()),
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

        fn turn_to_the_next(&mut self) -> bool {
            self.has_another
        }

        fn turn_to(&mut self, _id: &str) -> bool {
            self.has_another
        }

        fn shown(&self) -> Option<&str> {
            Some("the only one")
        }
    }

    impl PlayedScreen {
        fn picture(&self) -> Frame {
            let data = vec![0; usize::try_from(self.width).unwrap() * 4];
            let size = Size::new(self.width, 1);
            let pts = self.epoch.elapsed();
            Frame::from_packed(size, PixelFormat::Bgrx8, data, pts).unwrap()
        }
    }

    fn at(x: u16) -> PointerNews {
        PointerNews::At(Place { x, y: 0 })
    }

    impl Screen for PlayedScreen {
        fn next(&mut self, timeout: Duration) -> Result<Shown, Failure> {
            match self.events.pop_front() {
                Some(Picture) => Ok(Shown {
                    frame: Some(self.picture()),
                    pictures: 1,
                    pointer: vec![],
                }),
                Some(PictureAfter(others)) => Ok(Shown {
                    frame: Some(self.picture()),
                    pictures: others + 1,
                    pointer: vec![],
                }),
                Some(Moved(x)) => Ok(Shown {
                    pointer: vec![at(x)],
                    ..Shown::default()
                }),
                Some(PictureAndMoved(x)) => Ok(Shown {
                    frame: Some(self.picture()),
                    pictures: 1,
                    pointer: vec![at(x)],
                }),
                Some(Still) => Ok(Shown::default()),
                Some(event) => Err(failure(event)),
                None => {
                    self.looked += 1;
                    assert!(self.looked <= MOST_LOOKED, "looked without end");
                    thread::sleep(timeout);
                    Ok(Shown::default())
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

        fn refresh_rate(&self) -> Option<NonZeroU32> {
            NonZeroU32::new(75)
        }
    }

    fn following(events: &[Event]) -> Result<Follower<Played>, CaptureError> {
        let epoch = Instant::now();
        let desktop = Played {
            events: events.iter().copied().collect(),
            epoch,
            in_memory: false,
            has_another: true,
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

    /// Where the pointer is said to be next.
    fn place_of_next(follower: &mut Follower<Played>) -> PointerNews {
        match follower.next_frame(PATIENCE).unwrap() {
            Captured::Pointer(news) => news,
            other => panic!("expected the pointer, got {other:?}"),
        }
    }

    #[test]
    fn a_pointer_that_moves_over_a_still_screen_is_told_at_once_and_is_no_frame() {
        let events: Vec<Event> = [There(8), Picture, Still]
            .into_iter()
            .chain((1..=20).map(Moved))
            .collect();
        let mut follower = following(&events).unwrap();
        width_of_next(&mut follower);
        // Until the screen has stood still for as long as a frame takes.
        thread::sleep(Duration::from_millis(17));
        let due = follower.pace.due();

        let started = Instant::now();
        for x in 1..=20 {
            assert_eq!(place_of_next(&mut follower), at(x));
        }

        // Were each to wait for a frame to be due, it would be 300 ms.
        let taken = started.elapsed();
        assert!(taken < Duration::from_millis(150), "{taken:?}");
        assert_eq!(follower.pace.due(), due, "no frame was taken");
    }

    #[test]
    fn a_pointer_that_comes_with_a_picture_is_told_first_and_the_picture_waits_for_nobody() {
        let events = [There(8), PictureAndMoved(1), PictureAndMoved(2)];
        let mut follower = following(&events).unwrap();

        for x in [1, 2] {
            assert_eq!(place_of_next(&mut follower), at(x));
            // Without a wait: it is there already.
            let captured = follower.next_frame(NO_WAIT).unwrap();
            assert!(matches!(captured, Captured::Frame(_)), "got {captured:?}");
        }
    }

    #[test]
    fn a_display_that_is_back_has_its_pointer_told_anew_and_one_that_is_away_has_none() {
        let events = [There(8), Moved(1), Away, Away, There(8), Moved(1)];
        let mut follower = following(&events).unwrap();
        assert_eq!(place_of_next(&mut follower), at(1));

        let away = follower.next_frame(Duration::from_millis(1)).unwrap();
        assert!(matches!(away, Captured::TimedOut), "got {away:?}");

        assert_eq!(place_of_next(&mut follower), at(1));
    }

    #[test]
    fn a_picture_that_waits_is_left_out_when_pictures_go_to_memory() {
        let events = [There(8), PictureAndMoved(1), Away, There(16), Picture];
        let mut follower = following(&events).unwrap();
        assert_eq!(place_of_next(&mut follower), at(1));

        follower.keep_to_memory();

        assert_eq!(width_of_next(&mut follower), 16);
    }

    #[test]
    fn the_next_display_is_shown_at_once_with_its_region_and_nothing_of_the_one_before() {
        let events = [There(8), PictureAndMoved(1), Away, There(16), Picture];
        let mut follower = following(&events).unwrap();
        // Its picture waits by now.
        assert_eq!(place_of_next(&mut follower), at(1));

        follower.turn_to_the_next();

        assert_eq!(width_of_next(&mut follower), 16);
        assert_eq!(follower.region().unwrap().size.width, 16);
        assert_eq!(follower.desktop.asked.len(), 2);
    }

    #[test]
    fn where_there_is_no_other_display_the_same_one_goes_on() {
        let mut follower = following(&[There(8), PictureAndMoved(1)]).unwrap();
        follower.desktop.has_another = false;
        assert_eq!(place_of_next(&mut follower), at(1));

        follower.turn_to_the_next();

        assert_eq!(width_of_next(&mut follower), 8);
        assert_eq!(follower.desktop.asked.len(), 1);
    }

    #[test]
    fn a_display_that_is_turned_to_before_anything_was_seen_is_the_first_one_seen() {
        let mut follower = following(&[There(8), Picture, Away, There(16), Picture]).unwrap();

        follower.turn_to("the other one");

        assert_eq!(width_of_next(&mut follower), 16);
        assert_eq!(follower.desktop.asked.len(), 2);
        assert_eq!(follower.shown(), Some("the only one"));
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
    fn a_display_gives_as_many_frames_as_are_seen_and_no_more_than_it_has() {
        const FEW: NonZeroU32 = NonZeroU32::new(10).unwrap();
        let mut follower = following(&[There(8), Picture, Picture, Picture]).unwrap();
        assert_eq!(follower.frame_rate(), SCREEN_FRAME_RATE);
        width_of_next(&mut follower);

        follower.keep_to_rate(NonZeroU32::new(144));
        assert_eq!(follower.frame_rate().get(), 75);
        follower.keep_to_rate(Some(FEW));
        assert_eq!(follower.frame_rate(), FEW);
        let started = Instant::now();
        for _ in 0..2 {
            width_of_next(&mut follower);
        }
        assert!(started.elapsed() >= Duration::from_millis(90));

        follower.keep_to_rate(None);
        assert_eq!(follower.frame_rate(), SCREEN_FRAME_RATE);
    }

    #[test]
    fn pictures_left_out_are_counted_by_why_they_were() {
        let mut follower = following(&[There(8), Picture]).unwrap();
        width_of_next(&mut follower);
        follower.pictures();
        let due = follower.pace.due().unwrap();

        // Asked for before the next was due: the display has more than are
        // taken.
        follower.wanted = Some(due);
        follower.count(3);
        let faster = Pictures {
            shown: 3,
            beyond_rate: 2,
            missed: 0,
        };
        assert_eq!(follower.pictures(), faster);

        // And after it: whoever asks was busy.
        follower.wanted = Some(due + Duration::from_micros(1));
        follower.count(4);
        let slower = Pictures {
            shown: 4,
            beyond_rate: 0,
            missed: 3,
        };
        assert_eq!(follower.pictures(), slower);
        assert_eq!(follower.pictures(), Pictures::default());
    }

    #[test]
    fn pictures_a_busy_host_lost_after_a_wait_without_a_frame_were_missed() {
        let mut follower = following(&[There(8), Picture, PictureAfter(2)]).unwrap();
        width_of_next(&mut follower);
        follower.pictures();

        // Asked for before the next is due, without one. Then the host is
        // busy until long after.
        let nothing = follower.next_frame(NO_WAIT).unwrap();
        assert!(matches!(nothing, Captured::TimedOut), "got {nothing:?}");
        thread::sleep(Duration::from_millis(40));
        width_of_next(&mut follower);

        let lost = Pictures {
            shown: 3,
            beyond_rate: 0,
            missed: 2,
        };
        assert_eq!(follower.pictures(), lost);
    }

    #[test]
    fn every_picture_of_a_display_is_counted() {
        let mut follower = following(&[There(8), Picture, PictureAfter(2), Moved(1)]).unwrap();

        width_of_next(&mut follower);
        width_of_next(&mut follower);
        place_of_next(&mut follower);

        let Pictures {
            shown,
            beyond_rate,
            missed,
        } = follower.pictures();
        assert_eq!((shown, beyond_rate + missed), (4, 2));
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
        // It was asked for now and then, not all the time. When, the desktop
        // notes a little late, and on a busy machine later once than again.
        let asked = &follower.desktop.asked;
        assert_eq!(asked.len(), 4);
        for pair in asked.windows(2) {
            assert!(pair[1] - pair[0] >= RETRY_AFTER / 2);
        }
    }

    #[test]
    fn a_display_lost_long_after_it_was_asked_for_is_asked_for_at_once() {
        let mut follower = following(&[There(8), Away, There(16), Picture]).unwrap();
        thread::sleep(RETRY_AFTER);

        // One look loses it and the next asks for it: no wait between.
        follower.look(NO_WAIT).unwrap();
        assert!(follower.screen.is_none());

        assert_eq!(follower.due_in(Instant::now()), Duration::ZERO);
    }

    #[test]
    fn a_card_that_is_gone_ends_the_capture() {
        for events in [&[There(8), Broken][..], &[There(8), Away, Broken]] {
            let mut follower = following(events).unwrap();

            let failure = follower.next_frame(PATIENCE).unwrap_err();

            assert!(
                matches!(&failure, CaptureError::CardLost(cause) if cause.to_string().contains("fell out")),
                "got {failure:?}"
            );
        }
    }

    #[test]
    fn what_makes_no_picture_ends_the_capture_and_is_no_loss_of_the_card() {
        let mut follower = following(&[There(8), Useless]).unwrap();

        let failure = follower.next_frame(PATIENCE).unwrap_err();

        assert!(
            matches!(&failure, CaptureError::Backend(cause) if cause.to_string() == "too few rows"),
            "got {failure:?}"
        );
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

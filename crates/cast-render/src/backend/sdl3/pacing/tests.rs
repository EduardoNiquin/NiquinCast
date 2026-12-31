//! Frames handed over to displays that are made up, and shown by them as a
//! desktop shows them.

use super::*;

const MS: Duration = Duration::from_millis(1);
const REFRESH: Duration = Duration::from_micros(16_667);

/// How long before a refresh a desktop takes the newest frame, and how many
/// refreshes after that one it shows it, by the count of the frame.
type Takes = fn(u64) -> (Duration, u32);

/// A display and the desktop in front of it, with a clock of their own.
struct Desktop {
    takes: Takes,
    /// Whether a frame waits for the desktop to take the one before it, and
    /// whoever hands it over with it. Otherwise it takes its place.
    queues: bool,
    /// How long the `n`-th frame takes to draw.
    draws: fn(u64) -> Duration,
    /// How long after one frame of the stream the next one is ready.
    stream: Duration,
    /// Whether a frame waits for the desktop already when the first is handed
    /// over, from before it was known when the display refreshes.
    has_one_waiting: bool,
}

/// One that shows a frame at the refresh it is handed over for, which costs
/// nothing.
const PROMPT: Desktop = Desktop {
    takes: |_| (Duration::ZERO, 0),
    queues: true,
    draws: |_| Duration::ZERO,
    stream: REFRESH,
    has_one_waiting: false,
};

/// What became of a frame that was shown.
#[derive(Debug, Clone, Copy)]
struct Passed {
    /// Which of the frames handed over it was, from 1.
    frame: u64,
    /// From the moment it was taken from the stream until it was shown.
    to_the_screen: Duration,
    /// From when it was ready.
    in_all: Duration,
}

impl Desktop {
    /// Shows a stream for `seconds`, and says what became of its frames.
    fn show(&self, seconds: u32) -> Vec<Passed> {
        let start = Instant::now();
        let refreshes = Refreshes::new(start, REFRESH).unwrap();
        let end = start + Duration::from_secs(seconds.into());
        let mut handovers = Handovers::default();
        let mut now = start + MS;
        let mut last_ready = None;
        // When the desktop takes the frame before.
        let mut taken: Option<Instant> = None;
        if self.has_one_waiting {
            taken = (start + REFRESH * 2).checked_sub((self.takes)(0).0);
        }
        let mut on_the_way: VecDeque<Shown> = VecDeque::new();
        let mut passed = Vec::new();
        let mut presented = 0;
        while now < end {
            while on_the_way.front().is_some_and(|shown| shown.at <= now) {
                handovers.reached(on_the_way.pop_front().unwrap(), refreshes);
            }
            // The refreshes stay known, as on a display that shows them.
            let refreshes = Refreshes::new(refreshes.first_after(now).unwrap(), REFRESH).unwrap();
            now = handovers.next(now, refreshes).unwrap().max(now);
            let frame = (now - start).as_nanos() / self.stream.as_nanos();
            if last_ready == Some(frame) {
                now += MS / 10;
                continue;
            }
            last_ready = Some(frame);
            let ready = start + self.stream * u32::try_from(frame).unwrap();

            let from = now;
            presented += 1;
            let (takes_ahead, shows_later) = (self.takes)(presented);
            now += (self.draws)(presented);
            if self.queues {
                now = taken.map_or(now, |taken| now.max(taken));
            }
            handovers.handed_over(presented, now);
            let mut refresh = refreshes.first_after(now + takes_ahead).unwrap();
            if taken == refresh.checked_sub(takes_ahead) {
                if self.queues {
                    // It takes one frame for each refresh.
                    refresh += REFRESH;
                } else {
                    // It takes the place of the one before, which is never
                    // shown.
                    on_the_way.pop_back();
                }
            }
            taken = refresh.checked_sub(takes_ahead);
            let at = refresh + REFRESH * shows_later;
            on_the_way.push_back(Shown {
                frame: presented,
                at,
                every: Some(REFRESH),
            });
            passed.push(Passed {
                frame: presented,
                to_the_screen: at - from,
                in_all: at - ready,
            });
        }
        passed
    }
}

/// The mean of `time` over the last half of `passed`, by when everything is
/// learned.
fn settled(passed: &[Passed], time: impl Fn(&Passed) -> Duration) -> Duration {
    let last = &passed[passed.len() / 2..];
    let frames = u32::try_from(last.len()).unwrap();
    last.iter().map(time).sum::<Duration>() / frames
}

#[test]
fn a_frame_is_handed_over_as_late_as_the_desktop_takes_it() {
    let ways: [Takes; 4] = [
        |_| (MS, 0),
        |_| (5 * MS, 0),
        |_| (9 * MS, 0),
        |_| (3 * MS, 1),
    ];
    for queues in [false, true] {
        for takes in ways {
            let desktop = Desktop {
                takes,
                queues,
                draws: |_| 2 * MS,
                // A little slower than the display, so that a frame is ready
                // at every moment of a refresh in turn.
                stream: Duration::from_micros(16_700),
                ..PROMPT
            };

            let passed = desktop.show(20);

            let to_the_screen = settled(&passed, |frame| frame.to_the_screen);
            let (takes_ahead, shows_later) = takes(0);
            let least = 2 * MS + takes_ahead + REFRESH * shows_later;
            assert!(
                (least..least + 2 * MS).contains(&to_the_screen),
                "{to_the_screen:?} to the screen where {least:?} would do, \
                 queues: {queues}, shown {shows_later} later"
            );
        }
    }
}

#[test]
fn a_slow_frame_does_not_leave_the_others_waiting_behind_one_another() {
    let desktop = Desktop {
        takes: |_| (MS, 1),
        queues: true,
        // One in two hundred misses its refresh, and is still to be taken
        // when the next one is handed over.
        draws: |frame| if frame % 200 == 0 { 8 * MS } else { 2 * MS },
        stream: REFRESH,
        ..PROMPT
    };

    let passed = desktop.show(20);

    let is_late = |frame: &&Passed| frame.to_the_screen > 2 * REFRESH;
    let last = &passed[passed.len() / 2..];
    let late = last.iter().filter(is_late).count();
    assert!(late * 15 < last.len(), "{late} of {} were late", last.len());
    // And the stream is no older than one without slow frames.
    let in_all = settled(&passed, |frame| frame.in_all);
    assert!(in_all < 2 * REFRESH + 4 * MS, "{in_all:?}");
}

#[test]
fn drawing_that_takes_longer_from_now_on_is_allowed_for_soon() {
    const FROM: u64 = 200;
    for queues in [false, true] {
        let desktop = Desktop {
            takes: |_| (MS, 0),
            queues,
            draws: |frame| if frame < FROM { MS } else { 7 * MS },
            stream: REFRESH,
            ..PROMPT
        };

        let passed = desktop.show(20);

        let is_late = |frame: &&Passed| frame.to_the_screen > REFRESH;
        let after = passed
            .iter()
            .filter(|frame| (FROM..FROM + 120).contains(&frame.frame));
        let late = after.filter(is_late).count();
        assert!(late <= 25, "{late} frames were late, queues: {queues}");
    }
}

/// `KWin` does it where it draws slowly: it begins a whole refresh ahead, and
/// goes back once it is faster.
#[test]
fn a_desktop_that_goes_another_way_about_it_is_learned_anew() {
    const FROM: u64 = 200;
    let ways: [Takes; 2] = [
        |frame| {
            if frame < FROM {
                (3 * MS, 0)
            } else {
                (15 * MS, 0)
            }
        },
        |frame| (2 * MS, u32::from(frame >= FROM)),
    ];
    for takes in ways {
        for queues in [false, true] {
            let desktop = Desktop {
                takes,
                queues,
                draws: |_| MS / 2,
                stream: REFRESH,
                ..PROMPT
            };

            let passed = desktop.show(20);

            let to_the_screen = settled(&passed, |frame| frame.to_the_screen);
            let (takes_ahead, shows_later) = takes(FROM);
            let least = MS / 2 + takes_ahead + REFRESH * shows_later;
            // A little more than would do, after what happened.
            assert!(
                (least..least + 3 * MS).contains(&to_the_screen),
                "{to_the_screen:?} to the screen where {least:?} would do, queues: {queues}"
            );
        }
    }
}

#[test]
fn frames_that_wait_behind_one_another_from_the_start_do_not_for_long() {
    let desktop = Desktop {
        takes: |_| (3 * MS, 0),
        draws: |_| MS,
        has_one_waiting: true,
        ..PROMPT
    };

    let passed = desktop.show(2);

    assert!(passed[0].to_the_screen > REFRESH, "nothing waits");
    // The first is known to be late once two more are on their way, which wait
    // behind it.
    let after = &passed[3..20];
    assert!(after.iter().all(|frame| frame.to_the_screen < REFRESH + MS));
}

#[test]
fn hardly_a_refresh_goes_without_a_frame_while_it_is_learned_what_they_need() {
    let ways: [(Takes, u32); 4] = [
        (|_| (MS / 2, 0), 1),
        (|_| (3 * MS, 0), 3),
        (|_| (9 * MS, 0), 3),
        // Whether it still shows them later is asked again after a while.
        (|_| (3 * MS, 1), 6),
    ];
    for (needs, at_most) in ways {
        for has_one_waiting in [false, true] {
            let desktop = Desktop {
                takes: needs,
                draws: |_| MS,
                has_one_waiting,
                ..PROMPT
            };

            let shown = u32::try_from(desktop.show(10).len()).unwrap();

            let without = 600 - shown;
            assert!(without <= at_most, "{without} of 600 where {:?}", needs(0));
        }
    }
}

#[test]
fn a_frame_that_waits_behind_a_late_one_is_no_reason_to_give_more() {
    let start = Instant::now();
    let refreshes = Refreshes::new(start, REFRESH).unwrap();
    let mut handovers = Handovers::default();
    let mut now = start;
    let mut given = Vec::new();
    // The last two are late. A compositor of Wayland keeps nobody waiting: both
    // were handed over as long before their refresh as they had to be.
    for frame in 1..=22 {
        now = handovers.next(now, refreshes).unwrap();
        let late = if frame > 20 { REFRESH } else { Duration::ZERO };
        let at = handovers.named.unwrap().refresh + late;
        handovers.handed_over(frame, now);
        let every = Some(REFRESH);
        handovers.reached(Shown { frame, at, every }, refreshes);
        given.push(handovers.margin.given(REFRESH));
    }

    assert!(given[20] > given[19], "the first of them teaches");
    assert_eq!(given[21], given[20]);
}

#[test]
fn a_frame_is_handed_over_at_most_a_refresh_ahead() {
    let start = Instant::now();
    let refreshes = Refreshes::new(start, REFRESH).unwrap();
    let mut handovers = Handovers::default();
    for frame in 1..=3 {
        let handover = handovers.next(start + REFRESH * u32::try_from(frame).unwrap(), refreshes);
        // One that waited for the display, or drew for as long.
        let handed = handover.unwrap() + 40 * MS;
        handovers.handed_over(frame, handed);
        let at = refreshes.first_after(handed).unwrap();
        handovers.reached(
            Shown {
                frame,
                at,
                every: None,
            },
            refreshes,
        );
    }

    handovers.next(start + 10 * REFRESH + MS, refreshes);

    let named = handovers.named.unwrap();
    assert_eq!(named.refresh - named.handover, REFRESH);
}

#[test]
fn no_moment_is_named_once_it_is_long_ago_that_the_display_was_seen_to_refresh() {
    let start = Instant::now();
    let refreshes = Refreshes::new(start, REFRESH).unwrap();
    let mut handovers = Handovers::default();

    assert!(handovers.next(start + 500 * MS, refreshes).is_some());
    assert_eq!(handovers.next(start + 5_000 * MS, refreshes), None);
}

#[test]
fn no_refresh_is_named_for_two_frames() {
    let start = Instant::now();
    let refreshes = Refreshes::new(start, REFRESH).unwrap();
    let mut handovers = Handovers::default();
    let mut now = start;
    let mut last = start;
    // There is always a newer frame, and every one is given
    // less than the one before.
    for frame in 1..=20 {
        let handover = handovers.next(now, refreshes).unwrap();
        let named = handovers.named.unwrap().refresh;
        assert_eq!(refreshes.between(last, named), 1, "frame {frame}");
        last = named;

        now = handover;
        handovers.handed_over(frame, now);
        handovers.reached(
            Shown {
                frame,
                at: named,
                every: Some(REFRESH),
            },
            refreshes,
        );
    }
}

#[test]
fn a_window_is_painted_again_once_no_frame_came_for_a_refresh() {
    let start = Instant::now();
    let refreshes = Refreshes::new(start, REFRESH).unwrap();
    let mut handovers = Handovers::default();
    assert_eq!(handovers.repaint(start), Repaint::AnyTime);

    let handover = handovers.next(start + MS, refreshes).unwrap();

    let just_before = handover.checked_sub(Duration::from_nanos(1)).unwrap();
    assert_eq!(handovers.repaint(just_before), Repaint::NotNow);
    assert_eq!(handovers.repaint(handover), Repaint::Now);

    // The refresh has its frame. Once it is over, nobody seems to ask when to
    // hand over the next.
    let refresh = handovers.named.unwrap().refresh;
    handovers.handed_over(1, handover);
    assert_eq!(handovers.repaint(handover), Repaint::NotNow);
    assert_eq!(handovers.repaint(refresh), Repaint::AnyTime);
}

#[test]
fn no_frame_is_handed_over_for_a_refresh_that_shows_a_window_painted_again() {
    let start = Instant::now();
    let refreshes = Refreshes::new(start, REFRESH).unwrap();
    let mut handovers = Handovers::default();
    let mut now = start;
    let mut last = start;
    // Every other refresh goes without a frame.
    for turn in 1..=20 {
        now = handovers.next(now, refreshes).unwrap();
        let named = handovers.named.unwrap().refresh;
        assert_eq!(refreshes.between(last, named), 1, "turn {turn}");
        last = named;

        if turn % 2 == 0 {
            handovers.painted();
        } else {
            handovers.handed_over(turn, now);
        }
    }
}

/// Whether the `frame`-th is one of those that are late by chance, one in
/// `one_in`.
fn is_unlucky(frame: u64, one_in: u64) -> bool {
    let mut mixed = frame.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    mixed ^= mixed >> 29;
    mixed = mixed.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mixed ^= mixed >> 32;
    mixed.is_multiple_of(one_in)
}

#[test]
fn frames_that_are_late_by_chance_do_not_make_the_others_older() {
    let ways: [Takes; 2] = [
        |frame| (3 * MS, u32::from(is_unlucky(frame, 200))),
        |frame| (3 * MS, u32::from(is_unlucky(frame, 50))),
    ];
    for takes in ways {
        for queues in [false, true] {
            let desktop = Desktop {
                takes,
                queues,
                draws: |_| MS,
                stream: Duration::from_micros(16_700),
                ..PROMPT
            };

            let passed = desktop.show(300);

            // 4 would do for all the others.
            let to_the_screen = settled(&passed, |frame| frame.to_the_screen);
            assert!(
                to_the_screen < 8 * MS,
                "{to_the_screen:?}, queues: {queues}"
            );
        }
    }
}

#[test]
fn a_desktop_that_now_and_then_needs_more_is_given_it() {
    const FROM: u64 = 600;
    let ways: [Takes; 2] = [
        |frame| {
            let needs_more = frame > FROM && frame.is_multiple_of(4);
            (if needs_more { 8 * MS } else { MS }, 0)
        },
        |frame| {
            let needs_more = frame > FROM && frame.is_multiple_of(30);
            (if needs_more { 8 * MS } else { MS }, 0)
        },
    ];
    for takes in ways {
        for queues in [false, true] {
            let desktop = Desktop {
                takes,
                queues,
                draws: |_| MS,
                stream: Duration::from_micros(16_700),
                ..PROMPT
            };

            let passed = desktop.show(60);

            // Never three in a row, by which it would be learned anew.
            let is_late = |frame: &&Passed| frame.frame > FROM && frame.to_the_screen > REFRESH;
            let late = passed.iter().filter(is_late).count();
            assert!(late < 60, "{late} were late, queues: {queues}");
        }
    }
}

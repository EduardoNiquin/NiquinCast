//! Rate control with time handed in.

use super::*;

const MS: Duration = Duration::from_millis(1);
const MBIT: u64 = 1_000_000;

/// 1080p: its floor at 60 frames a second is 972 kbit/s.
const SCREEN: Size = Size::new(1920, 1080);

fn target(bitrate: u64, frame_rate: u32) -> Target {
    Target {
        bitrate: NonZeroU32::new(u32::try_from(bitrate).unwrap()).unwrap(),
        frame_rate: NonZeroU32::new(frame_rate).unwrap(),
    }
}

/// The steps of the bitrate between 1 and 4 Mbit/s, as `STEPS` makes
/// them.
const STEP_1_76: u64 = 1_763_704;
const STEP_2_10: u64 = 2_097_152;
const STEP_2_49: u64 = 2_493_513;
const STEP_2_97: u64 = 2_965_372;
const STEP_3_53: u64 = 3_527_409;

/// A host whose encoder was made for 20 Mbit/s at 60 frames a second,
/// giving it frames of a screen at that rate, with the time handed in.
struct Host {
    rate: RateControl,
    now: Instant,
    /// Every target the encoder was told, with when.
    told: Vec<(Duration, Target)>,
    start: Instant,
    /// The frames a second the source gives.
    frame_rate: u32,
    /// When the next frame comes.
    next_frame: Instant,
    /// How many times what it is asked to the encoder spends on a frame.
    overspent: u32,
    /// The bits a frame takes at its finest.
    needs: u32,
    /// The most frames a second the source gives, if it knows.
    source: Option<NonZeroU32>,
    /// The most frames a second the client is sent, if it said so.
    client_most: Option<NonZeroU16>,
}

impl Host {
    fn new() -> Self {
        Self::made_for(target(20 * MBIT, 60))
    }

    fn made_for(most: Target) -> Self {
        let now = Instant::now();
        Self {
            rate: RateControl::new(most),
            now,
            told: Vec::new(),
            start: now,
            frame_rate: most.frame_rate.get(),
            next_frame: now,
            overspent: 1,
            needs: u32::MAX,
            source: None,
            client_most: None,
        }
    }

    /// Goes on for `time`, a millisecond at a time, the connection saying
    /// it carries `carried`. Returns the bitrate asked for at the end.
    fn run(&mut self, time: Duration, carried: Option<u64>) -> u64 {
        let end = self.now + time;
        while self.now < end {
            self.now += MS;
            if self.frame_rate > 0 && self.now >= self.next_frame {
                let budget = self.rate.current.bitrate.get() / self.rate.current.frame_rate;
                let spent = (budget * self.overspent).min(self.needs);
                let bytes = usize::try_from(spent / 8).unwrap();
                self.rate.encoded(SCREEN, bytes, false, self.now);
                self.next_frame += Duration::from_secs(1) / self.frame_rate;
            }
            if let Some(target) = self
                .rate
                .decide(self.now, carried, self.source, self.client_most)
            {
                self.told.push((self.now - self.start, target));
            }
        }
        self.bitrate()
    }

    fn bitrate(&self) -> u64 {
        u64::from(self.rate.current.bitrate.get())
    }

    fn frame_rate(&self) -> u32 {
        self.rate.current.frame_rate.get()
    }

    /// From now on the source gives `frame_rate` frames a second, or none.
    fn source_at(&mut self, frame_rate: u32) {
        self.frame_rate = frame_rate;
        self.next_frame = self.now;
    }
}

#[test]
fn a_connection_without_a_limit_leaves_the_stream_at_the_most() {
    let mut host = Host::new();

    assert_eq!(host.run(5_000 * MS, None), 20 * MBIT);
    assert!(host.told.is_empty(), "told {:?}", host.told);
}

#[test]
fn a_connection_that_carries_less_brings_the_stream_down_at_once() {
    let mut host = Host::new();
    host.run(500 * MS, None);

    // Four fifths of 2.5 Mbit/s, and the step below.
    let bitrate = host.run(MS, Some(2_500_000));

    assert_eq!(bitrate, STEP_1_76);
    assert_eq!(host.told.len(), 1);
}

#[test]
fn a_connection_that_carries_a_little_less_or_more_changes_nothing() {
    let mut host = Host::new();
    host.run(MS, Some(2_500_000));

    // While the connection carries all of the stream, the stream stays,
    // and below a step more of room it does too.
    for carried in [1_770_000, 2_100_000, 2_400_000, 2_600_000, 2_000_000] {
        host.run(2_000 * MS, Some(carried));
    }

    assert_eq!(host.bitrate(), STEP_1_76);
    assert_eq!(host.told.len(), 1, "told {:?}", host.told);
}

#[test]
fn a_connection_that_carries_less_than_the_stream_takes_brings_it_down_again() {
    let mut host = Host::new();
    host.run(MS, Some(2_500_000));

    let bitrate = host.run(MS, Some(1_750_000));

    // Four fifths of it, and the step below.
    assert_eq!(bitrate, 1_246_756);
}

#[test]
fn the_stream_takes_more_room_a_step_at_a_time_once_the_connection_has_had_it_for_a_second() {
    let mut host = Host::new();
    host.run(MS, Some(2_500_000));

    // The room is first seen a millisecond in.
    assert_eq!(host.run(1_000 * MS, Some(5 * MBIT)), STEP_1_76);
    // One step up, and another once there has been room for it for a
    // second.
    assert_eq!(host.run(MS, Some(5 * MBIT)), STEP_2_10);
    assert_eq!(host.run(1_000 * MS, Some(5 * MBIT)), STEP_2_10);
    assert_eq!(host.run(MS, Some(5 * MBIT)), STEP_2_49);
    // Up to four fifths of 5 Mbit/s, and the step below.
    assert_eq!(host.run(2_002 * MS, Some(5 * MBIT)), STEP_3_53);
    assert_eq!(host.run(5_000 * MS, Some(5 * MBIT)), STEP_3_53);
}

#[test]
fn room_that_comes_and_goes_is_not_taken() {
    let mut host = Host::new();
    host.run(MS, Some(2_500_000));

    for _ in 0..10 {
        host.run(900 * MS, Some(5 * MBIT));
        host.run(MS, Some(2_200_000));
    }

    assert_eq!(host.bitrate(), STEP_1_76);
}

/// A host that came down from the most, more than two seconds ago, and
/// went up again to 3.53 Mbit/s.
fn at_3_53() -> Host {
    let mut host = Host::new();
    host.run(MS, Some(2_500_000));
    host.run(4_004 * MS, Some(5 * MBIT));
    assert_eq!(host.bitrate(), STEP_3_53);
    host
}

#[test]
fn a_bitrate_the_connection_could_not_carry_is_not_asked_for_again_for_a_while() {
    let mut host = at_3_53();

    // Too much: down at once.
    host.run(MS, Some(3_500_000));
    assert_eq!(host.bitrate(), STEP_2_49);
    // Room again, but only for the steps below the one that was too much,
    // for two seconds.
    assert_eq!(host.run(1_990 * MS, Some(5 * MBIT)), STEP_2_97);
    assert_eq!(host.run(20 * MS, Some(5 * MBIT)), STEP_3_53);
}

#[test]
fn a_bitrate_that_is_too_much_again_waits_twice_as_long_each_time() {
    let mut host = at_3_53();

    // The link carries a little less than the step it is at, which the
    // stream tries again and again.
    let mut retried_after = Vec::new();
    for _ in 0..6 {
        host.run(MS, Some(3_500_000));
        let fell = host.now;
        while host.bitrate() < STEP_3_53 {
            host.run(MS, Some(5 * MBIT));
        }
        retried_after.push((host.now - fell).as_secs());
    }

    assert_eq!(retried_after, [2, 4, 8, 16, 16, 16]);
}

#[test]
fn a_stream_still_coming_down_from_a_bitrate_that_was_too_much_waits_for_that_one() {
    let mut host = at_3_53();
    host.run(MS, Some(3_500_000));
    assert_eq!(host.bitrate(), STEP_2_49);

    // The connection's estimate goes on falling, and the stream with it.
    host.run(100 * MS, Some(2_300_000));
    assert_eq!(host.bitrate(), STEP_1_76);

    // It is 3.53 that was too much, and waits; 2.49 does not.
    assert_eq!(host.run(2_002 * MS, Some(5 * MBIT)), STEP_2_49);
}

#[test]
fn a_higher_bitrate_that_is_too_much_soon_after_keeps_the_lower_one_waiting_longer() {
    let mut host = at_3_53();
    // Down to 2.49, and up to 2.97, all a connection of 3.8 Mbit/s lets
    // it take.
    host.run(MS, Some(3_200_000));
    assert_eq!(host.run(3_000 * MS, Some(3_800_000)), STEP_2_97);

    // 2.97 is too much, and then 3.53, as soon as it may be tried.
    host.run(MS, Some(2_900_000));
    assert_eq!(host.run(3_003 * MS, Some(5 * MBIT)), STEP_3_53);
    host.run(MS, Some(3_000_000));
    let fell = host.now;
    while host.bitrate() < STEP_2_97 {
        host.run(MS, Some(5 * MBIT));
    }

    // It is 2.97 that waits, for twice as long.
    assert_eq!((host.now - fell).as_secs(), 4);
}

#[test]
fn a_bitrate_too_much_long_after_the_last_waits_as_the_first_did() {
    let mut host = at_3_53();
    host.run(MS, Some(3_500_000));
    host.run(60_000 * MS, Some(5 * MBIT));
    assert_eq!(host.bitrate(), STEP_3_53);

    host.run(MS, Some(3_500_000));
    let fell = host.now;
    while host.bitrate() < STEP_3_53 {
        host.run(MS, Some(5 * MBIT));
    }

    assert_eq!((host.now - fell).as_secs(), 2);
}

#[test]
fn a_connection_that_finds_no_limit_any_more_has_the_stream_go_back_to_the_most() {
    let mut host = Host::new();
    host.run(MS, Some(2_500_000));

    assert_eq!(host.run(17_000 * MS, None), 20 * MBIT);
    // A step up at a time, once a second.
    let told: Vec<u64> = host.told[1..]
        .iter()
        .map(|(_, target)| u64::from(target.bitrate.get()))
        .collect();
    assert_eq!(
        told,
        [
            STEP_2_10, STEP_2_49, STEP_2_97, STEP_3_53, 4_194_304, 4_987_027, 5_930_745, 7_054_819,
            8_388_608, 9_974_054, 11_861_491, 14_109_638, 16_777_216, 19_948_109, 20_000_000
        ]
    );
}

#[test]
fn the_stream_is_never_asked_for_less_than_the_floor() {
    let mut host = Host::new();
    host.run(100 * MS, None);

    // 1920 × 1080 × 60 / 128.
    assert_eq!(host.run(MS, Some(100_000)), 972_000);
    assert_eq!(host.run(5_000 * MS, Some(100_000)), 972_000);
}

#[test]
fn a_stream_allowed_less_than_the_floor_keeps_to_what_it_is_allowed() {
    let mut host = Host::made_for(target(500_000, 60));
    host.run(100 * MS, None);

    assert_eq!(host.run(5_000 * MS, Some(100_000)), 500_000);
}

#[test]
fn the_most_is_never_exceeded() {
    let mut host = Host::made_for(target(3 * MBIT, 60));
    host.run(MS, Some(2 * MBIT));

    assert_eq!(host.run(20_000 * MS, Some(100 * MBIT)), 3 * MBIT);
}

#[test]
fn a_source_faster_than_it_was_told_of_is_told_more_at_once() {
    let mut host = Host::new();
    host.run(2_000 * MS, None);

    // A desktop at 165 Hz: told 120 as soon as the count of the last
    // second is past a tenth above 60, and 240 past a tenth above 120.
    host.source_at(165);
    host.run(800 * MS, None);
    assert_eq!(host.frame_rate(), 240);
    let told: Vec<u32> = host
        .told
        .iter()
        .map(|(_, target)| target.frame_rate.get())
        .collect();
    assert_eq!(told, [120, 240]);
    assert_eq!(host.bitrate(), 20 * MBIT);
}

#[test]
fn a_source_slower_than_it_was_told_of_is_told_so_once_it_keeps_to_it() {
    let mut host = Host::new();
    host.run(2_000 * MS, None);

    host.source_at(25);
    // The count of a second falls to 33, for which 30 is told, in 771 ms, and
    // stays below for two seconds.
    host.run(2_700 * MS, None);
    assert_eq!(host.frame_rate(), 60);
    host.run(100 * MS, None);

    assert_eq!(host.frame_rate(), 30);
}

#[test]
fn a_source_slower_than_a_picture_sent_again_is_told_the_least() {
    let mut host = Host::new();

    host.source_at(4);
    host.run(4_000 * MS, None);

    // 60 halved while it stays at least the 20 a second of a picture sent
    // again.
    assert_eq!(host.frame_rate(), 30);
}

#[test]
fn a_client_sent_fewer_frames_than_its_source_gives_gets_a_larger_share_of_the_bitrate_for_each() {
    let mut host = Host::new();
    host.run(2_000 * MS, None);

    // The client decodes 40 frames a second: from now on it is sent no
    // more, and the encoder is told so at once, before it counts them.
    host.client_most = NonZeroU16::new(40);
    host.source_at(40);
    host.run(MS, None);
    assert_eq!(host.frame_rate(), 40);

    host.run(5_000 * MS, None);
    assert_eq!(host.frame_rate(), 40);
    assert_eq!(host.bitrate(), 20 * MBIT);
    let told: Vec<Target> = host.told.iter().map(|(_, target)| *target).collect();
    assert_eq!(told, [target(20 * MBIT, 40)]);
}

#[test]
fn a_client_that_decodes_more_than_its_source_gives_changes_nothing() {
    let mut host = Host::new();
    host.client_most = NonZeroU16::new(90);

    host.run(5_000 * MS, None);

    assert!(host.told.is_empty(), "told {:?}", host.told);
}

#[test]
fn a_client_that_keeps_up_again_has_the_encoder_told_the_frames_of_its_source_again() {
    let mut host = Host::new();
    host.client_most = NonZeroU16::new(40);
    host.source_at(40);
    host.run(3_000 * MS, None);
    assert_eq!(host.frame_rate(), 40);

    host.client_most = None;
    host.source_at(60);
    host.run(1_000 * MS, None);

    assert_eq!(host.frame_rate(), 60);
}

#[test]
fn a_client_slower_than_a_picture_sent_again_is_told_what_it_decodes() {
    let mut host = Host::new();
    host.client_most = NonZeroU16::new(10);
    host.source_at(10);

    host.run(4_000 * MS, None);

    // Each frame comes a tenth of a second after the last: one that took
    // as long to cross the connection would still be on time.
    assert_eq!(host.frame_rate(), 10);
}

#[test]
fn a_screen_that_stands_still_changes_nothing() {
    let mut host = Host::new();
    host.run(2_000 * MS, Some(10 * MBIT));
    let told = host.told.clone();

    host.source_at(0);
    host.run(10_000 * MS, Some(10 * MBIT));

    assert_eq!(host.told, told);
    assert_eq!(host.frame_rate(), 60);
}

#[test]
fn the_floor_follows_the_frames_a_second_the_encoder_is_told_of() {
    let mut host = Host::new();
    host.source_at(25);
    host.run(4_000 * MS, Some(100_000));

    // 1920 × 1080 × 30 / 128.
    assert_eq!(host.frame_rate(), 30);
    assert_eq!(host.bitrate(), 486_000);
}

#[test]
fn a_rate_is_told_in_halves_and_doubles_of_what_the_source_was_asked_for() {
    let sixty = NonZeroU32::new(60).unwrap();
    let rates: Vec<u32> = [0, 1, 20, 30, 31, 60, 61, 121, 165, 1_000]
        .into_iter()
        .map(|counted| frame_rate_for(counted, sixty).get())
        .collect();

    assert_eq!(rates, [30, 30, 30, 30, 30, 60, 60, 120, 240, 960]);
    let ten = NonZeroU32::new(10).unwrap();
    assert_eq!(frame_rate_for(3, ten).get(), 10);
}

#[test]
fn the_steps_of_the_bitrate_are_four_to_a_doubling() {
    let steps: Vec<u64> = [1_000_000, 1_200_000, 2_000_000, 2_097_152, 3_000_000, 1, 0]
        .into_iter()
        .map(step_below)
        .collect();

    assert_eq!(
        steps,
        [881_852, 1_048_576, STEP_1_76, 2_097_152, STEP_2_97, 1, 0]
    );
}

#[test]
fn an_encoder_that_spends_more_than_it_is_asked_for_is_asked_for_less() {
    let mut host = Host::new();
    host.run(MS, Some(5 * MBIT));
    assert_eq!(host.bitrate(), STEP_3_53);

    // Twice what it is asked for, as a picture that does not get smaller
    // makes an encoder spend: it takes 7 Mbit/s of the 5, and is asked for
    // the step below half of four fifths of them.
    host.overspent = 2;
    host.run(500 * MS, Some(5 * MBIT));

    assert_eq!(host.bitrate(), STEP_1_76);
}

#[test]
fn what_an_encoder_spends_is_judged_by_frames_of_the_rate_it_was_last_told() {
    let mut host = Host::new();
    host.run(MS, Some(5 * MBIT));
    host.overspent = 2;

    // The first frames after a change are not enough to judge by.
    host.run(150 * MS, Some(5 * MBIT));
    assert_eq!(host.bitrate(), STEP_3_53);
    host.run(30 * MS, Some(5 * MBIT));
    assert_eq!(host.bitrate(), STEP_1_76);
}

#[test]
fn keyframes_do_not_count_as_spending_more() {
    let mut rate = RateControl::new(target(20 * MBIT, 60));
    let now = Instant::now();
    for frame in 0..60 {
        let at = now + 16 * MS * frame;
        rate.encoded(SCREEN, 1_000_000, true, at);
        rate.encoded(SCREEN, 1_000, false, at);
    }

    assert_eq!(rate.overspending(now + 960 * MS), (1, 1));
}

/// A host whose source gives 144 frames a second to somebody who sees all of
/// them, of which each takes `needs` bits, or what the bitrate of 20 Mbit/s
/// gives it.
fn fast(needs: u32) -> Host {
    let mut host = Host::new();
    host.source = NonZeroU32::new(144);
    host.source_at(144);
    host.needs = needs;
    host
}

/// The bits of a frame when 144 a second take that `percent` of 20 Mbit/s.
fn taking(percent: u32) -> u32 {
    20_000_000 / 144 * percent / 100
}

#[test]
fn a_source_that_gives_more_when_it_is_asked_for_more_is_followed_once_it_does() {
    let mut host = Host::new();
    host.needs = taking(40);
    host.run(2_000 * MS, None);

    // The display of the client shows 144, and what the screen shows has 60.
    host.source = NonZeroU32::new(144);
    host.run(3_000 * MS, None);
    assert!(host.told.is_empty(), "told {:?}", host.told);

    host.source_at(144);
    host.run(500 * MS, None);
    assert_eq!(host.frame_rate(), 144);
    assert_eq!(host.rate.affordable(), None);

    // Back on a display of 60: told so at once, and nothing else after it.
    host.told.clear();
    host.source = NonZeroU32::new(60);
    host.source_at(60);
    host.run(3_000 * MS, None);
    let told: Vec<Target> = host.told.iter().map(|(_, target)| *target).collect();
    assert_eq!(told, [target(20 * MBIT, 60)]);
}

#[test]
fn a_video_on_a_fast_display_gets_as_much_of_the_bitrate_for_a_frame_as_on_a_slow_one() {
    for (shown, told) in [(60, 60), (30, 30), (25, 30), (72, 72)] {
        let mut host = fast(taking(40));
        host.run(2_000 * MS, None);

        host.source_at(shown);
        host.run(5_000 * MS, None);

        assert_eq!(host.frame_rate(), told, "for a video of {shown}");
    }
}

#[test]
fn a_stream_has_more_than_60_frames_a_second_while_they_leave_some_of_the_bitrate() {
    let mut host = fast(taking(70));

    host.run(3_000 * MS, None);

    assert_eq!(host.rate.affordable(), None);
    assert_eq!(host.frame_rate(), 144);
}

#[test]
fn a_stream_whose_frames_get_coarser_for_one_another_has_60_a_second_soon() {
    let mut host = fast(taking(40));
    host.run(3_000 * MS, None);
    assert_eq!(host.frame_rate(), 144);

    // Motion begins, and every frame takes all it is given.
    host.needs = u32::MAX;
    host.run(260 * MS, None);

    assert_eq!(host.rate.affordable(), NonZeroU16::new(60));
    assert_eq!(host.rate.current, target(20 * MBIT, 60));
    host.source_at(60);
    host.run(5_000 * MS, None);
    assert_eq!(host.rate.current, target(20 * MBIT, 60));
}

#[test]
fn a_stream_has_every_frame_again_once_they_would_leave_half_of_the_bitrate() {
    let mut host = fast(u32::MAX);
    host.run(1_000 * MS, None);
    assert_eq!(host.rate.affordable(), NonZeroU16::new(60));
    // It is sent no more from now on.
    host.source_at(60);

    // Few enough to have gone on with, and not to begin again.
    host.needs = taking(60);
    host.run(5_000 * MS, None);
    assert_eq!(host.rate.affordable(), NonZeroU16::new(60));

    host.needs = taking(45);
    host.run(1_100 * MS, None);
    assert_eq!(host.rate.affordable(), None);
}

#[test]
fn a_stream_that_has_begun_to_have_fewer_frames_does_so_for_a_second() {
    let mut host = fast(u32::MAX);
    while host.rate.affordable().is_none() {
        host.run(MS, None);
    }
    host.source_at(60);
    host.needs = 800;

    host.run(990 * MS, None);
    assert_eq!(host.rate.affordable(), NonZeroU16::new(60));
    host.run(20 * MS, None);
    assert_eq!(host.rate.affordable(), None);
}

#[test]
fn a_connection_that_carries_little_is_sent_what_it_was_before_there_were_faster_displays() {
    let mut slow = Host::new();
    let mut fast = fast(u32::MAX);
    fast.run(1_000 * MS, None);
    slow.run(1_000 * MS, None);
    fast.source_at(60);

    for carried in [6 * MBIT, 2 * MBIT, 100_000] {
        slow.run(2_000 * MS, Some(carried));
        fast.run(2_000 * MS, Some(carried));

        assert_eq!(fast.rate.current, slow.rate.current, "at {carried}");
        assert_eq!(fast.rate.affordable(), NonZeroU16::new(60));
    }
}

#[test]
fn a_connection_that_carries_little_is_not_asked_for_more_because_there_are_more_frames() {
    let mut fast = fast(taking(1));

    fast.run(3_000 * MS, Some(100_000));

    // The floor of 60 frames a second, though it has 144.
    assert_eq!(fast.rate.current, target(972_000, 144));
}

#[test]
fn a_source_of_no_more_than_60_has_all_of_its_frames_whatever_they_take() {
    let mut host = Host::new();
    host.source = NonZeroU32::new(60);

    for carried in [20 * MBIT, 100_000] {
        host.run(3_000 * MS, Some(carried));
        assert_eq!(host.rate.affordable(), None);
        assert_eq!(host.frame_rate(), 60);
    }
}

#[test]
fn a_source_is_told_its_own_rate_halved_down_to_60_and_what_60_is_halved_to() {
    let rates = |most| rates(NonZeroU32::new(most).unwrap()).collect::<Vec<_>>();

    assert_eq!(rates(60), [60, 30]);
    assert_eq!(rates(144), [144, 72, 60, 30]);
    assert_eq!(rates(165), [165, 82, 60, 30]);
    assert_eq!(rates(240), [240, 120, 60, 30]);
    assert_eq!(rates(24), [24]);
    assert_eq!(rates(1), [1]);
}

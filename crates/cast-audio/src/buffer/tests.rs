//! The buffer between a network and a sound card that exist in numbers
//! only: time is what the test says it is.

use super::*;
use crate::Encoder;
use crate::backend::raw::{RawDecoder, RawEncoder};
use crate::sound::Sound;

/// Samples a sound card takes at a time, unless a test says otherwise.
const PERIOD: u32 = 480;

/// Sound says in every sample when it was captured, in hundreds of seconds
/// and this much, which keeps the first from being quiet.
const NOT_QUIET: f64 = 0.01;

/// The least delay from capture to the player, in milliseconds, with a
/// millisecond to settle in.
const LEAST: f64 = 10.0 + 10.0 + 2.0 + 1.0;

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// The packet of frame `number` of a sound that never pauses.
fn packet(number: u32) -> EncodedSound {
    packet_at(number.into(), FRAME_TIME * number, true)
}

fn packet_at(number: u64, pts: Duration, sounds: bool) -> EncodedSound {
    let mut samples = Box::new([SILENCE; FRAME_LEN]);
    if sounds {
        for (at, sample) in (0_u32..).zip(samples.iter_mut()) {
            let captured = pts.as_secs_f64() + f64::from(at) / f64::from(SAMPLE_RATE);
            #[allow(clippy::cast_possible_truncation, reason = "a sample is an f32")]
            let said = (captured / 100.0 + NOT_QUIET) as f32;
            *sample = [said; 2];
        }
    }
    let encoded = RawEncoder::default().encode(&Sound { pts, samples });
    EncodedSound {
        number,
        ..encoded.unwrap()
    }
}

/// A buffer, what is on its way to it, and what was heard from it.
struct Trial {
    buffer: JitterBuffer,
    start: Instant,
    /// Packets with when each arrives, in that order.
    coming: Vec<(Duration, EncodedSound)>,
    /// When the player takes samples next.
    now: Duration,
    period: u32,
    /// How much longer the player's second is than the host's, in
    /// millionths.
    drift: f64,
    /// Delay from capture until it was handed to the player, of the first
    /// sample of each period that sounded, with when that was.
    delays: Vec<(Duration, Duration)>,
}

impl Trial {
    /// A trial of `packets`, each with how long after the end of its frame
    /// it arrives.
    fn of(packets: impl IntoIterator<Item = (Duration, EncodedSound)>) -> Self {
        let mut coming: Vec<_> = packets
            .into_iter()
            .map(|(delay, packet)| (packet.pts + FRAME_TIME + delay, packet))
            .collect();
        coming.sort_by_key(|(arrives, _)| *arrives);
        Self {
            buffer: JitterBuffer::new(Box::new(RawDecoder)),
            start: Instant::now(),
            coming,
            // Between two packets: they are never taken just as they come.
            now: ms(3),
            period: PERIOD,
            drift: 0.0,
            delays: Vec::new(),
        }
    }

    /// Lets the player play until `end`.
    fn play_until(&mut self, end: Duration) {
        let mut out = vec![SILENCE; self.period as usize];
        while self.now < end {
            let arrived = self.coming.partition_point(|(at, _)| *at <= self.now);
            for (at, packet) in self.coming.drain(..arrived) {
                self.buffer.put(packet, self.start + at);
            }
            self.buffer.fill(&mut out, self.start + self.now);

            let said = f64::from(out[0][0]) - NOT_QUIET;
            if said > -NOT_QUIET / 2.0 {
                let captured = Duration::from_secs_f64((said * 100.0).max(0.0));
                self.delays
                    .push((self.now, self.now.saturating_sub(captured)));
            }
            let period = f64::from(self.period) / f64::from(SAMPLE_RATE);
            self.now += Duration::from_secs_f64(period * (1.0 + self.drift / 1e6));
        }
    }

    /// The longest and the shortest delay from `from` on, in milliseconds.
    /// Of it [`LEAST`] is the frame itself, a period of the player and what
    /// is held on any network.
    fn delay_since(&self, from: Duration) -> (f64, f64) {
        let since = || {
            let since = self.delays.iter().filter(|(at, _)| *at >= from);
            since.map(|(_, delay)| delay.as_secs_f64() * 1e3)
        };
        assert!(since().count() > 0, "nothing was heard");
        (
            since().fold(f64::MIN, f64::max),
            since().fold(f64::MAX, f64::min),
        )
    }

    fn report(&self) -> Report {
        self.buffer.report()
    }
}

/// Numbers from 0 to 1 that look random and are the same in every run.
fn noise() -> impl FnMut() -> f64 {
    let mut state = 0x2545_f491_u32;
    move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        f64::from(state) / f64::from(u32::MAX)
    }
}

#[test]
fn on_an_even_network_every_frame_is_played_soon_after_it_came() {
    let mut trial = Trial::of((0..1_500).map(|number| (ms(40), packet(number))));

    trial.play_until(ms(14_900));

    let report = trial.report();
    assert_eq!((report.guessed, report.late, report.skipped), (0, 0, 0));
    assert!(report.played > 1_480, "{report:?}");
    let (longest, _) = trial.delay_since(ms(10_000));
    assert!(longest < LEAST + 40.0, "{longest:.2} ms");
}

#[test]
fn the_report_says_when_the_sound_that_is_heard_was_captured() {
    // One in ten is lost: a frame that is guessed has its time too.
    let packets = (0..2_000).filter(|number| number % 10 != 5);
    let mut trial = Trial::of(packets.map(|number| (ms(3), packet(number))));

    for second in 2..19 {
        trial.play_until(ms(second * 1_000));

        let (captured, turn) = trial.buffer.report().taken.unwrap();
        let turn = turn - trial.start;
        // What is taken now may be the end of one frame and the beginning
        // of the next.
        assert!(
            turn.abs_diff(trial.now) < ms(20),
            "its turn was at {turn:?}"
        );
        let (_, delay) = *trial.delays.last().unwrap();
        let said = turn.saturating_sub(captured);
        assert!(said.abs_diff(delay) < ms(1), "{said:?}, not {delay:?}");
    }
}

#[test]
fn sound_is_held_for_as_long_as_packets_vary_and_no_longer() {
    for vary in [5.0, 20.0] {
        let mut noise = noise();
        let mut trial = Trial::of((0..6_000).map(|number| {
            let delay = Duration::from_secs_f64(noise() * vary / 1e3);
            (delay, packet(number))
        }));

        trial.play_until(ms(59_000));

        let report = trial.report();
        assert!(report.guessed <= 20, "{vary} ms: {report:?}");
        let (longest, _) = trial.delay_since(ms(20_000));
        assert!(longest < LEAST + vary, "{vary} ms: {longest:.2} ms");
    }
}

#[test]
fn sound_is_held_longer_for_as_long_as_somebody_asks() {
    let mut trial = Trial::of((0..9_000).map(|number| (ms(0), packet(number))));
    let mut asked = |least, seconds: u64| {
        trial.buffer.hold_at_least(least);
        let start = trial.now;
        trial.play_until(start + ms(seconds * 1_000));
        trial.delay_since(start + ms((seconds - 1) * 1_000))
    };

    // The frame itself is on top of all.
    let (longest, shortest) = asked(ms(60), 30);
    assert!(longest < 71.0 && shortest > 70.0, "{shortest} to {longest}");
    // More than is granted: 100 ms beyond the 12 that the network calls for.
    let (longest, shortest) = asked(ms(500), 30);
    assert!(
        longest < 123.0 && shortest > 122.0,
        "{shortest} to {longest}"
    );
    let (longest, _) = asked(Duration::ZERO, 29);
    assert!(longest < LEAST, "{longest}");

    // Nobody heard it being brought there.
    let report = trial.report();
    assert_eq!((report.guessed, report.skipped, report.late), (0, 0, 0));
}

#[test]
fn a_packet_that_is_lost_is_guessed_and_delays_nothing() {
    let sent = (0..1_500).filter(|number| number % 50 != 7);
    let mut trial = Trial::of(sent.map(|number| (ms(0), packet(number))));

    trial.play_until(ms(14_900));

    let report = trial.report();
    assert_eq!((report.guessed, report.late, report.skipped), (30, 0, 0));
    let (longest, _) = trial.delay_since(ms(10_000));
    assert!(longest < LEAST, "{longest:.2} ms");
}

#[test]
fn a_burst_of_losses_costs_its_own_frames_alone() {
    let sent = (0..1_500).filter(|number| !(800..805).contains(number));
    let mut trial = Trial::of(sent.map(|number| (ms(0), packet(number))));

    trial.play_until(ms(14_900));

    let report = trial.report();
    assert_eq!((report.guessed, report.late, report.skipped), (5, 0, 0));
}

#[test]
fn sound_begins_once_it_was_held_as_long_as_it_should_be() {
    let mut trial = Trial::of((0..100).map(|number| (ms(0), packet(number))));

    trial.play_until(ms(500));

    // 20 ms, until enough packets have come, and not the least.
    let (_, first) = trial.delays[0];
    let first = first.as_secs_f64() * 1e3;
    assert!(
        (LEAST + 17.0 - 1.0..LEAST + 19.0).contains(&first),
        "{first:.2} ms"
    );
}

#[test]
fn a_packet_that_comes_long_after_its_turn_is_late_and_nothing_else() {
    let mut trial = Trial::of((0..1_500).map(|number| {
        let delay = if number == 1_000 { 150 } else { 0 };
        (ms(delay), packet(number))
    }));

    trial.play_until(ms(14_900));

    let report = trial.report();
    assert_eq!((report.guessed, report.late, report.skipped), (1, 1, 0));
}

#[test]
fn sound_that_a_host_left_out_is_waited_for_where_it_is_missing() {
    // The host had no sound for 50 ms, and made no packets of it.
    let mut trial = Trial::of((0..1_000_u32).map(|number| {
        let pts = FRAME_TIME * number + ms(if number < 500 { 0 } else { 50 });
        let delay = if number % 5 == 3 { 20 } else { 0 };
        (ms(delay), packet_at(number.into(), pts, true))
    }));

    trial.play_until(ms(9_900));

    let report = trial.report();
    // It is guessed at until the next packet says that nothing was lost.
    assert!((1..=5).contains(&report.guessed), "{report:?}");
    assert_eq!((report.late, report.skipped), (0, 0));
    let (longest, shortest) = trial.delay_since(ms(4_500));
    assert!(longest < LEAST + 20.0 + 6.0, "{longest:.2} ms");
    assert!(shortest > LEAST + 20.0 - 3.0, "{shortest:.2} ms");
}

#[test]
fn what_an_outage_held_up_is_not_played_from_its_beginning() {
    // Nothing comes for 250 ms, and then all of it.
    let mut trial = Trial::of((0..1_000).map(|number| {
        let into = u64::from(number % 500);
        let stalled = number >= 500 && into < 25;
        (
            ms(if stalled { 250 - 10 * into } else { 0 }),
            packet(number),
        )
    }));

    trial.play_until(ms(9_900));

    // As long as anything is ever held, and what it takes to begin with a
    // whole packet.
    let (longest, _) = trial.delay_since(ms(5_300));
    assert!(longest < LEAST + 100.0 + 13.0, "{longest:.2} ms");
}

#[test]
fn after_a_long_outage_sound_goes_on_with_what_is_new() {
    let sent = (0..1_500).filter(|number| !(800..900).contains(number));
    let mut trial = Trial::of(sent.map(|number| (ms(0), packet(number))));

    trial.play_until(ms(14_900));

    let report = trial.report();
    // After the tenth guess there is silence.
    assert_eq!(report.guessed, 10);
    let (longest, _) = trial.delay_since(ms(9_100));
    assert!(longest < LEAST, "{longest:.2} ms");
}

#[test]
fn the_last_guess_before_silence_fades_out() {
    /// Guesses that are as loud as can be, however many.
    struct Loud(RawDecoder);
    impl Decoder for Loud {
        fn decode(&mut self, data: &[u8], frame: &mut Frame) -> Result<(), crate::AudioError> {
            self.0.decode(data, frame)
        }
        fn conceal(&mut self, frame: &mut Frame) -> Result<(), crate::AudioError> {
            frame.fill([1.0; 2]);
            Ok(())
        }
    }
    let mut buffer = JitterBuffer::new(Box::new(Loud(RawDecoder)));
    let start = Instant::now();
    buffer.put(packet(0), start);

    // Long after it came: a frame of sound, ten that are guessed, silence.
    let mut out = vec![SILENCE; 480 * 12];
    buffer.fill(&mut out, start + ms(200));

    assert_eq!(buffer.report().guessed, 10);
    assert!(out[480 * 10 - 20][0] > 0.99);
    let steps = out[480 * 9..].windows(2);
    let largest = steps.map(|pair| (pair[1][0] - pair[0][0]).abs());
    assert!(largest.fold(0.0, f32::max) < 0.01, "it clicks");
    assert!(peak(&out[480 * 11 + 20..]) < 1e-6);
}

#[test]
fn packets_out_of_order_and_twice_are_played_once_in_theirs() {
    // Every tenth is overtaken by the next, and every one comes again 25 ms
    // later, long after it was played.
    let mut trial = Trial::of((0..1_500).flat_map(|number| {
        let delay = ms(if number % 10 == 0 { 11 } else { 0 });
        [(delay, packet(number)), (delay + ms(25), packet(number))]
    }));

    trial.play_until(ms(14_900));

    let report = trial.report();
    assert_eq!((report.guessed, report.late), (0, 0));
    // The second copies are not taken for packets that were delayed.
    let (longest, _) = trial.delay_since(ms(10_000));
    assert!(longest < LEAST + 11.0, "{longest:.2} ms");
    let times = trial
        .delays
        .iter()
        .map(|(at, delay)| at.saturating_sub(*delay));
    assert!(times.is_sorted(), "sound went back");
}

#[test]
fn clocks_that_drift_apart_are_brought_together_unheard() {
    for drift in [-200.0, 200.0] {
        let mut trial = Trial::of((0..9_000).map(|number| (ms(0), packet(number))));
        trial.drift = drift;

        // In 90 s they come 18 ms apart, which is more than is held.
        trial.play_until(ms(89_000));

        let report = trial.report();
        assert_eq!((report.guessed, report.skipped), (0, 0), "at {drift}");
        let (longest, shortest) = trial.delay_since(ms(20_000));
        assert!(longest < LEAST, "at {drift}: {longest:.2} ms");
        assert!(shortest > LEAST - 2.0, "at {drift}: {shortest:.2} ms");
    }
}

#[test]
fn a_period_that_is_no_frame_long_is_served_too() {
    for period in [128, 441, 1_024] {
        let mut trial = Trial::of((0..3_000).map(|number| (ms(0), packet(number))));
        trial.period = period;

        trial.play_until(ms(29_000));

        let report = trial.report();
        assert_eq!(report.guessed, 0, "{period} samples");
        let (longest, _) = trial.delay_since(ms(15_000));
        let period_ms = f64::from(period) / 48.0;
        assert!(
            longest < LEAST - 10.0 + period_ms,
            "{period} samples: {longest:.2} ms"
        );
    }
}

#[test]
fn a_network_that_stands_still_makes_the_buffer_hold_more_at_once() {
    // From 5 s on, the network stands still for 60 ms twice a second.
    let stalls = |number: u32| {
        let into = number % 50;
        let stalled = number >= 500 && into < 6;
        ms(if stalled {
            u64::from(60 - 10 * into)
        } else {
            0
        })
    };
    let mut trial = Trial::of((0..2_000).map(|number| (stalls(number), packet(number))));

    // Three packets are left behind before one is held for, so the longest
    // delay counts from the fourth time on.
    trial.play_until(ms(6_900));
    let early = trial.report();
    trial.play_until(ms(19_000));
    let report = trial.report();

    assert!(early.guessed > 0, "the first is not foreseen");
    assert!(early.guessed <= 15, "{early:?}");
    assert_eq!(report.guessed, early.guessed, "it was not learned from");
    let (longest, _) = trial.delay_since(ms(10_000));
    assert!(longest < LEAST + 60.0, "{longest:.2} ms");
}

#[test]
fn what_was_held_for_a_bad_network_is_let_go_once_it_is_better() {
    let mut noise = noise();
    let mut trial = Trial::of((0..4_000).map(|number| {
        let delay = if number < 1_000 { noise() * 30.0 } else { 0.0 };
        (Duration::from_secs_f64(delay / 1e3), packet(number))
    }));

    trial.play_until(ms(39_000));

    let (longest, _) = trial.delay_since(ms(32_000));
    assert!(longest < LEAST, "{longest:.2} ms");
    // By playing faster, and not by leaving anything out.
    let report = trial.report();
    assert_eq!(report.skipped, 0);
}

/// Two seconds of sound, then `quiet` frames of silence, a pause until the
/// tenth second, and sound again.
fn with_a_pause(quiet: u32) -> impl Iterator<Item = (Duration, EncodedSound)> {
    let before = (0..200 + quiet).map(|number| {
        let sounds = number < 200;
        packet_at(number.into(), FRAME_TIME * number, sounds)
    });
    let after = (0..400).map(move |number| {
        let pts = ms(10_000) + FRAME_TIME * number;
        packet_at((200 + quiet + number).into(), pts, true)
    });
    before.chain(after).map(|packet| (ms(0), packet))
}

#[test]
fn a_host_that_pauses_is_not_taken_for_a_loss() {
    let mut trial = Trial::of(with_a_pause(20));

    trial.play_until(ms(13_900));

    let report = trial.report();
    assert_eq!((report.guessed, report.late), (0, 0));
    let (longest, _) = trial.delay_since(ms(10_000));
    assert!(longest < LEAST + 1.0, "{longest:.2} ms");
}

#[test]
fn what_piles_up_is_left_out_while_the_sound_is_quiet() {
    let mut trial = Trial::of(with_a_pause(20));
    trial.play_until(ms(1_500));

    // The player stands still for 80 ms, less than calls for a jump.
    trial.now += ms(80);
    trial.play_until(ms(1_900));
    assert_eq!(trial.report().skipped, 0);
    trial.play_until(ms(9_000));

    assert!(trial.report().skipped >= 5, "{:?}", trial.report());
}

#[test]
fn a_player_that_stood_still_for_long_goes_on_with_what_is_new() {
    let mut trial = Trial::of((0..1_500).map(|number| (ms(0), packet(number))));
    trial.play_until(ms(5_000));

    trial.now += ms(700);
    trial.play_until(ms(6_000));

    let (longest, _) = trial.delay_since(ms(5_800));
    assert!(longest < 130.0, "{longest:.2} ms");
}

#[test]
fn a_packet_that_cannot_be_decoded_is_a_packet_lost() {
    let mut trial = Trial::of((0..500).map(|number| {
        let mut packet = packet(number);
        if number == 300 {
            packet.data = vec![7; 100].into();
        }
        (ms(0), packet)
    }));

    trial.play_until(ms(4_900));

    assert_eq!(trial.report().guessed, 1);
}

#[test]
fn another_stream_is_played_as_soon_as_the_first_was() {
    let mut buffer = JitterBuffer::new(Box::new(RawDecoder));
    let start = Instant::now();
    let mut out = [SILENCE; PERIOD as usize];
    // Each is numbered and stamped from 0 on, whenever it begins.
    let mut play = |buffer: &mut JitterBuffer, begun: Instant| {
        for number in 0..100 {
            let now = begun + FRAME_TIME * number;
            buffer.put(packet(number), now);
            buffer.fill(&mut out, now + ms(3));
        }
        buffer.report()
    };

    let first = play(&mut buffer, start);
    buffer.begin_anew();
    assert_eq!(buffer.report().taken, None);
    let both = play(&mut buffer, start + ms(20_000));

    assert!(first.played > 90, "{first:?}");
    assert_eq!(both.played, 2 * first.played);
    assert_eq!((both.guessed, both.late), (0, 0));
    assert!(both.held <= first.held + ms(1), "{first:?} {both:?}");
}

#[test]
fn a_peer_that_lies_breaks_nothing_but_its_own_sound() {
    let mut noise = noise();
    let mut buffer = JitterBuffer::new(Box::new(RawDecoder));
    let start = Instant::now();
    let mut out = [SILENCE; 480];

    for round in 0..2_000_u32 {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss,
            reason = "any number will do"
        )]
        let mut any = || (noise() * u64::MAX as f64) as u64;
        let number = match round % 4 {
            0 => any(),
            1 => u64::MAX,
            _ => u64::from(round),
        };
        let pts = match round % 3 {
            0 => Duration::MAX,
            1 => Duration::from_micros(any()),
            _ => FRAME_TIME * round,
        };
        let now = start + FRAME_TIME * round;
        buffer.put(packet_at(number, ms(0), true), now);
        let lie = EncodedSound {
            pts,
            ..packet_at(number.wrapping_add(1), ms(0), true)
        };
        buffer.put(lie, now);
        buffer.fill(&mut out, now);
    }
}

#[test]
fn a_buffer_shared_with_another_thread_plays_the_same() {
    let shared = Arc::new(Mutex::new(JitterBuffer::new(Box::new(RawDecoder))));
    let mut source: Box<dyn SoundSource> = Box::new(Arc::clone(&shared));
    let start = Instant::now();

    shared.lock().unwrap().put(packet(0), start);
    let mut out = [SILENCE; 480];
    source.fill(&mut out, start + ms(30));

    assert_eq!(shared.lock().unwrap().report().played, 1);
    assert!(out[100][0] > 0.0);
}

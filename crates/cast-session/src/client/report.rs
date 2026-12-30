//! What a client says, once a second, about the stream it shows.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cast_core::metrics::{self, Unit};
use cast_words::Stream;

use super::journey::Stages;
use crate::measure::{self, REPORT_INTERVAL, Span};

/// Measures a stream, over one window at a time and as a whole.
///
/// Both threads of a client count what they see of the stream here. The
/// one that presents closes the windows: it is the one that never waits
/// for long.
#[derive(Debug)]
pub(crate) struct Meter {
    measured: Mutex<Measured>,
}

#[derive(Debug)]
struct Measured {
    window: Window,
    /// How many frames had been replaced, before they were shown, when
    /// the window opened.
    replaced_before: u64,
    /// The way to the host and back, as last told.
    round_trip: Option<Duration>,
    /// From capture to presentation, over the whole stream.
    latency: Span,
    /// The same over the last window that was closed.
    latency_of_late: Option<Duration>,
}

/// What one window counts.
#[derive(Debug)]
struct Window {
    started: Instant,
    bytes: u64,
    /// Frames the client left out to catch up.
    skipped: u64,
    lost: u64,
    presented: u64,
    host: Span,
    path: Span,
    queue: Span,
    decode: Span,
    present: Span,
    /// Of the frames whose time to the screen is known.
    screen: Span,
    desktop: Span,
    latency: Span,
    /// From capture to the player, of what was heard.
    sound: Span,
    /// Frames of sound that were guessed.
    guessed: u64,
}

/// How a stream went over one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Report {
    /// Frames shown each second.
    pub(crate) fps: f64,
    /// Bits of video that arrived each second.
    pub(crate) bitrate: f64,
    /// Frames each second that arrived and were not shown because a newer
    /// one was ready first: replaced before the renderer was free, or left
    /// out by a client that fell behind.
    pub(crate) skipped: f64,
    /// Frames lost each second.
    pub(crate) lost: f64,
    /// What each stage took on average, if it is known of any frame.
    pub(crate) stages: Option<Stages>,
    /// From capture to presentation: the average, and the slowest frame.
    pub(crate) latency: Option<(Duration, Duration)>,
    /// The way to the host and back, if it is known.
    pub(crate) round_trip: Option<Duration>,
    /// The sound, if any was heard whose age is known.
    pub(crate) sound: Option<SoundReport>,
}

/// How the sound of a stream went over one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SoundReport {
    /// From capture to its turn among the samples the player takes, on
    /// average. What the player does with them comes on top.
    pub(crate) latency: Duration,
    /// Frames of 10 ms guessed each second, because they had not come.
    pub(crate) guessed: f64,
}

impl Meter {
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self {
            measured: Mutex::new(Measured {
                window: Window::starting_at(now),
                replaced_before: 0,
                round_trip: None,
                latency: Span::default(),
                latency_of_late: None,
            }),
        }
    }

    /// Goes on with another stream, which begins at `now`. Only the latency
    /// of the frames shown so far still counts.
    pub(crate) fn begin_anew(&self, now: Instant) {
        let mut measured = self.measured();
        measured.window = Window::starting_at(now);
        measured.replaced_before = 0;
        measured.round_trip = None;
        measured.latency_of_late = None;
    }

    /// Counts a frame of `bytes` bytes that arrived.
    pub(crate) fn arrived(&self, bytes: usize) {
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        let window = &mut self.measured().window;
        window.bytes = window.bytes.saturating_add(bytes);
    }

    /// Counts `frames` that the client left out to catch up.
    pub(crate) fn skipped(&self, frames: u64) {
        let window = &mut self.measured().window;
        window.skipped = window.skipped.saturating_add(frames);
    }

    /// Counts `frames` that were lost.
    pub(crate) fn lost(&self, frames: u64) {
        let window = &mut self.measured().window;
        window.lost = window.lost.saturating_add(frames);
    }

    /// Takes note of how long the way to the host and back takes.
    pub(crate) fn round_trip(&self, round_trip: Duration) {
        self.measured().round_trip = Some(round_trip);
    }

    /// Counts a frame that was shown, after `stages` if they are known.
    pub(crate) fn presented(&self, stages: Option<Stages>) {
        let mut measured = self.measured();
        measured.window.presented += 1;
        let Some(stages) = stages else { return };
        measured.window.host.add(stages.host);
        measured.window.path.add(stages.path);
        measured.window.queue.add(stages.queue);
        measured.window.decode.add(stages.decode);
        measured.window.present.add(stages.present);
        if let Some(screen) = stages.screen {
            measured.window.screen.add(screen);
        }
        if let Some(desktop) = stages.desktop {
            measured.window.desktop.add(desktop);
        }
        measured.window.latency.add(stages.total());
        measured.latency.add(stages.total());
    }

    /// Counts that sound was heard, `age` after its capture if that is known,
    /// and that `guessed` frames of it since the last had not come.
    pub(crate) fn heard(&self, age: Option<Duration>, guessed: u64) {
        let window = &mut self.measured().window;
        if let Some(age) = age {
            window.sound.add(age);
        }
        window.guessed = window.guessed.saturating_add(guessed);
    }

    /// The report of the window, if at `now` it has lasted its time; a new
    /// one opens then. `replaced` is how many frames of the whole stream
    /// were replaced before they were shown.
    pub(crate) fn report_if_due(&self, replaced: u64, now: Instant) -> Option<Report> {
        let mut measured = self.measured();
        let window = &measured.window;
        let elapsed = now.saturating_duration_since(window.started);
        if elapsed < REPORT_INTERVAL {
            return None;
        }

        let stages = || {
            Some(Stages {
                host: window.host.mean()?,
                path: window.path.mean()?,
                queue: window.queue.mean()?,
                decode: window.decode.mean()?,
                present: window.present.mean()?,
                screen: window.screen.mean(),
                desktop: window.desktop.mean(),
            })
        };
        let skipped = replaced
            .saturating_sub(measured.replaced_before)
            .saturating_add(window.skipped);
        let report = Report {
            fps: measure::per_second(window.presented, elapsed),
            bitrate: measure::per_second(window.bytes.saturating_mul(8), elapsed),
            skipped: measure::per_second(skipped, elapsed),
            lost: measure::per_second(window.lost, elapsed),
            stages: stages(),
            latency: window.latency.mean().zip(window.latency.longest()),
            round_trip: measured.round_trip,
            sound: window.sound.mean().map(|latency| SoundReport {
                latency,
                guessed: measure::per_second(window.guessed, elapsed),
            }),
        };
        measured.latency_of_late = measured.window.latency.mean();
        measured.window = Window::starting_at(now);
        measured.replaced_before = replaced;
        Some(report)
    }

    /// From capture to presentation, on average over the whole stream, if
    /// it is known of any frame.
    pub(crate) fn latency(&self) -> Option<Duration> {
        self.measured().latency.mean()
    }

    /// The same over the window before this one, if any frame was shown.
    pub(crate) fn latency_of_late(&self) -> Option<Duration> {
        self.measured().latency_of_late
    }

    fn measured(&self) -> MutexGuard<'_, Measured> {
        // What is counted is whole after every change: a thread that
        // panicked left nothing halfway.
        self.measured.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Window {
    fn starting_at(now: Instant) -> Self {
        Self {
            started: now,
            bytes: 0,
            skipped: 0,
            lost: 0,
            presented: 0,
            host: Span::default(),
            path: Span::default(),
            queue: Span::default(),
            decode: Span::default(),
            present: Span::default(),
            screen: Span::default(),
            desktop: Span::default(),
            latency: Span::default(),
            sound: Span::default(),
            guessed: 0,
        }
    }
}

impl Report {
    /// Whether nothing of the stream moved: a screen that does not change
    /// sends nothing, and nor does a machine that plays nothing.
    pub(crate) fn is_still(&self) -> bool {
        // No rate is below nothing, so their sum is nothing only when
        // each of them is.
        self.fps + self.bitrate + self.skipped + self.lost <= 0.0 && self.sound.is_none()
    }

    /// The report in the few words a title bar has room for, which are those
    /// of `words`.
    pub(crate) fn caption(&self, words: &Stream) -> String {
        let ms = |time: Duration| format!("{:.0}", time.as_secs_f64() * 1_000.0);
        let mut parts = vec![
            format!("{:.0} fps", self.fps),
            format!("{:.1} Mbit/s", self.bitrate / 1e6),
        ];
        if let (Some((latency, _)), Some(stages)) = (self.latency, self.stages) {
            let names = &words.stages;
            let known = [
                (names.host, Some(stages.host)),
                (names.path, Some(stages.path)),
                (names.queue, Some(stages.queue)),
                (names.decode, Some(stages.decode)),
                (names.show, Some(stages.present)),
                (names.screen, stages.screen),
                (names.desktop, stages.desktop),
            ];
            let known = known.into_iter();
            let each: Vec<_> = known
                .filter_map(|(name, time)| Some(format!("{name} {}", ms(time?))))
                .collect();
            parts.push(format!("{} ms ({})", ms(latency), each.join(" + ")));
        }
        if let Some(sound) = self.sound {
            parts.push(format!("{} {} ms", words.sound, ms(sound.latency)));
        }
        parts.join(" \u{b7} ")
    }

    /// Records the report as the metrics of a client, and says it in one
    /// line of the log.
    pub(crate) fn publish(&self) {
        metrics::record("client.fps", self.fps, Unit::FramesPerSecond);
        metrics::record("client.bitrate", self.bitrate, Unit::BitsPerSecond);
        metrics::record("client.skipped", self.skipped, Unit::FramesPerSecond);
        metrics::record("client.lost", self.lost, Unit::FramesPerSecond);
        if let Some((mean, longest)) = self.latency {
            metrics::duration("client.latency", mean);
            metrics::duration("client.latency.max", longest);
        }
        if let Some(stages) = self.stages {
            metrics::duration("client.latency.host", stages.host);
            metrics::duration("client.latency.path", stages.path);
            metrics::duration("client.latency.queue", stages.queue);
            metrics::duration("client.latency.decode", stages.decode);
            metrics::duration("client.latency.present", stages.present);
            if let Some(screen) = stages.screen {
                metrics::duration("client.latency.screen", screen);
            }
            if let Some(desktop) = stages.desktop {
                metrics::duration("client.latency.desktop", desktop);
            }
        }
        if let Some(round_trip) = self.round_trip {
            metrics::duration("client.round_trip", round_trip);
        }
        if let Some(sound) = self.sound {
            metrics::duration("client.sound.latency", sound.latency);
            metrics::record("client.sound.guessed", sound.guessed, Unit::FramesPerSecond);
        }

        tracing::info!(
            fps = measure::tenths(self.fps),
            mbit = measure::tenths(self.bitrate / 1e6),
            skipped = measure::tenths(self.skipped),
            lost = measure::tenths(self.lost),
            latency_ms = self.latency.map(|(mean, _)| measure::millis(mean)),
            host_ms = self.stages.map(|stages| measure::millis(stages.host)),
            path_ms = self.stages.map(|stages| measure::millis(stages.path)),
            queue_ms = self.stages.map(|stages| measure::millis(stages.queue)),
            decode_ms = self.stages.map(|stages| measure::millis(stages.decode)),
            present_ms = self.stages.map(|stages| measure::millis(stages.present)),
            screen_ms = self
                .stages
                .and_then(|stages| stages.screen)
                .map(measure::millis),
            desktop_ms = self
                .stages
                .and_then(|stages| stages.desktop)
                .map(measure::millis),
            round_trip_ms = self.round_trip.map(measure::millis),
            sound_ms = self.sound.map(|sound| measure::millis(sound.latency)),
            sound_guessed = self.sound.map(|sound| measure::tenths(sound.guessed)),
            "client stream"
        );
    }
}

#[cfg(test)]
mod tests {
    use cast_words::Language;

    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const ENGLISH: Stream = Language::English.words().stream;

    fn stages(host: u32, path: u32, queue: u32, decode: u32, present: u32) -> Stages {
        Stages {
            host: host * MS,
            path: path * MS,
            queue: queue * MS,
            decode: decode * MS,
            present: present * MS,
            screen: None,
            desktop: None,
        }
    }

    /// Like [`stages`], on a system that said when the frame reached the
    /// screen, and how often the display refreshes.
    fn to_the_screen(stages: Stages, screen: u32, desktop: u32) -> Stages {
        Stages {
            screen: Some(screen * MS),
            desktop: Some(desktop * MS),
            ..stages
        }
    }

    #[test]
    fn a_window_reports_once_it_has_lasted_its_time_and_not_before() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        meter.arrived(1_000);
        meter.presented(Some(stages(1, 2, 3, 4, 5)));

        assert_eq!(meter.report_if_due(0, start + 999 * MS), None);
        assert!(meter.report_if_due(0, start + 1_000 * MS).is_some());
    }

    #[test]
    fn a_report_says_what_each_thread_counted() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        for _ in 0..3 {
            meter.arrived(1_000);
        }
        meter.lost(2);
        meter.skipped(2);
        meter.round_trip(40 * MS);
        meter.presented(Some(stages(2, 15, 5, 4, 6)));
        meter.presented(Some(stages(4, 25, 15, 6, 10)));
        // A frame whose way is not known is shown all the same.
        meter.presented(None);

        let report = meter.report_if_due(1, start + 2_000 * MS).unwrap();

        let expected = Report {
            fps: 1.5,
            bitrate: 12_000.0,
            skipped: 1.5,
            lost: 1.0,
            stages: Some(stages(3, 20, 10, 5, 8)),
            latency: Some((46 * MS, 60 * MS)),
            round_trip: Some(40 * MS),
            sound: None,
        };
        assert_eq!(report, expected);
    }

    #[test]
    fn each_window_counts_only_what_happened_in_it() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        meter.arrived(9_999);
        meter.lost(7);
        meter.skipped(3);
        meter.round_trip(40 * MS);
        meter.presented(Some(stages(50, 25, 25, 50, 50)));
        meter.report_if_due(5, start + 1_000 * MS).unwrap();

        meter.arrived(500);
        meter.presented(Some(stages(1, 1, 0, 1, 1)));
        let report = meter.report_if_due(6, start + 2_000 * MS).unwrap();

        assert!((report.fps - 1.0).abs() < f64::EPSILON);
        assert!((report.bitrate - 4_000.0).abs() < f64::EPSILON);
        assert!((report.skipped - 1.0).abs() < f64::EPSILON);
        assert!(report.lost.abs() < f64::EPSILON);
        assert_eq!(report.latency, Some((4 * MS, 4 * MS)));
        // The way to the host is what it was last known to be.
        assert_eq!(report.round_trip, Some(40 * MS));
    }

    #[test]
    fn another_stream_is_measured_anew_but_for_the_latency_of_all() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        meter.arrived(9_999);
        meter.round_trip(40 * MS);
        meter.presented(Some(stages(10, 0, 0, 0, 0)));
        meter.report_if_due(9, start + 1_000 * MS).unwrap();
        meter.lost(7);

        // A minute later, with a slot that has replaced nothing yet.
        let again = start + 60_000 * MS;
        meter.begin_anew(again);
        assert_eq!(meter.report_if_due(0, again + 999 * MS), None);
        let report = meter.report_if_due(1, again + 1_000 * MS).unwrap();

        assert!((report.skipped - 1.0).abs() < f64::EPSILON);
        assert!(report.lost.abs() < f64::EPSILON);
        assert_eq!(report.round_trip, None);
        assert_eq!(meter.latency(), Some(10 * MS));
    }

    #[test]
    fn the_latency_of_a_stream_is_the_average_over_all_of_its_windows() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        assert_eq!(meter.latency(), None);

        meter.presented(Some(stages(10, 0, 0, 0, 0)));
        meter.report_if_due(0, start + 1_000 * MS).unwrap();
        meter.presented(Some(stages(30, 0, 0, 0, 0)));
        meter.presented(None);

        assert_eq!(meter.latency(), Some(20 * MS));
    }

    #[test]
    fn a_window_in_which_nothing_moved_is_still() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        // The report of the window that closes `seconds` after the start.
        let report = |seconds: u32, replaced: u64| {
            let now = start + seconds * 1_000 * MS;
            meter.report_if_due(replaced, now).unwrap()
        };

        meter.round_trip(40 * MS);
        assert!(report(1, 0).is_still());

        meter.arrived(1);
        assert!(!report(2, 0).is_still(), "video arrived");
        meter.lost(1);
        assert!(!report(3, 0).is_still(), "a frame was lost");
        meter.presented(None);
        assert!(!report(4, 0).is_still(), "a frame was shown");
        assert!(!report(5, 1).is_still(), "a frame was replaced");
        meter.skipped(1);
        assert!(!report(6, 1).is_still(), "a frame was left out");

        assert!(report(7, 1).is_still());
    }

    #[test]
    fn a_report_fits_in_a_title_bar() {
        let report = Report {
            fps: 59.6,
            bitrate: 2_340_000.0,
            skipped: 0.0,
            lost: 0.0,
            stages: Some(stages(9, 138, 152, 6, 7)),
            latency: Some((312 * MS, 400 * MS)),
            round_trip: Some(276 * MS),
            sound: None,
        };

        assert_eq!(
            report.caption(&ENGLISH),
            "60 fps \u{b7} 2.3 Mbit/s \u{b7} 312 ms (host 9 + path 138 + queue 152 + decode 6 + show 7)"
        );
    }

    #[test]
    fn the_time_to_the_screen_is_of_the_frames_it_is_known_of() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        meter.presented(Some(to_the_screen(stages(1, 1, 1, 1, 1), 6, 0)));
        meter.presented(Some(to_the_screen(stages(1, 1, 1, 1, 1), 10, 16)));
        meter.presented(Some(stages(2, 2, 2, 2, 2)));

        let report = meter.report_if_due(0, start + 1_000 * MS).unwrap();

        let stages = report.stages.unwrap();
        assert_eq!(stages.screen, Some(8 * MS));
        assert_eq!(stages.desktop, Some(8 * MS));
        let latency = report.latency.unwrap();
        assert_eq!(latency.1, 31 * MS);
    }

    #[test]
    fn a_window_whose_system_says_nothing_of_the_screen_has_no_such_stage() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        meter.presented(Some(stages(1, 1, 1, 1, 1)));

        let report = meter.report_if_due(0, start + 1_000 * MS).unwrap();

        assert_eq!(report.stages.unwrap().screen, None);
    }

    #[test]
    fn a_report_says_the_time_to_the_screen_where_it_is_known() {
        let report = Report {
            fps: 59.6,
            bitrate: 2_340_000.0,
            skipped: 0.0,
            lost: 0.0,
            stages: Some(to_the_screen(stages(9, 138, 152, 6, 7), 5, 17)),
            latency: Some((334 * MS, 400 * MS)),
            round_trip: Some(276 * MS),
            sound: None,
        };

        assert_eq!(
            report.caption(&ENGLISH),
            "60 fps \u{b7} 2.3 Mbit/s \u{b7} 334 ms (host 9 + path 138 + queue 152 + decode 6 + show 7 + screen 5 + desktop 17)"
        );
    }

    #[test]
    fn a_report_says_how_old_the_sound_was_and_what_was_guessed_of_it() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        meter.heard(Some(40 * MS), 0);
        meter.heard(Some(50 * MS), 3);
        // Sound whose age is not known counts for what was guessed.
        meter.heard(None, 1);

        let report = meter.report_if_due(0, start + 2_000 * MS).unwrap();
        let next = meter.report_if_due(0, start + 3_000 * MS).unwrap();

        let expected = SoundReport {
            latency: 45 * MS,
            guessed: 2.0,
        };
        assert_eq!(report.sound, Some(expected));
        assert_eq!(next.sound, None);
    }

    #[test]
    fn a_picture_that_stands_still_with_sound_is_no_still_stream() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        meter.heard(Some(40 * MS), 0);

        let report = meter.report_if_due(0, start + 1_000 * MS).unwrap();

        assert!(!report.is_still());
        assert_eq!(
            report.caption(&ENGLISH),
            "0 fps \u{b7} 0.0 Mbit/s \u{b7} sound 40 ms"
        );
    }

    #[test]
    fn a_report_without_a_known_latency_says_the_rates_alone() {
        let report = Report {
            fps: 30.0,
            bitrate: 500_000.0,
            skipped: 0.0,
            lost: 0.0,
            stages: None,
            latency: None,
            round_trip: None,
            sound: None,
        };

        assert_eq!(report.caption(&ENGLISH), "30 fps \u{b7} 0.5 Mbit/s");
    }
}

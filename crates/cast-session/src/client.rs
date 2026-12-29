//! The receiving side: receive, decode, present.
//!
//! A client runs on three threads. The one that calls [`ClientPipeline::run`]
//! presents, because a window belongs to the thread that made it. Another
//! receives and decodes, and leaves each frame where the first one finds
//! it. Only the newest frame waits there: one that was not shown before the
//! next arrived is no longer worth showing.
//!
//! A third thread tells the host what the user does, once the host lets this
//! client control it.
//!
//! The first two measure what they see of the stream. Once a second the one
//! that presents says how the stream went: in the metrics, in a line of the
//! log and in the caption of the renderer.

mod awaiting;
mod backlog;
mod continuity;
mod journey;
mod notices;
mod pointer;
mod reception;
mod reorder;
mod report;
mod sound;
mod speed;
mod steering;
mod unsaid;
mod verdict;
mod voice;

use std::thread;
use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_core::going::{By, Going};
use cast_core::metrics;
use cast_frame::{Frame, PadSlot};
use cast_render::{Renderer, SurfaceState};
use cast_transport::{Connection, ReceiveLimits, Route};
use cast_words::{Language, Stream, Words};

use self::awaiting::Awaiting;
use self::journey::Journey;
pub use self::notices::explain;
use self::notices::{Greeted, Waiting};
use self::pointer::HeardPointer;
use self::reception::Reception;
use self::report::Meter;
pub use self::sound::ClientSound;
use self::steering::Steering;
use crate::latest::{Latest, Taken};
use crate::stop::RequestOnDrop;
use crate::{SessionError, StopSignal, measure, messaging};

/// How long the renderer goes unattended while no frame arrives. Short
/// enough for a window to answer its user without a delay that is felt.
const ATTEND_INTERVAL: Duration = Duration::from_millis(10);

/// The same for a client that controls its host: what the user does is only
/// seen when the renderer is attended to, and what it waits until then is
/// felt.
const STEER_INTERVAL: Duration = Duration::from_millis(2);

/// Presents the stream of one host.
pub struct ClientPipeline {
    connection: Connection,
    decoders: Vec<Box<dyn Decoder>>,
    renderer: Box<dyn Renderer>,
    sound: Option<ClientSound>,
    /// What the renderer says to its user.
    words: &'static Words,
    /// Whether the renderer says why there is no stream, until it is closed.
    explains: bool,
    tell: Box<Tell>,
}

/// Who is told, once a second, how the stream gets here and how long a picture
/// took of late from its capture to the screen, if that is known.
type Tell = dyn FnMut(Going, Option<Duration>);

/// What a finished [`ClientPipeline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientSummary {
    /// Number of frames handed to the renderer.
    pub frames_presented: u64,
    /// Number of frames that arrived but were not shown because a newer
    /// one was ready first: replaced by it before the renderer was free to
    /// show them, or left out by a client that fell behind its host, with
    /// the frames that depended on them.
    pub frames_skipped: u64,
    /// Number of frames the host sent that never arrived, arrived after a
    /// newer frame, or could not be decoded for want of an earlier one.
    pub frames_lost: u64,
    /// Time from the capture of a frame until it was shown, on average over
    /// the frames it is known of: until it reached the screen where the
    /// renderer says when that was, and until the renderer had taken it
    /// otherwise. Of none before the host has said what its clock reads.
    pub latency: Option<Duration>,
    /// Time the pipeline ran, from the handshake to the end of the stream.
    pub duration: Duration,
}

impl ClientPipeline {
    /// What the connection to a host should accept from it: the messages a
    /// host may send and nothing larger.
    pub const RECEIVE_LIMITS: ReceiveLimits = messaging::CLIENT_RECEIVES;

    /// Assembles a pipeline from the connection to the host and its stages.
    #[must_use]
    pub fn new(
        connection: Connection,
        decoders: Vec<Box<dyn Decoder>>,
        renderer: Box<dyn Renderer>,
    ) -> Self {
        Self {
            connection,
            decoders,
            renderer,
            sound: None,
            words: Language::English.words(),
            explains: true,
            tell: Box::new(|_, _| {}),
        }
    }

    /// Has the renderer speak the `language` of its user, and not English.
    #[must_use]
    pub fn speaking(mut self, language: Language) -> Self {
        self.words = language.words();
        self
    }

    /// Leaves it to the caller to say why there is no stream: the pipeline
    /// ends at once then, and the error says it.
    #[must_use]
    pub fn without_explaining(mut self) -> Self {
        self.explains = false;
        self
    }

    /// Has `tell` be told, about once a second while there is a stream, how it
    /// gets here and how long a picture took of late from its capture to the
    /// screen, if that is known. It must not take long: the frames wait.
    #[must_use]
    pub fn telling(mut self, tell: impl FnMut(Going, Option<Duration>) + 'static) -> Self {
        self.tell = Box::new(tell);
        self
    }

    /// Plays the sound of the stream through `sound`. A client without it
    /// shows the pictures alone.
    #[must_use]
    pub fn with_sound(mut self, sound: ClientSound) -> Self {
        self.sound = Some(sound);
        self
    }

    /// Presents frames until the host closes the connection, the user
    /// closes what the renderer shows them on, or `stop` is requested.
    ///
    /// The renderer is used on the calling thread and no other, so a
    /// pipeline that shows a window runs on the thread the window belongs
    /// to. So is the player of the sound. The sound is played as soon as the
    /// network allows, whatever the frames do; if it cannot be played, the
    /// stream is shown without it.
    ///
    /// When the stream ends on this side, the connection is closed in an
    /// orderly way, so the host learns that the client left instead of
    /// waiting for a lost one. The renderer is dropped before that, so a
    /// window that was closed is gone at once.
    ///
    /// A client that the host refuses, or that shares no version or codec
    /// with it, says why on the renderer. If its user can see that, the
    /// pipeline goes on, without a connection, until they close it or `stop`
    /// is requested, unless it is [not to](Self::without_explaining).
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the handshake is rejected, as soon as
    /// any stage fails, or when the connection is lost instead of closed.
    pub fn run(self, stop: &StopSignal) -> Result<ClientSummary, SessionError> {
        let started = Instant::now();
        let Self {
            connection,
            decoders,
            renderer,
            sound,
            words,
            explains,
            mut tell,
        } = self;
        let (playing, hearing) = sound.and_then(sound::start).unzip();
        let route = connection.route.clone();
        let reception = Reception::new(connection, decoders, hearing);
        let frames = Latest::new();
        let meter = Meter::starting_at(started);
        // Raised by the thread that presents when the other one has to end:
        // on a request from outside, a closed window or a failure.
        let leave = StopSignal::new();
        let steering = Steering::default();
        let greeted = Greeted::default();
        let pointer = HeardPointer::default();

        let (presented, renderer, received) = thread::scope(|threads| {
            let receiving = thread::Builder::new()
                .name("cast-receive".to_owned())
                .spawn_scoped(threads, || {
                    let _finished = Finished(&frames);
                    reception.run(&frames, &meter, &steering, &pointer, &greeted, &leave)
                })
                .map_err(SessionError::Thread)?;

            // However this thread stops presenting, the other one must not
            // be left running: the scope waits for it.
            let (presented, renderer) = {
                let _left = RequestOnDrop(&leave);
                // For as long as the stream is shown.
                let _playing = playing;
                let mut renderer = renderer;
                let stream = Shown {
                    frames: &frames,
                    meter: &meter,
                    steering: &steering,
                    pointer: &pointer,
                    greeted: &greeted,
                    route: &route,
                };
                let presented = present(renderer.as_mut(), stream, words, &mut tell, stop, &leave);
                // Kept only if it was the stream that ended.
                let is_over = presented.is_err() || leave.is_requested();
                (presented, (!is_over).then_some(renderer))
            };
            let received = match receiving.join() {
                Ok(received) => received,
                Err(panic) => std::panic::resume_unwind(panic),
            };
            Ok::<_, SessionError>((presented, renderer, received))
        })?;
        // A renderer that failed is why the stream ended, whatever the
        // other thread then had to say.
        let frames_presented = presented?;
        if let (Some(mut renderer), Err(error)) = (renderer.filter(|_| explains), &received)
            && let Err(failed) = notices::show_until_closed(renderer.as_mut(), error, words, stop)
        {
            // Why there is no stream matters more, and is in the log.
            let failed = cast_core::app::chain(&failed);
            tracing::warn!(error = failed, "the window could not say why");
        }
        let tally = received?;

        let summary = ClientSummary {
            frames_presented,
            frames_skipped: frames.replaced().saturating_add(tally.skipped),
            frames_lost: tally.lost,
            latency: meter.latency(),
            duration: started.elapsed(),
        };
        tracing::info!(
            frames_presented = summary.frames_presented,
            frames_skipped = summary.frames_skipped,
            frames_lost = summary.frames_lost,
            latency_ms = summary.latency.map(measure::millis),
            "client stream finished"
        );
        metrics::count("client.frames_presented", summary.frames_presented);
        metrics::count("client.frames_skipped", summary.frames_skipped);
        metrics::count("client.frames_lost", summary.frames_lost);
        metrics::duration("client.stream_duration", summary.duration);
        Ok(summary)
    }
}

impl std::fmt::Debug for ClientPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientPipeline").finish_non_exhaustive()
    }
}

/// A picture that is ready to be shown.
struct Ready {
    frame: Frame,
    /// How its frame got here, if the decoder said which frame it is of.
    journey: Option<Journey>,
}

/// What the thread that presents shares with those that receive the stream
/// and answer the host.
#[derive(Clone, Copy)]
struct Shown<'a> {
    frames: &'a Latest<Ready>,
    meter: &'a Meter,
    steering: &'a Steering,
    pointer: &'a HeardPointer,
    greeted: &'a Greeted,
    /// How the stream gets here.
    route: &'a Route,
}

/// Presents every frame taken from the slot of `stream` and returns how many there
/// were. What it says to the user is in `words`, and what it reports goes to
/// `tell` too. It ends when no more frames will come, when the user closes what
/// the renderer shows them on, or when `stop` is requested.
///
/// A renderer that says when to hand over the next frame is handed the
/// newest one then, and none before: frames that arrive meanwhile replace
/// one another in the slot instead of waiting behind one another in the
/// renderer. Others are handed each frame as soon as it is ready.
///
/// Between frames it attends to the renderer, passes on what the user does,
/// what became of the pointer of the host and how the gamepads of the user are
/// to rumble, and once a second reports what was measured. While the first
/// frame is a long time coming, it says so on the renderer. A frame is measured
/// once the renderer says when it reached the screen, or that it does not know.
fn present(
    renderer: &mut dyn Renderer,
    stream: Shown<'_>,
    words: &'static Words,
    tell: &mut Tell,
    stop: &StopSignal,
    leave: &StopSignal,
) -> Result<u64, SessionError> {
    let Shown {
        frames,
        meter,
        steering,
        pointer,
        greeted,
        route,
    } = stream;
    let measured = |stages| meter.presented(stages);
    let mut presented = 0;
    let mut awaiting = Awaiting::default();
    let mut steers = false;
    let mut waiting = Waiting::saying(words);
    loop {
        awaiting.learn(renderer.on_screen(), measured);
        let closed = renderer.attend()? == SurfaceState::Closed;
        if closed || stop.is_requested() {
            // Told now, so that the connection starts to close while this
            // thread lets go of the renderer.
            leave.request();
            break;
        }
        if steers != steering.is_allowed() {
            steers = !steers;
            renderer.controls_host(steers);
        }
        while let Some(news) = pointer.next() {
            renderer.host_pointer(news);
        }
        if presented == 0 {
            waiting.tell_if_long(renderer, greeted, Instant::now())?;
        }
        while let Some(input) = renderer.input() {
            steering.did(input);
        }
        for slot in PadSlot::ALL {
            if let Some(rumble) = steering.rumbles.take(slot) {
                renderer.rumble(slot, rumble);
            }
        }
        let interval = if steers {
            STEER_INTERVAL
        } else {
            ATTEND_INTERVAL
        };
        if let Some(report) = meter.report_if_due(frames.replaced(), Instant::now()) {
            // A stream that stands still says so to whoever looks at it,
            // and leaves the log alone.
            if !report.is_still() {
                report.publish();
            }
            let mut caption = report.caption(&words.stream);
            let going = route.now();
            if let Some(way) = named(going, &words.stream) {
                caption = format!("{caption} \u{b7} {way}");
            }
            renderer.caption(&caption)?;
            tell(going, report.latency.map(|(average, _)| average));
        }

        let taken = match renderer.next_handover(Instant::now()) {
            Some(handover) => {
                let wait = handover.saturating_duration_since(Instant::now());
                if wait > interval {
                    // The renderer is attended to meanwhile, and asked
                    // again: the moment may move.
                    thread::sleep(interval);
                    continue;
                }
                // Asked again now, it would name the moment after this
                // one: this one is kept to.
                thread::sleep(wait);
                frames.take(Duration::ZERO)
            }
            None => frames.take(interval),
        };
        match taken {
            Taken::Value(ready) => {
                renderer.present(&ready.frame)?;
                presented += 1;
                awaiting.presented(presented, Instant::now(), ready.journey, measured);
                awaiting.learn(renderer.on_screen(), measured);
            }
            Taken::Nothing => {}
            Taken::Finished => {
                awaiting.learn(renderer.on_screen(), measured);
                break;
            }
        }
    }
    awaiting.finish(measured);
    Ok(presented)
}

/// What the user is told of how the stream gets here, if it is not simply by
/// the address: that they pay for a server which carries it, that it found a
/// shorter way, or what keeps it from one.
fn named(going: Going, words: &Stream) -> Option<&'static str> {
    match going.by {
        By::Server => Some(words.relayed),
        By::DirectPath => Some(words.direct_path),
        By::Address => going.misses_a_path().then_some(words.no_path),
    }
}

/// Says that no more frames will come when the thread that leaves them
/// ends, however it ends: the one that takes them must not wait for it.
struct Finished<'a>(&'a Latest<Ready>);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{PixelFormat, Size};
    use cast_render::RenderError;

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_user_is_told_of_the_server_of_a_path_and_of_what_keeps_the_stream_from_one() {
        let words = &Language::English.words().stream;
        let going = |by, is_path_declined| Going {
            by,
            round_trip: 150 * MS,
            is_path_declined,
        };

        assert_eq!(named(going(By::Address, false), words), None);
        for (going, said) in [
            (going(By::Address, true), words.no_path),
            (going(By::DirectPath, false), words.direct_path),
            (going(By::Server, false), words.relayed),
        ] {
            assert_eq!(named(going, words), Some(said));
        }
    }

    /// A renderer whose display refreshes when the test says, and which
    /// keeps the timestamp of each frame presented and when it was.
    struct Refreshing {
        /// When to hand it a frame, earliest first.
        handovers: Vec<Instant>,
        /// How long after it is due a moment is still named: a thread that
        /// wakes late is not sent to the next one, as it would be by a
        /// display.
        named_for: Duration,
        presented: Vec<(Duration, Instant)>,
    }

    impl Refreshing {
        fn handing_over_at(handovers: Vec<Instant>, named_for: Duration) -> Self {
            Self {
                handovers,
                named_for,
                presented: Vec::new(),
            }
        }
    }

    impl Renderer for Refreshing {
        fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
            self.presented.push((frame.pts(), Instant::now()));
            Ok(())
        }

        fn attend(&mut self) -> Result<SurfaceState, RenderError> {
            Ok(SurfaceState::Open)
        }

        fn next_handover(&mut self, now: Instant) -> Option<Instant> {
            if !self.presented.is_empty() {
                // Its test is over.
                return None;
            }
            self.handovers
                .iter()
                .copied()
                .find(|&handover| handover + self.named_for >= now)
        }
    }

    /// A picture stamped `millis`.
    fn ready(millis: u64) -> Ready {
        let pts = Duration::from_millis(millis);
        Ready {
            frame: Frame::from_packed(Size::new(1, 1), PixelFormat::Bgrx8, vec![0; 4], pts)
                .unwrap(),
            journey: None,
        }
    }

    /// Presents what `frames` holds until no more will come.
    fn run(renderer: &mut Refreshing, frames: &Latest<Ready>) -> u64 {
        let meter = Meter::starting_at(Instant::now());
        let (stop, leave) = (StopSignal::new(), StopSignal::new());
        let stream = Shown {
            frames,
            meter: &meter,
            steering: &Steering::default(),
            pointer: &HeardPointer::default(),
            greeted: &Greeted::default(),
            route: &Route::default(),
        };
        present(
            renderer,
            stream,
            Language::English.words(),
            &mut |_, _| {},
            &stop,
            &leave,
        )
        .unwrap()
    }

    #[test]
    fn the_newest_frame_is_handed_over_when_the_renderer_asks_for_it_and_not_before() {
        let handover = Instant::now() + 50 * MS;
        // Named until then, as no display would. A thread that asked again
        // after waiting for the first moment would be sent to this one.
        let named_for = Duration::from_millis(500);
        let after = handover + 2 * named_for;
        let mut renderer = Refreshing::handing_over_at(vec![handover, after], named_for);
        let frames = Latest::new();
        for frame in 0..3 {
            frames.put(ready(frame));
        }
        frames.finish();

        let presented = run(&mut renderer, &frames);

        assert_eq!(presented, 1);
        let (pts, at) = renderer.presented[0];
        assert_eq!(pts, 2 * MS);
        assert!(at >= handover, "presented {:?} early", handover - at);
        assert!(at < after, "presented at the handover after");
        assert_eq!(frames.replaced(), 2);
    }

    #[test]
    fn a_frame_ready_after_a_handover_waits_for_the_next_one() {
        let start = Instant::now();
        let handovers = vec![start + 50 * MS, start + 800 * MS];
        let mut renderer = Refreshing::handing_over_at(handovers, Duration::ZERO);
        let frames = Latest::new();

        thread::scope(|threads| {
            threads.spawn(|| {
                thread::sleep(400 * MS);
                frames.put(ready(7));
                frames.finish();
            });
            run(&mut renderer, &frames);
        });

        let (pts, at) = renderer.presented[0];
        assert_eq!(pts, 7 * MS);
        assert!(at >= start + 800 * MS, "presented at {:?}", at - start);
    }
}

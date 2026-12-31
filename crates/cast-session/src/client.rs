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
//! When the connection is lost the two that receive and answer end with it.
//! The one that presents stays with the window, and gets another connection to
//! the host if it was told how (ADR 0076).
//!
//! The first two measure what they see of the stream. Once a second the one
//! that presents says how the stream went: in the metrics, in a line of the
//! log and in the caption of the renderer.

mod awaiting;
mod backlog;
mod comeback;
mod continuity;
mod journey;
mod notices;
mod patience;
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

use std::hash::{BuildHasher, Hasher, RandomState};
use std::thread;
use std::time::{Duration, Instant};

use cast_audio::Player;
use cast_codec::Decoder;
use cast_core::going::{By, Going};
use cast_core::metrics;
use cast_core::trouble::Trouble;
use cast_frame::{Codec, Frame, PadSlot};
use cast_proto::{Refusal, Window};
use cast_render::{Renderer, SurfaceState};
use cast_transport::{Connection, ReceiveLimits, Route};
use cast_words::{Language, Stream, Words};

use self::awaiting::Awaiting;
use self::comeback::{Back, Comeback};
use self::journey::Journey;
pub use self::notices::explain;
use self::notices::{Greeted, Waiting};
use self::pointer::HeardPointer;
use self::reception::{Reception, Tally};
use self::report::Meter;
pub use self::sound::ClientSound;
use self::sound::Hearing;
use self::steering::Steering;
use crate::latest::{Latest, Taken};
use crate::stop::RequestOnDrop;
use crate::{NoConnection, SessionError, StopSignal, measure, messaging};

/// How long the renderer goes unattended while no frame arrives. Short
/// enough for a window to answer its user without a delay that is felt.
const ATTEND_INTERVAL: Duration = Duration::from_millis(10);

/// The same for a client that controls its host: what the user does is only
/// seen when the renderer is attended to, and what it waits until then is
/// felt.
const STEER_INTERVAL: Duration = Duration::from_millis(2);

/// How long a client whose user has left takes to tell its host so. One that
/// answers does it within a round trip, and the window is gone by then. One
/// that does not is hung up on.
const PARTING: Duration = Duration::from_secs(1);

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
    /// How to get back to the host, if this client may.
    comeback: Option<Comeback>,
}

/// Who is told, once a second, how the stream gets here, and how long a picture
/// took of late from its capture to the screen, if that is known. While the
/// connection is lost there is nothing to say of either.
type Tell = dyn FnMut(Option<Going>, Option<Duration>);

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
            comeback: None,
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
    /// screen, if that is known; and that there is none, with nothing of either,
    /// while the connection is lost. It must not take long: the frames wait.
    #[must_use]
    pub fn telling(mut self, tell: impl FnMut(Option<Going>, Option<Duration>) + 'static) -> Self {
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

    /// Has the pipeline connect to the host again by `way`, and go on with its
    /// stream, when the connection is lost. Without it that is the end.
    ///
    /// `way` is called on a thread of its own, once for each attempt, and may
    /// take as long as it likes. It is to lead to the same host and prove the
    /// same identity as the connection before: that is how the host knows the
    /// client, which it looks up anew each time.
    ///
    /// The client tries again and again for up to five minutes, and says so on
    /// the renderer. It does not after a refusal, which is how a host parts
    /// with a client that it was told to forget, nor after its host or its
    /// user has ended the stream.
    #[must_use]
    pub fn coming_back_by(
        mut self,
        way: impl Fn() -> Result<Connection, NoConnection> + Send + Sync + 'static,
    ) -> Self {
        self.comeback = Some(Comeback::by(way));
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
    /// is requested, unless it is [not to](Self::without_explaining). So does
    /// one that did not get [back](Self::coming_back_by) to its host.
    ///
    /// One that can get back also goes on when no decoder takes the codec of
    /// the stream, if it has one of another video codec that the host sends: it
    /// leaves, and greets its host again without the first.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the handshake is rejected, as soon as
    /// any stage fails, or when the connection is lost instead of closed and
    /// is not made again.
    pub fn run(self, stop: &StopSignal) -> Result<ClientSummary, SessionError> {
        let started = Instant::now();
        let Self {
            connection,
            decoders,
            renderer,
            sound,
            words,
            explains,
            tell,
            mut comeback,
        } = self;
        let (player, hearing) = sound.and_then(sound::start).unzip();
        let mut client = Client {
            decoders,
            hearing,
            meter: Meter::starting_at(started),
            words,
            presented: 0,
            replaced: 0,
            tally: Tally::default(),
            tell,
            // Keyed by lot, and that is all it is for.
            number: RandomState::new().build_hasher().finish(),
            opened: started,
        };
        let mut seat = Seat { renderer, player };
        let mut next = connection;
        let ended = loop {
            let greeted = Greeted::default();
            let (left, ended) = client.watch(next, seat, &greeted, stop)?;
            let Some(back) = left else {
                // The user has left. How the connection took it is no failure
                // of theirs.
                if let Err(error) = ended {
                    let error = cast_core::app::chain(&error);
                    tracing::debug!(error, "the host did not hear that this client left");
                }
                break Ok(());
            };
            // Or the host has closed.
            let Err(error) = ended else { break Ok(()) };
            seat = back;
            let renderer = seat.renderer.as_mut();
            let gone = match client.go_back(error, &greeted, comeback.as_mut(), renderer, stop)? {
                Back::Connected(connection) => {
                    next = connection;
                    continue;
                }
                Back::NotWanted => break Ok(()),
                Back::Gone(why) => why,
            };
            // Who was told to wait for the stream is told why it does not come.
            if explains && (comeback.is_some() || notices::is_for_the_user(&gone)) {
                // Nothing more is to be heard.
                drop(seat.player);
                let renderer = seat.renderer.as_mut();
                if let Err(failed) = notices::explain(renderer, (&gone).into(), words, stop) {
                    // Why there is no stream matters more, and is in the log.
                    let failed = cast_core::app::chain(&failed);
                    tracing::warn!(error = failed, "the window could not say why");
                }
            }
            break Err(gone);
        };
        ended?;
        Ok(client.summary())
    }
}

impl std::fmt::Debug for ClientPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientPipeline").finish_non_exhaustive()
    }
}

/// What the user sees and hears a stream on.
struct Seat {
    renderer: Box<dyn Renderer>,
    /// Plays what arrives for as long as it is kept.
    player: Option<Box<dyn Player>>,
}

/// A client from its first connection to its last.
struct Client {
    decoders: Vec<Box<dyn Decoder>>,
    /// Where the sound of the stream is put, if it is played.
    hearing: Option<Hearing>,
    meter: Meter,
    words: &'static Words,
    /// Frames handed to the renderer, which counts them too.
    presented: u64,
    /// Frames that a newer one replaced before they were.
    replaced: u64,
    tally: Tally,
    tell: Box<Tell>,
    /// What its host knows the window by, among those of this machine.
    number: u64,
    opened: Instant,
}

impl Client {
    /// Shows the stream that comes by `connection` to the user at `seat`,
    /// until it ends. Returns how it did, and the seat if it was the stream
    /// that ended and not the user who left. Who left does not wait for a host
    /// that does not answer. When the host greeted this client
    /// is noted in `greeted`.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when there is nothing left to show a stream
    /// on: that is why it ended, whatever the host then had to say.
    fn watch(
        &mut self,
        connection: Connection,
        seat: Seat,
        greeted: &Greeted,
        stop: &StopSignal,
    ) -> Result<(Option<Seat>, Result<(), SessionError>), SessionError> {
        let Self {
            decoders,
            hearing,
            meter,
            words,
            presented,
            replaced,
            tally,
            tell,
            number,
            opened,
        } = self;
        meter.begin_anew(Instant::now());
        if let Some(hearing) = hearing {
            hearing.begin_anew();
        }
        let route = connection.route.clone();
        let hang_up = connection.sender.hang_up();
        let reception = Reception {
            connection,
            decoders,
            hearing: hearing.as_mut(),
            window: Window {
                number: *number,
                age: opened.elapsed(),
            },
        };
        let frames = Latest::new();
        // Raised by the thread that presents when the other one has to end:
        // on a request from outside, a closed window or a failure.
        let leave = StopSignal::new();
        let steering = Steering::default();
        let pointer = HeardPointer::default();

        let stream = Shown {
            frames: &frames,
            meter,
            steering: &steering,
            pointer: &pointer,
            greeted,
            route: &route,
        };
        let watched = thread::scope(|threads| {
            let receiving = thread::Builder::new()
                .name("cast-receive".to_owned())
                .spawn_scoped(threads, || {
                    let _finished = Finished(&frames);
                    reception.run(stream, tally, &leave)
                })
                .map_err(SessionError::Thread)?;

            // However this thread stops presenting, the other one must not
            // be left running: the scope waits for it.
            let (shown, seat) = {
                let _left = RequestOnDrop(&leave);
                let mut seat = seat;
                let renderer = seat.renderer.as_mut();
                let shown = present(renderer, stream, presented, words, tell, stop, &leave);
                // Kept only if it was the stream that ended.
                let is_over = shown.is_err() || leave.is_requested();
                (shown, (!is_over).then_some(seat))
            };
            if seat.is_none() {
                let gone_by = Instant::now() + PARTING;
                while !receiving.is_finished() && Instant::now() < gone_by {
                    thread::sleep(STEER_INTERVAL);
                }
                // Does nothing if they have parted.
                hang_up.hang_up();
            }
            let received = match receiving.join() {
                Ok(received) => received,
                Err(panic) => std::panic::resume_unwind(panic),
            };
            shown.map(|()| (seat, received))
        });
        *replaced += frames.replaced();
        watched
    }

    /// Has `comeback` connect this client to its host again, whose stream
    /// ended with `error`, if that is a reason to: the connection was lost, or
    /// no decoder took the codec of the stream and this client has another one.
    /// The host `greeted` it for that stream, if it did.
    fn go_back(
        &mut self,
        error: SessionError,
        greeted: &Greeted,
        comeback: Option<&mut Comeback>,
        renderer: &mut dyn Renderer,
        stop: &StopSignal,
    ) -> Result<Back, SessionError> {
        let Some(comeback) = comeback else {
            return Ok(Back::Gone(error));
        };
        let is_lost = comeback.is_for(&error, greeted.since());
        if !is_lost && !self.does_without(&error, greeted) {
            return Ok(Back::Gone(error));
        }
        let why = match error {
            SessionError::Refused(Refusal::RightsChanged) => {
                (self.words.trouble)(Trouble::RightsChanged)
            }
            _ => self.words.stream.again,
        };
        // There is nothing to control until the next stream says so.
        renderer.controls_host(false);
        if is_lost {
            let error = cast_core::app::chain(&error);
            tracing::warn!(error, "the stream was lost: the host is connected to again");
            self.say_there_is_none(renderer, why)?;
        }
        let failed = |renderer: &mut dyn Renderer| {
            let again = self.words.stream.again;
            self.say_there_is_none(renderer, again)
        };
        comeback.connect(error, greeted.since(), renderer, stop, failed)
    }

    /// Tells the user `why` there is no stream for now, and that there is none
    /// to whoever is told how it goes.
    fn say_there_is_none(
        &mut self,
        renderer: &mut dyn Renderer,
        why: &str,
    ) -> Result<(), SessionError> {
        renderer.notice(why)?;
        (self.tell)(None, None);
        Ok(())
    }

    /// Whether this client does without the codec of the stream that ended
    /// with `error`, since it decodes another one that its host sends: it goes
    /// back without the first. No decoder takes what a host streams in it, for its
    /// size or because the card gave up.
    fn does_without(&mut self, error: &SessionError, greeted: &Greeted) -> bool {
        let (SessionError::Codec(_), Some((failed, sends))) = (error, greeted.codecs()) else {
            return false;
        };
        // No network this is for carries uncompressed pixels.
        let is_left = |codec| codec != failed && codec != Codec::Raw && sends.contains(&codec);
        if !self.decoders.iter().any(|each| is_left(each.codec())) {
            return false;
        }
        self.decoders.retain(|each| each.codec() != failed);
        let error = cast_core::app::chain(error);
        tracing::warn!(
            error,
            codec = ?failed,
            "the stream cannot be decoded: the host is asked for another codec"
        );
        true
    }

    /// Sums up what this client showed since it was opened, and says so.
    fn summary(&self) -> ClientSummary {
        let summary = ClientSummary {
            frames_presented: self.presented,
            frames_skipped: self.replaced.saturating_add(self.tally.skipped),
            frames_lost: self.tally.lost,
            latency: self.meter.latency(),
            duration: self.opened.elapsed(),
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
        summary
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

/// Presents every frame taken from the slot of `stream`, and adds how many
/// there were to those `presented` before. What it says to the user is in
/// `words`, and what it reports goes to `tell` too. It ends when no more frames
/// will come, when the user closes what
/// the renderer shows them on, or when `stop` is requested.
///
/// A renderer that says when to hand over the next frame is handed the
/// newest one then, and none before: frames that arrive meanwhile replace
/// one another in the slot instead of waiting behind one another in the
/// renderer. Others are handed each frame as soon as it is ready.
///
/// Between frames it attends to the renderer, passes on what the user does,
/// how often their display refreshes, what became of the pointer of the host and how the gamepads of the user are
/// to rumble, and once a second reports what was measured. While the first
/// frame is a long time coming, it says so on the renderer. A frame is measured
/// once the renderer says when it reached the screen, or that it does not know.
fn present(
    renderer: &mut dyn Renderer,
    stream: Shown<'_>,
    presented: &mut u64,
    words: &'static Words,
    tell: &mut Tell,
    stop: &StopSignal,
    leave: &StopSignal,
) -> Result<(), SessionError> {
    let Shown {
        frames,
        meter,
        steering,
        pointer,
        greeted,
        route,
    } = stream;
    let measured = |stages| meter.presented(stages);
    let before = *presented;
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
        if *presented == before {
            waiting.tell_if_long(renderer, greeted, Instant::now())?;
        }
        steering.sees(renderer.refresh_rate());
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
            tell(Some(going), report.latency.map(|(average, _)| average));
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
                *presented += 1;
                awaiting.presented(*presented, Instant::now(), ready.journey, measured);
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
    Ok(())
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
        let mut presented = 0;
        let words = Language::English.words();
        let tell = &mut |_, _| {};
        present(renderer, stream, &mut presented, words, tell, &stop, &leave).unwrap();
        presented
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

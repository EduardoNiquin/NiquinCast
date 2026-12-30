//! The sending side: capture, encode, send.
//!
//! A host stamps what it sends with readings of its stream clock, which
//! counts from the epoch of its capture source, and tells a client that
//! asks what that clock reads. Once a second it says how the stream went:
//! in the metrics and in a line of the log.
//!
//! A host runs on three threads. The one that calls [`HostPipeline::run`]
//! streams, and serves what the client asks for between two frames. The
//! other listens to the client all the time, and does what the user of a
//! client that may control the host does: at once, whatever the first is
//! doing. The third sends the sound, if the stream has any, which waits for
//! neither.

mod asked;
mod clock;
mod control;
mod hearing;
mod hold;
mod pace;
mod pads;
mod pointer;
mod rate;
mod recovery;
mod report;
mod rumbling;
mod setback;
mod shown;
mod sound;
mod still;

use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_capture::{Captured, Capturer};
use cast_codec::Encoder;
use cast_core::metrics;
use cast_frame::{Codec, EncodedFrame, Frame, PadSlot};
use cast_input::{Gamepads, Injector};
use cast_proto::{Message, VideoPacket};
use cast_transport::{Connection, MessageSender, ReceiveLimits, TransportError};

use self::clock::HostClock;
use self::control::Control;
use self::hearing::{Heard, Said};
use self::pace::Pace;
use self::pads::Pads;
use self::pointer::ToldPointer;
use self::rate::RateControl;
use self::recovery::{Recovered, Recovery};
use self::report::{Stages, WaitsFor, Window};
use self::rumbling::Rumbling;
use self::setback::Setback;
pub(crate) use self::setback::{PATIENCE as CARD_PATIENCE, PAUSE as CARD_PAUSE};
use self::shown::Shown;
pub use self::sound::HostSound;
use self::still::{Sent, StillPicture};
use crate::clock::StreamClock;
use crate::handshake::{self, Greeting, Outcome};
use crate::messaging::VERDICT_PATIENCE;
use crate::rumbles::Rumbles;
use crate::{SessionError, StopSignal, farewell, messaging};

/// How long the host sends nothing to a congested connection before it
/// sends a frame anyway.
///
/// A connection that stays congested may belong to a client that stopped
/// taking data. Only a send finds that out: the transport gives up on a
/// peer that takes nothing, and a frame that is held back asks nothing of
/// it.
const SKIPPING_PATIENCE: Duration = Duration::from_secs(2);

/// How long the host waits before it looks again at a connection that was
/// congested when a frame was ready to go.
const RETRY_INTERVAL: Duration = Duration::from_millis(5);

/// The least time between two keyframes of a stream.
///
/// A keyframe costs many times what another frame does. A client that asks
/// more often than this is given fewer than it asks for.
const KEYFRAME_SPACING: Duration = Duration::from_millis(250);

/// Streams a capture source to one client.
pub struct HostPipeline {
    stages: HostStages,
    connection: Connection,
}

/// What a host streams to one client, and through what.
pub struct HostStages {
    /// The source of the stream.
    pub capturer: Box<dyn Capturer>,
    /// The encoders the stream may use, most wanted first: the first whose
    /// codec the client can show is the one.
    pub encoders: Vec<Box<dyn Encoder>>,
    /// What the client controls this machine through, if it may.
    pub injector: Option<Box<dyn Injector>>,
    /// What such a client plugs its gamepads into, if this machine takes any.
    pub gamepads: Option<Box<dyn Gamepads>>,
    /// The sound of the stream, if it has any.
    pub sound: Option<HostSound>,
}

/// What a finished [`HostPipeline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSummary {
    /// Number of frames sent to the client, those sent again included.
    pub frames_sent: u64,
    /// How many of those were a picture sent again because the screen
    /// stood still.
    pub frames_repeated: u64,
    /// Number of captured frames left out because the connection was
    /// falling behind.
    pub frames_skipped: u64,
    /// How many of the frames sent depended on none of the frames the
    /// client said it lacked, and let it go on without a keyframe.
    pub frames_recovering: u64,
    /// Time the pipeline ran, from the handshake to the close.
    pub duration: Duration,
}

impl HostPipeline {
    /// What the connection to a client should accept from it: the messages
    /// a client may send and nothing larger. A connection made with other
    /// limits lets a client make the host hold more than it has to.
    pub const RECEIVE_LIMITS: ReceiveLimits = messaging::HOST_RECEIVES;

    /// Assembles a pipeline from its stages and the connection to the client.
    ///
    /// `encoders` are the ones this host has, most wanted first. The stream
    /// uses the first whose codec the client can show.
    #[must_use]
    pub fn new(
        capturer: Box<dyn Capturer>,
        encoders: Vec<Box<dyn Encoder>>,
        connection: Connection,
    ) -> Self {
        let stages = HostStages {
            capturer,
            encoders,
            injector: None,
            gamepads: None,
            sound: None,
        };
        Self { stages, connection }
    }

    /// Lets the client control this machine through `injector`: its user
    /// moves the pointer over what they are shown of the desktop, clicks,
    /// scrolls and types. What they hold down when the stream ends is let
    /// go of.
    ///
    /// Only for a client that is known to be one that may
    /// ([ADR 0012](https://github.com/EduardoNiquin/NiquinCast/blob/main/docs/adr/0012-first-audit.md)).
    /// It does not control a source that shows no part of the desktop.
    #[must_use]
    pub fn controlled_through(mut self, injector: Box<dyn Injector>) -> Self {
        self.stages.injector = Some(injector);
        self
    }

    /// Streams `sound` beside the pictures.
    #[must_use]
    pub fn with_sound(mut self, sound: HostSound) -> Self {
        self.stages.sound = Some(sound);
        self
    }

    /// Lets a client that controls this machine plug its gamepads into it
    /// too, through `gamepads`. What games have them do is felt in the hands
    /// of its user. They are gone once the control ends.
    #[must_use]
    pub fn with_gamepads(mut self, gamepads: Box<dyn Gamepads>) -> Self {
        self.stages.gamepads = Some(gamepads);
        self
    }

    /// Streams on the calling thread until the capture source ends, `stop`
    /// is requested or the client leaves. Unless the client has already
    /// ended the connection, closes it in an orderly way.
    ///
    /// An encoder that keeps to a bitrate is asked for what the connection
    /// carries, up to what it was made for, so that a slower connection
    /// gets smaller frames; and it is told how many frames a second it is
    /// really given. Below a floor on quality the frames get no smaller. A
    /// frame captured while the connection is falling behind is held back
    /// all the same, and left out when a newer one comes before there is
    /// room: the client is better served by the newest frame arriving on
    /// time than by every frame arriving late.
    ///
    /// Once the screen stops changing, the last picture is sent again
    /// while the encoder can make it finer, and once more after that, for
    /// a decoder that is a frame late to show it. A client that asks for a
    /// keyframe meanwhile is sent the picture as one.
    ///
    /// A client that lacks frames from one on is sent next a frame that
    /// depends on none of them, where the encoder can leave them out of
    /// what it refers to, and a keyframe otherwise.
    ///
    /// A client that says its decoder decodes fewer frames a second than it
    /// is sent is sent no more than that: a frame that is not due yet is
    /// held back and left out as one is for a connection that falls behind,
    /// and the encoder is told the frames a second it is then given.
    ///
    /// An encoder that fails once it has worked is given a frame again a
    /// moment later, for a few seconds, and goes on with a keyframe: what
    /// failed may have been the driver of its card, which starts anew.
    ///
    /// A connection that had to go on by another path, and may have lost
    /// what was sent last, is given a keyframe next.
    ///
    /// Sound leaves as soon as it was captured, whatever becomes of the
    /// frames. When it cannot be captured or encoded any more, the stream
    /// goes on without it.
    ///
    /// A requested stop, and a client that left, take effect before the next
    /// frame is sent, and soon after they happen even if the source has no
    /// frame to give. The control ends with a requested stop at once. What
    /// was handed to the connection by then is waited for, for as long as the
    /// client goes on taking some of it: [`serve`](crate::serve) is what
    /// puts an end to that.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] as soon as the handshake is rejected, when
    /// the client can show none of this host's codecs, or when any stage
    /// fails. A client that vanishes surfaces as a transport error, and
    /// one that says anything after its greeting but a request for a
    /// keyframe, a report of missing frames, a ping, a decode rate or, if it
    /// may control this machine, what its user did as an unexpected message.
    /// A desktop that takes no more input ends the control and not the
    /// stream.
    /// The client then sees the connection as lost, unless it is one it was
    /// told the reason of: another version of the protocol, no codec in
    /// common, or a source that failed. A client that takes no data for long
    /// surfaces as a transport error too.
    pub fn run(self, stop: &StopSignal) -> Result<HostSummary, SessionError> {
        let started = Instant::now();
        let Self {
            stages,
            mut connection,
        } = self;
        let ended = greet_and_stream(stages, &mut connection, stop);
        let (ending, tally) = match ended {
            Ok(ended) => ended,
            Err(error) => {
                farewell::after(&error, connection, stop);
                return Err(error);
            }
        };
        Ok(summary(ending, &tally, started))
    }
}

/// Greets the client at the other end of `connection`, and streams to it
/// what `stages` give.
fn greet_and_stream(
    stages: HostStages,
    connection: &mut Connection,
    stop: &StopSignal,
) -> Result<(Ending, Tally), SessionError> {
    let offered: Vec<Codec> = stages.encoders.iter().map(|e| e.codec()).collect();
    match handshake::perform(
        connection,
        Greeting::with(&offered),
        handshake::PROTOCOL_LIMITS,
        stop,
    )? {
        Outcome::Greeted(Greeting { codecs: shown, .. }) => {
            let epoch = stages.capturer.epoch();
            // Nobody is served here who could take its place, or would.
            let never = StopSignal::new();
            let until = Until {
                stop,
                evicted: &never,
            };
            stream(stages, connection, &shown, epoch, until, &mut None)
        }
        Outcome::Stopped => {
            connection.sender.close()?;
            Ok((Ending::Finished, Tally::default()))
        }
    }
}

/// What ends a stream before its source or its client does.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Until<'a> {
    /// The host is to stop: its client is told in an orderly way.
    pub(crate) stop: &'a StopSignal,
    /// The place is taken from the client: another connection has it, or the
    /// client may no longer come in. It may not be there any more, so
    /// nothing waits for it, and the connection is left open for whoever is
    /// to part with it.
    pub(crate) evicted: &'a StopSignal,
}

impl Until<'_> {
    /// How the stream is to end now, if it is. A place that is taken away is
    /// given up at once, even by a host that stops.
    fn requested(&self) -> Option<Ending> {
        if self.evicted.is_requested() {
            Some(Ending::Evicted)
        } else {
            self.stop.is_requested().then_some(Ending::Finished)
        }
    }
}

/// Streams what `stages` give to the client at the other end of
/// `connection`, which has greeted and shows `shown`, and returns how the
/// stream ended and what became of its frames. The stages are gone by then.
///
/// What the client is told of time counts from `since`, or from the epoch
/// of the source if that is earlier: a client asks what the clock reads as
/// soon as it was greeted, which may be before there is a source.
///
/// However the stream ends, `display` is the one that it showed, if its source
/// names it.
///
/// # Errors
///
/// Those of [`HostPipeline::run`], the greeting aside.
pub(crate) fn stream(
    stages: HostStages,
    connection: &mut Connection,
    shown: &[Codec],
    since: Instant,
    until: Until<'_>,
    display: &mut Option<String>,
) -> Result<(Ending, Tally), SessionError> {
    let HostStages {
        mut capturer,
        encoders,
        injector,
        gamepads,
        sound,
    } = stages;
    let mut encoder = encoder_for(encoders, shown)?;
    let rumbles = Arc::new(Rumbles::default());
    let pads = Pads::of(gamepads, Arc::clone(&rumbles));
    let control = injector.and_then(|injector| Control::over(capturer.as_ref(), injector, pads));
    let controls = control.as_ref().map(Control::screen);
    let pointer = ToldPointer::to(control.as_ref().map(Control::asked));
    let clock = HostClock::of(capturer.epoch(), since);
    let Connection {
        sender, receiver, ..
    } = connection;

    let mut tally = Tally::default();
    let sound = sound.map(|sound| (sound, sender.prompt()));
    let serve = |said: &Said| {
        let mut serving = Serving {
            capturer: capturer.as_mut(),
            sender: sender.as_mut(),
            said,
            controls,
            pointer,
            clock,
            rumbling: Rumbling::of(rumbles),
        };
        if serving.controls.is_some()
            && let Some(ending) = serving.tell_of_control(true)?
        {
            return Ok(ending);
        }
        match serving.stream(encoder.as_mut(), until, &mut tally)? {
            Ending::Finished => serving.close(),
            ending @ (Ending::ClientLeft | Ending::Evicted) => Ok(ending),
        }
    };
    let ending = sound::while_sending(sound, clock, until, || {
        hearing::while_listening_to(receiver.as_mut(), control, until, serve)
    });
    *display = capturer.display();
    Ok((ending?, tally))
}

/// Sums up a stream that began at `started` and ended with `ending`, and
/// says so.
pub(crate) fn summary(ending: Ending, tally: &Tally, started: Instant) -> HostSummary {
    let summary = HostSummary {
        frames_sent: tally.sent,
        frames_repeated: tally.repeated,
        frames_skipped: tally.skipped,
        frames_recovering: tally.recoveries,
        duration: started.elapsed(),
    };
    tracing::info!(
        frames_sent = summary.frames_sent,
        frames_repeated = summary.frames_repeated,
        frames_skipped = summary.frames_skipped,
        frames_recovering = summary.frames_recovering,
        ?ending,
        "host stream finished"
    );
    metrics::count("host.frames_sent", summary.frames_sent);
    metrics::count("host.frames_repeated", summary.frames_repeated);
    metrics::count("host.frames_skipped", summary.frames_skipped);
    metrics::count("host.frames_recovering", summary.frames_recovering);
    metrics::duration("host.stream_duration", summary.duration);
    summary
}

impl std::fmt::Debug for HostStages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostStages").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for HostPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostPipeline").finish_non_exhaustive()
    }
}

/// Takes the encoder of the stream to a client that shows `shown`: the
/// first of `encoders`, which come most wanted first, whose codec the
/// client shows. The others would hold what they need to encode for
/// nothing.
fn encoder_for(
    mut encoders: Vec<Box<dyn Encoder>>,
    shown: &[Codec],
) -> Result<Box<dyn Encoder>, SessionError> {
    let offered: Vec<Codec> = encoders.iter().map(|encoder| encoder.codec()).collect();
    let codec = handshake::agree(&offered, shown)?;
    let place = offered.iter().position(|offered| *offered == codec);
    Ok(encoders.swap_remove(place.expect("a codec both have is one of this host's")))
}

/// A host that has greeted its client and streams to it.
struct Serving<'a> {
    capturer: &'a mut dyn Capturer,
    sender: &'a mut dyn MessageSender,
    said: &'a Said,
    /// What the client controls of the desktop, if it does.
    controls: Option<Shown>,
    pointer: ToldPointer,
    clock: HostClock,
    /// What the client is told of its gamepads.
    rumbling: Rumbling,
}

impl Serving<'_> {
    /// Captures frames and sends them through `encoder` until the stream
    /// ends, and says how it ended.
    fn stream(
        &mut self,
        encoder: &mut dyn Encoder,
        until: Until<'_>,
        tally: &mut Tally,
    ) -> Result<Ending, SessionError> {
        // A source that puts its pictures on the graphics card keeps them in
        // memory for an encoder that takes none there (ADR 0031).
        if !encoder.takes_gpu_pictures() {
            self.capturer.keep_to_memory();
        }
        tracing::info!(codec = ?encoder.codec(), "host stream started");
        let clock = self.clock.source;
        let mut window = Window::starting_at(Instant::now());
        let mut last_sent = Instant::now();
        let mut requests = Requests::default();
        let mut still = StillPicture::new(last_sent);
        let mut rate = encoder.target().map(RateControl::new);
        // As many frames as the client says its decoder decodes.
        let mut pace = Pace::default();
        let mut setback = Setback::default();
        // The next frame to send, while the connection has no room for it.
        // It goes as soon as there is room, unless a newer one comes first:
        // a screen that then stands still would otherwise be left showing
        // an older picture for as long as it does.
        let mut held: Option<Held> = None;
        let mut waits_for = WaitsFor::Connection;
        let ending = loop {
            let wait = patience_with_the_source(held.is_some(), &still);
            let captured = self.capturer.next_frame(wait)?;
            let taken = Instant::now();
            // Before the client is sent a frame of a display that has changed,
            // and points at what it sees there.
            if let Some(controls) = &self.controls {
                controls.follow(self.capturer.region());
            }
            // Looked at after the wait, so that a frame captured while a
            // stop was requested is not sent.
            if let Some(ending) = until.requested() {
                break ending;
            }
            if let Some(ending) = self.serve_client(&mut requests, &mut pace)? {
                return Ok(ending);
            }
            window.pictures(self.capturer.pictures());
            window.client_most(pace.settle(taken));
            if let Some(rate) = &mut rate {
                self.follow_the_connection(rate, encoder, &mut window, pace.most());
            }
            if let Some(ending) = self.tell_of_pointer(&captured, taken)? {
                return Ok(ending);
            }
            match captured {
                Captured::Frame(frame) => {
                    // A frame that was still held is left out for good: the
                    // newer one says more. A picture that waited to go
                    // again was no frame of the source, and is not counted.
                    if let Some(Held::Captured(_)) = held.replace(Held::Captured(frame)) {
                        tally.skipped += 1;
                        if let Some(report) = window.skipped(waits_for, taken) {
                            report.publish();
                        }
                    }
                    still.changed();
                }
                // No frame, and the picture stands as still as it did.
                Captured::Pointer(_) | Captured::TimedOut => {}
                Captured::Ended => break Ending::Finished,
            }
            held = held.or_else(|| again(&mut still, &requests, &clock));
            let Some(next) = held.take() else { continue };

            // Decided before encoding: later frames may depend on a
            // compressed frame, so it can no longer be left out. Nor is one
            // sent by a stream that is to end by now: serving the client may
            // have taken as long as the client liked.
            let is_to_end = until.requested().is_some();
            let shut = self.shut_for(&setback, &pace, last_sent);
            if is_to_end || shut.is_some() {
                waits_for = shut.unwrap_or(waits_for);
                held = Some(next);
                continue;
            }
            let sequence = tally.sent;
            let answer = requests.answer(encoder);
            let Some(compressed) = setback.encode(encoder, next.frame())? else {
                waits_for = WaitsFor::Encoder;
                held = Some(next);
                continue;
            };
            let encoded_at = Instant::now();
            let (frame, again) = next.into_parts();
            let captured = frame.pts();
            if let Some(rate) = &mut rate {
                let bytes = compressed.data.len();
                rate.encoded(frame.size(), bytes, compressed.keyframe, encoded_at);
            }
            let keyframe = compressed.keyframe;
            let independent_from = requests.sent(answer, sequence, captured, keyframe, encoded_at);
            let recovered = !keyframe && independent_from < sequence;
            tally.recoveries += u64::from(window.recovered(recovered));
            let message = self.message_of(compressed, sequence, independent_from, encoded_at);
            let bytes = match messaging::send(self.sender, &message) {
                Ok(bytes) => bytes,
                Err(failure) => return self.after(failure),
            };
            tally.sent += 1;
            tally.repeated += u64::from(window.repeated(again));
            last_sent = Instant::now();
            pace.sent(last_sent);
            let sent = Sent {
                again,
                answered: answer.keyframe || recovered,
                refinable: encoder.can_refine(),
            };
            still.sent(frame, last_sent, sent);
            // For a frame that was held, the time it waited as well.
            let waited = clock.at(taken).saturating_sub(captured);
            let stages = Stages::of(waited, taken, encoded_at, last_sent);
            if let Some(report) = window.frame(bytes, keyframe, stages, last_sent) {
                report.publish();
            }
        };
        // A frame that was still held when the stream ended never went.
        tally.skipped += u64::from(matches!(held, Some(Held::Captured(_))));
        Ok(ending)
    }

    /// What the next frame has to wait for now, of an encoder after a
    /// `setback` and for a client of this `pace`, with the last one gone at
    /// `last_sent`.
    fn shut_for(&mut self, setback: &Setback, pace: &Pace, last_sent: Instant) -> Option<WaitsFor> {
        let now = Instant::now();
        let idle = now.saturating_duration_since(last_sent);
        let is_congested = || self.sender.is_congested();
        shut_for(setback.allows(now), pace.allows(now), idle, is_congested)
    }

    /// The message that carries the frame numbered `sequence`, `compressed` by
    /// `encoded_at` and decoded without any before `independent_from`.
    fn message_of(
        &self,
        compressed: EncodedFrame,
        sequence: u64,
        independent_from: u64,
        encoded_at: Instant,
    ) -> Message {
        Message::Video(VideoPacket {
            sequence,
            independent_from,
            sent: self.clock.told.at(encoded_at),
            frame: self.clock.stamped(compressed),
        })
    }

    /// Tells `encoder` what `rate` decides it should keep to now, by what
    /// the connection carries and the `client_most` frames a second the
    /// client is sent, and notes it in `window`.
    fn follow_the_connection(
        &self,
        rate: &mut RateControl,
        encoder: &mut dyn Encoder,
        window: &mut Window,
        client_most: Option<NonZeroU16>,
    ) {
        let carried = self.sender.capacity();
        if let Some(target) = rate.decide(Instant::now(), carried, client_most) {
            tracing::debug!(
                bitrate = target.bitrate,
                frame_rate = target.frame_rate,
                carried,
                "the encoder is asked for another rate"
            );
            encoder.retarget(target);
        }
        window.asked(rate.asked(carried));
    }

    /// Asks for a keyframe if the connection was interrupted, and serves what
    /// the client has said by now: a request for a keyframe, and a report of
    /// missing frames, go to `requests`, what it decodes to `pace`, and a ping
    /// is answered with what the clock reads. Then tells it how its gamepads
    /// are to rumble. Returns how the stream ends, if that is what the client
    /// said.
    ///
    /// No more is served at once than may have waited, so that a client
    /// that never stops talking does not keep the next frame from going.
    fn serve_client(
        &mut self,
        requests: &mut Requests,
        pace: &mut Pace,
    ) -> Result<Option<Ending>, SessionError> {
        // The client may lack the last frames it was sent, and would only ask
        // for one that builds on none of them a way there and back later.
        if self.sender.was_interrupted() {
            tracing::debug!("the connection was interrupted: the stream begins anew");
            requests.keyframes.ask();
        }
        for _ in 0..hearing::MOST_WAITING {
            match self.said.next()? {
                None => break,
                Some(Heard::Left) => return Ok(Some(Ending::ClientLeft)),
                Some(Heard::KeyframeRequest) => requests.keyframes.ask(),
                Some(Heard::Missing { since }) => requests.recovery.ask(since),
                Some(Heard::DecodeRate { most, arrived }) => pace.asked(most, arrived),
                Some(Heard::NextDisplay) => self.capturer.show_next_display(),
                Some(Heard::ControlEnded) => {
                    let ending = self.tell_of_control(false)?;
                    let watched = self.pointer.only_watched();
                    let ending = match (ending, watched) {
                        (None, Some(told)) => self.tell(&Message::HostPointer(told))?,
                        (ending, _) => ending,
                    };
                    if ending.is_some() {
                        return Ok(ending);
                    }
                }
                Some(Heard::Ping { asked, arrived }) => {
                    let pong = Message::Pong {
                        asked,
                        heard: self.clock.told.at(arrived),
                        answered: self.clock.told.at(Instant::now()),
                    };
                    if let Err(failure) = messaging::send(self.sender, &pong) {
                        return self.after(failure).map(Some);
                    }
                }
            }
        }
        self.tell_of_rumbling()
    }

    /// Tells the client whether it may control this machine from now on.
    /// Returns how the stream ended, if the client has left.
    fn tell_of_control(&mut self, allowed: bool) -> Result<Option<Ending>, SessionError> {
        self.tell(&Message::Control { allowed })
    }

    /// Tells the client what became of the pointer, unless it was the client
    /// that has moved it: what was `captured` at `now` says so, or, once
    /// there is no more news of it, that it is still not to be seen. Returns
    /// how the stream ended, if the client has left.
    fn tell_of_pointer(
        &mut self,
        captured: &Captured,
        now: Instant,
    ) -> Result<Option<Ending>, SessionError> {
        let told = match captured {
            Captured::Pointer(news) => self.pointer.tell(news.clone(), now),
            Captured::Frame(_) | Captured::TimedOut | Captured::Ended => self.pointer.held(now),
        };
        told.map_or(Ok(None), |told| self.tell(&Message::HostPointer(told)))
    }

    /// Sends `message`. Returns how the stream ended, if the client has left.
    fn tell(&mut self, message: &Message) -> Result<Option<Ending>, SessionError> {
        match messaging::send(self.sender, message) {
            Ok(_) => Ok(None),
            Err(failure) => self.after(failure).map(Some),
        }
    }

    /// Tells the client how strongly its gamepads are to rumble, where that
    /// is due. Returns how the stream ended, if the client has left.
    fn tell_of_rumbling(&mut self) -> Result<Option<Ending>, SessionError> {
        for slot in PadSlot::ALL {
            if let Some(rumble) = self.rumbling.due(slot, Instant::now())
                && let Err(failure) = messaging::send(self.sender, &Message::Rumble(slot, rumble))
            {
                return self.after(failure).map(Some);
            }
        }
        Ok(None)
    }

    /// Closes the connection in an orderly way, and says how the stream
    /// ended: the client may have left first.
    fn close(&mut self) -> Result<Ending, SessionError> {
        match self.sender.close() {
            Ok(()) => Ok(Ending::Finished),
            Err(failure) => self.after(failure),
        }
    }

    /// Decides what a `failure` to send or to close means.
    ///
    /// A client that leaves ends the connection, and sending on it fails
    /// from then on. That is the end of the stream and not an error, and
    /// only the receiving half can tell it from a connection that was lost.
    fn after(&self, failure: TransportError) -> Result<Ending, SessionError> {
        // Only the end of a connection can be the client's leaving. Any
        // other failure is what it says, and is not worth a wait.
        let ended = matches!(failure, TransportError::Lost(_) | TransportError::Closed);
        if ended && self.said.that_it_left_by(Instant::now() + VERDICT_PATIENCE) {
            return Ok(Ending::ClientLeft);
        }
        // Whatever else the receiving half has to say, the failure itself
        // is what happened.
        Err(failure.into())
    }
}

/// How the stream of a host came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The source ended or a stop was requested: the host closes.
    Finished,
    /// The client closed the connection.
    ClientLeft,
    /// The place was taken from the client, whose connection is still open.
    Evicted,
}

/// What a client asked for, and what the frames sent answered of it.
#[derive(Debug, Default)]
struct Requests {
    keyframes: Keyframes,
    recovery: Recovery,
}

/// What the next frame answers of what the client asked.
#[derive(Debug, Clone, Copy)]
struct Answer {
    /// Whether it was asked to be a keyframe.
    keyframe: bool,
    /// From which frame on it is independent of those before it, where
    /// the client lacks some.
    recovering: Option<u64>,
}

impl Requests {
    /// Whether the next frame has to answer the client, at `now`.
    fn is_answer_due(&self, now: Instant) -> bool {
        self.keyframes.is_one_due(now) || self.recovery.is_asked()
    }

    /// Asks `encoder` for the next frame the client is to be sent.
    ///
    /// A keyframe, when one is due, answers what the client lacks. Where
    /// the encoder cannot leave out the frames it lacks, a keyframe is
    /// asked for, at the spacing of keyframes.
    fn answer(&mut self, encoder: &mut dyn Encoder) -> Answer {
        let mut answer = Answer {
            keyframe: self.keyframes.is_one_due(Instant::now()),
            recovering: None,
        };
        if answer.keyframe {
            self.recovery.answered();
        } else {
            match self.recovery.recover(encoder) {
                Recovered::Nothing => {}
                Recovered::From(since) => answer.recovering = Some(since),
                Recovered::Cannot => {
                    self.keyframes.ask();
                    answer.keyframe = self.keyframes.is_one_due(Instant::now());
                }
            }
        }
        if answer.keyframe {
            encoder.request_keyframe();
        }
        answer
    }

    /// Takes note of the frame numbered `sequence`, shown at `pts`, made
    /// at `now` for `answer`, a keyframe or not; and returns from which
    /// frame on it is independent of those before it.
    fn sent(
        &mut self,
        answer: Answer,
        sequence: u64,
        pts: Duration,
        keyframe: bool,
        now: Instant,
    ) -> u64 {
        self.recovery.sent(sequence, pts);
        if keyframe {
            self.keyframes.sent(now);
            return 0;
        }
        answer.recovering.unwrap_or(sequence)
    }
}

/// Says when a stream needs a keyframe.
#[derive(Debug, Default)]
struct Keyframes {
    /// When the last one was sent, if any was.
    last: Option<Instant>,
    /// Whether the client has asked for one since.
    asked: bool,
}

impl Keyframes {
    /// Takes note that the client asked for a keyframe.
    fn ask(&mut self) {
        self.asked = true;
    }

    /// Whether the frame encoded at `now` has to be a keyframe: the first
    /// frame of a stream, whatever its encoder did before, and after that
    /// one the client asked for, once the last is [`KEYFRAME_SPACING`] old.
    fn is_one_due(&self, now: Instant) -> bool {
        match self.last {
            None => true,
            Some(last) => self.asked && now.saturating_duration_since(last) >= KEYFRAME_SPACING,
        }
    }

    /// Takes note of a keyframe sent at `now`. Whatever was asked for
    /// before it, it answers.
    fn sent(&mut self, now: Instant) {
        self.last = Some(now);
        self.asked = false;
    }
}

/// How long to wait for a source that may have nothing new for long: a
/// screen that does not change.
///
/// The wait is cut short so that the stop signal and the client are looked
/// at meanwhile, shorter still while a frame waits for the connection, which
/// `is_one_held` says, and so that the picture `still` holds is sent again in
/// time.
fn patience_with_the_source(is_one_held: bool, still: &StillPicture) -> Duration {
    if is_one_held {
        return RETRY_INTERVAL;
    }
    let due = still.due_in(Instant::now());
    due.map_or(StopSignal::CHECK_INTERVAL, |due| {
        due.min(StopSignal::CHECK_INTERVAL)
    })
}

/// What a frame has to wait for before it is encoded and sent: until the
/// encoder is given one again after it failed, which `is_working` says, until
/// the client is due one, which `is_due` says, and until the connection has
/// room for it, unless it `is_congested` while no frame has gone for so long,
/// `idle`, that one goes anyway. None if it may go.
///
/// A picture sent again, a keyframe that is asked for, and a frame that
/// answers frames the client lacks, wait for the client too: the decoder has
/// to decode them as it does any frame.
fn shut_for(
    is_working: bool,
    is_due: bool,
    idle: Duration,
    is_congested: impl FnOnce() -> bool,
) -> Option<WaitsFor> {
    if !is_working {
        return Some(WaitsFor::Encoder);
    }
    if !is_due {
        return Some(WaitsFor::Client);
    }
    (idle < SKIPPING_PATIENCE && is_congested()).then_some(WaitsFor::Connection)
}

/// The picture `still` holds, as a frame to send again, if it is due now
/// by the time it stood or to answer what the client asked in `requests`:
/// a client that lacks frames waits for the next one, which a screen that
/// stands still does not give. It is stamped with what `clock` reads now:
/// the screen still shows it.
fn again(still: &mut StillPicture, requests: &Requests, clock: &StreamClock) -> Option<Held> {
    let now = Instant::now();
    still
        .take_if_due(now, requests.is_answer_due(now))
        .map(|picture| Held::Again(picture.shown_at(clock.at(now))))
}

/// A frame that waits for the connection to have room.
#[derive(Debug)]
enum Held {
    /// A frame of the source.
    Captured(Frame),
    /// The picture sent last, to be sent again.
    Again(Frame),
}

impl Held {
    const fn frame(&self) -> &Frame {
        match self {
            Self::Captured(frame) | Self::Again(frame) => frame,
        }
    }

    /// The frame, and whether it was sent before.
    fn into_parts(self) -> (Frame, bool) {
        match self {
            Self::Captured(frame) => (frame, false),
            Self::Again(frame) => (frame, true),
        }
    }
}

/// What became of the frames of a stream.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    sent: u64,
    repeated: u64,
    skipped: u64,
    recoveries: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_says_what_it_waits_for() {
        let none = Duration::ZERO;

        assert_eq!(shut_for(true, true, none, || false), None);
        let congested = |is_working, is_due, idle| shut_for(is_working, is_due, idle, || true);
        assert_eq!(congested(true, true, none), Some(WaitsFor::Connection));
        assert_eq!(congested(true, false, none), Some(WaitsFor::Client));
        assert_eq!(congested(false, false, none), Some(WaitsFor::Encoder));
        // One goes now and then, however little the connection carries. But
        // for the others there is no such hurry.
        assert_eq!(congested(true, true, SKIPPING_PATIENCE), None);
        assert_eq!(
            congested(true, false, SKIPPING_PATIENCE),
            Some(WaitsFor::Client)
        );
        assert_eq!(
            congested(false, true, SKIPPING_PATIENCE),
            Some(WaitsFor::Encoder)
        );
    }

    #[test]
    fn a_stream_starts_with_a_keyframe_and_gets_no_other_unasked() {
        let start = Instant::now();
        let mut keyframes = Keyframes::default();
        assert!(keyframes.is_one_due(start), "none was due at the start");

        keyframes.sent(start);

        assert!(!keyframes.is_one_due(start));
        assert!(!keyframes.is_one_due(start + Duration::from_secs(3600)));
    }

    #[test]
    fn a_keyframe_that_is_asked_for_waits_until_the_last_one_is_old_enough() {
        let start = Instant::now();
        let almost = KEYFRAME_SPACING.saturating_sub(Duration::from_millis(1));
        let mut keyframes = Keyframes::default();
        keyframes.sent(start);

        keyframes.ask();

        assert!(!keyframes.is_one_due(start + almost));
        assert!(keyframes.is_one_due(start + KEYFRAME_SPACING));
    }

    #[test]
    fn a_keyframe_answers_every_request_made_before_it() {
        let start = Instant::now();
        let mut keyframes = Keyframes::default();
        keyframes.sent(start);
        keyframes.ask();
        keyframes.ask();

        keyframes.sent(start + KEYFRAME_SPACING);

        assert!(!keyframes.is_one_due(start + 10 * KEYFRAME_SPACING));
    }

    #[test]
    fn the_time_between_keyframes_is_the_one_the_protocol_document_gives() {
        assert_eq!(KEYFRAME_SPACING, Duration::from_millis(250));
    }
}

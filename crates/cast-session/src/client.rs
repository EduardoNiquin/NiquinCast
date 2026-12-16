//! The receiving side: receive, decode, present.
//!
//! A client runs on two threads. The one that calls [`ClientPipeline::run`]
//! presents, because a window belongs to the thread that made it. The other
//! receives and decodes, and leaves each frame where the first one finds
//! it. Only the newest frame waits there: one that was not shown before the
//! next arrived is no longer worth showing.

use std::thread;
use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_core::metrics;
use cast_frame::{Codec, Frame};
use cast_proto::{Message, VideoPacket};
use cast_render::{Renderer, SurfaceState};
use cast_transport::{Connection, ReceiveLimits};

use crate::handshake::{self, Outcome};
use crate::latest::{Latest, Taken};
use crate::messaging::{self, Incoming};
use crate::progress::Progress;
use crate::{SessionError, StopSignal};

/// How long the renderer goes unattended while no frame arrives. Short
/// enough for a window to answer its user without a delay that is felt.
const ATTEND_INTERVAL: Duration = Duration::from_millis(10);

/// How long a client waits for the keyframe it asked for before it asks
/// again. A request, like the keyframe that answers it, can be late.
const KEYFRAME_PATIENCE: Duration = Duration::from_millis(500);

/// Presents the stream of one host.
pub struct ClientPipeline {
    connection: Connection,
    decoders: Vec<Box<dyn Decoder>>,
    renderer: Box<dyn Renderer>,
}

/// What a finished [`ClientPipeline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientSummary {
    /// Number of frames handed to the renderer.
    pub frames_presented: u64,
    /// Number of frames that arrived but were replaced by a newer one
    /// before the renderer was free to show them.
    pub frames_skipped: u64,
    /// Number of frames the host sent that never arrived, arrived after a
    /// newer frame, or could not be decoded for want of an earlier one.
    pub frames_lost: u64,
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
        }
    }

    /// Presents frames until the host closes the connection, the user
    /// closes what the renderer shows them on, or `stop` is requested.
    ///
    /// The renderer is used on the calling thread and no other, so a
    /// pipeline that shows a window runs on the thread the window belongs
    /// to.
    ///
    /// When the stream ends on this side, the connection is closed in an
    /// orderly way, so the host learns that the client left instead of
    /// waiting for a lost one. The renderer is dropped before that, so a
    /// window that was closed is gone at once.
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
            mut renderer,
        } = self;
        let reception = Reception {
            connection,
            decoders,
        };
        let frames = Latest::new();
        // Raised by the thread that presents when the other one has to end:
        // on a request from outside, a closed window or a failure.
        let leave = StopSignal::new();

        let (presented, received) = thread::scope(|threads| {
            let receiving = thread::Builder::new()
                .name("cast-receive".to_owned())
                .spawn_scoped(threads, || {
                    let _finished = Finished(&frames);
                    reception.run(&frames, &leave)
                })
                .map_err(SessionError::Thread)?;

            // However this thread stops presenting, the other one must not
            // be left running: the scope waits for it.
            let presented = {
                let _left = Leaving(&leave);
                let presented = present(renderer.as_mut(), &frames, stop, &leave);
                drop(renderer);
                presented
            };
            let received = match receiving.join() {
                Ok(received) => received,
                Err(panic) => std::panic::resume_unwind(panic),
            };
            Ok::<_, SessionError>((presented, received))
        })?;
        // A renderer that failed is why the stream ended, whatever the
        // other thread then had to say.
        let frames_presented = presented?;
        let frames_lost = received?;

        let summary = ClientSummary {
            frames_presented,
            frames_skipped: frames.replaced(),
            frames_lost,
            duration: started.elapsed(),
        };
        tracing::info!(
            frames_presented = summary.frames_presented,
            frames_skipped = summary.frames_skipped,
            frames_lost = summary.frames_lost,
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

/// Presents every frame taken from `frames` and returns how many there
/// were. It ends when no more frames will come, when the user closes what
/// the renderer shows them on, or when `stop` is requested.
///
/// Between frames it attends to the renderer.
fn present(
    renderer: &mut dyn Renderer,
    frames: &Latest<Frame>,
    stop: &StopSignal,
    leave: &StopSignal,
) -> Result<u64, SessionError> {
    let mut presented = 0;
    loop {
        let closed = renderer.attend()? == SurfaceState::Closed;
        if closed || stop.is_requested() {
            // Told now, so that the connection starts to close while this
            // thread lets go of the renderer.
            leave.request();
            return Ok(presented);
        }

        match frames.take(ATTEND_INTERVAL) {
            Taken::Value(frame) => {
                renderer.present(&frame)?;
                presented += 1;
            }
            Taken::Nothing => {}
            Taken::Finished => return Ok(presented),
        }
    }
}

/// The half of a client that talks to the host: it receives the stream and
/// decodes it.
struct Reception {
    connection: Connection,
    decoders: Vec<Box<dyn Decoder>>,
}

impl Reception {
    /// Greets the host and leaves every frame of its stream in `frames`,
    /// until the host closes the connection or `stop` is requested. Returns
    /// how many frames were lost on the way.
    fn run(mut self, frames: &Latest<Frame>, stop: &StopSignal) -> Result<u64, SessionError> {
        let shown: Vec<Codec> = self
            .decoders
            .iter()
            .map(|decoder| decoder.codec())
            .collect();
        let limits = handshake::PROTOCOL_LIMITS;
        let greeted = handshake::perform(&mut self.connection, &shown, limits, stop)?;
        let (ending, lost) = match greeted {
            Outcome::Greeted(offered) => {
                let mut decoder = self.decoder_for(&offered)?;
                tracing::info!(codec = ?decoder.codec(), "client stream started");
                self.receive(decoder.as_mut(), frames, stop)?
            }
            Outcome::Stopped => (Ending::Stopped, 0),
        };
        if ending == Ending::Stopped {
            self.connection.sender.close()?;
        }
        Ok(lost)
    }

    /// Takes the decoder of the stream from a host that sends `offered`,
    /// most wanted first: the one for the first of those codecs that this
    /// client has a decoder of.
    fn decoder_for(&mut self, offered: &[Codec]) -> Result<Box<dyn Decoder>, SessionError> {
        let codecs = || self.decoders.iter().map(|decoder| decoder.codec());
        let place_of = |wanted: &Codec| codecs().position(|codec| codec == *wanted);
        let Some(place) = offered.iter().find_map(place_of) else {
            return Err(SessionError::NoCommonCodec {
                host: offered.to_vec(),
                client: codecs().collect(),
            });
        };
        let decoder = self.decoders.swap_remove(place);
        // The others would hold what they need to decode for nothing.
        self.decoders.clear();
        Ok(decoder)
    }

    /// Leaves the frames that arrive in `frames`, decoded by `decoder`,
    /// until the stream ends. Says how it ended and how many frames were
    /// lost on the way.
    fn receive(
        &mut self,
        decoder: &mut dyn Decoder,
        frames: &Latest<Frame>,
        stop: &StopSignal,
    ) -> Result<(Ending, u64), SessionError> {
        let mut progress = Progress::starting_at(Instant::now());
        let mut stream = Continuity::starting();
        // When the host was last asked for a keyframe that has not come.
        let mut asked = None;

        loop {
            let (message, len) =
                match messaging::recv(self.connection.receiver.as_mut(), None, stop)? {
                    Incoming::Message(message, len) => (message, len),
                    Incoming::Ended => return Ok((Ending::ClosedByHost, stream.lost)),
                    Incoming::Stopped => return Ok((Ending::Stopped, stream.lost)),
                    // Without a deadline there is none to pass.
                    Incoming::TimedOut => continue,
                };
            let packet = match message {
                Message::Video(packet) => packet,
                message @ (Message::Hello { .. } | Message::KeyframeRequest) => {
                    return Err(SessionError::UnexpectedMessage(message.kind()));
                }
            };
            let keyframe = packet.frame.keyframe;
            let frame = match stream.arrival(packet.sequence, keyframe) {
                // A frame older than one already decoded would move the
                // picture backwards. It was counted as lost when it was
                // found missing.
                Standing::Late => continue,
                Standing::Undecodable => None,
                Standing::Decodable => match decode(decoder, &packet) {
                    // A decoder that is a frame late has nothing yet.
                    // Nothing is wrong with the stream.
                    Ok(None) => continue,
                    Ok(Some(frame)) => Some(frame),
                    Err(Undecodable::ForGood(failure)) => return Err(failure),
                    Err(Undecodable::UntilAKeyframe(failure)) => {
                        tracing::debug!(%failure, "a frame could not be decoded");
                        stream.broke();
                        None
                    }
                },
            };
            let Some(frame) = frame else {
                self.ask_for_a_keyframe(&mut asked)?;
                continue;
            };
            if keyframe {
                asked = None;
            }
            frames.put(frame);
            if let Some(rates) = progress.frame(len, Instant::now()) {
                rates.record("client");
            }
        }
    }

    /// Asks the host for a keyframe, unless it was asked less than
    /// [`KEYFRAME_PATIENCE`] ago and may still be about to answer.
    fn ask_for_a_keyframe(&mut self, asked: &mut Option<Instant>) -> Result<(), SessionError> {
        let now = Instant::now();
        let waiting = |at: Instant| now.saturating_duration_since(at) < KEYFRAME_PATIENCE;
        if asked.is_some_and(waiting) {
            return Ok(());
        }
        messaging::send(self.connection.sender.as_mut(), &Message::KeyframeRequest)?;
        *asked = Some(now);
        Ok(())
    }
}

/// Why a frame was not decoded.
enum Undecodable {
    /// The stream cannot go on: the host does not keep to the protocol, or
    /// sent a keyframe that cannot be decoded. A keyframe depends on
    /// nothing, so another one would not put that right.
    ForGood(SessionError),
    /// The frame depends on one that is not there. The stream goes on from
    /// the next keyframe.
    UntilAKeyframe(SessionError),
}

/// Decodes the frame of `packet`, which has to be of the decoder's codec,
/// and returns the picture the decoder has ready.
fn decode(decoder: &mut dyn Decoder, packet: &VideoPacket) -> Result<Option<Frame>, Undecodable> {
    let agreed = decoder.codec();
    let sent = packet.frame.codec;
    if sent != agreed {
        return Err(Undecodable::ForGood(SessionError::AnotherCodec {
            agreed,
            sent,
        }));
    }
    decoder.decode(&packet.frame).map_err(|failure| {
        if packet.frame.keyframe {
            Undecodable::ForGood(failure.into())
        } else {
            Undecodable::UntilAKeyframe(failure.into())
        }
    })
}

/// Follows the frames of a stream by their numbers, and knows whether the
/// one that arrives can be decoded.
#[derive(Debug)]
struct Continuity {
    /// Number of the oldest frame still worth decoding.
    next: u64,
    /// Whether a frame that later ones depend on is missing: nothing can
    /// be decoded until a keyframe comes.
    broken: bool,
    /// Frames that never arrived, arrived too late or could not be decoded.
    lost: u64,
}

/// Where a frame that arrives stands in its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// A newer frame arrived before it.
    Late,
    /// Every frame it depends on was decoded.
    Decodable,
    /// A frame it depends on is missing.
    Undecodable,
}

impl Continuity {
    /// A stream of which no frame has arrived. It has nothing to go on
    /// from, so it starts where a broken one stands: at a keyframe.
    const fn starting() -> Self {
        Self {
            next: 0,
            broken: true,
            lost: 0,
        }
    }

    /// Takes note of the frame numbered `sequence`, and says where it
    /// stands.
    fn arrival(&mut self, sequence: u64, keyframe: bool) -> Standing {
        if sequence < self.next {
            return Standing::Late;
        }
        let missing = sequence - self.next;
        self.lost += missing;
        self.next = sequence.saturating_add(1);
        // A keyframe depends on nothing: the stream goes on from it,
        // whatever is missing before it.
        self.broken = !keyframe && (self.broken || missing > 0);
        if self.broken {
            self.lost += 1;
            Standing::Undecodable
        } else {
            Standing::Decodable
        }
    }

    /// Takes note that the frame that just arrived could not be decoded
    /// after all.
    fn broke(&mut self) {
        self.broken = true;
        self.lost += 1;
    }
}

/// Says that no more frames will come when the thread that leaves them
/// ends, however it ends: the one that takes them must not wait for it.
struct Finished<'a>(&'a Latest<Frame>);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

/// Tells the thread that receives to end when the one that presents stops,
/// however it stops: by returning or by panicking.
struct Leaving<'a>(&'a StopSignal);

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        self.0.request();
    }
}

/// How the stream of a client came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The host closed the connection: the stream is over.
    ClosedByHost,
    /// A stop was requested on this side.
    Stopped,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a stream makes of frames that arrive as `arrivals` say: the
    /// number of each and whether it is a keyframe.
    fn standings(arrivals: &[(u64, bool)]) -> (Vec<Standing>, u64) {
        let mut stream = Continuity::starting();
        let standings = arrivals
            .iter()
            .map(|&(sequence, keyframe)| stream.arrival(sequence, keyframe))
            .collect();
        (standings, stream.lost)
    }

    const KEY: bool = true;
    const DELTA: bool = false;

    #[test]
    fn frames_that_follow_each_other_can_all_be_decoded() {
        let (standings, lost) = standings(&[(0, KEY), (1, DELTA), (2, DELTA)]);

        assert_eq!(standings, [Standing::Decodable; 3]);
        assert_eq!(lost, 0);
    }

    #[test]
    fn after_a_missing_frame_nothing_can_be_decoded_until_a_keyframe() {
        let arrivals = [(0, KEY), (2, DELTA), (3, DELTA), (4, KEY), (5, DELTA)];

        let (standings, lost) = standings(&arrivals);

        assert_eq!(
            standings,
            [
                Standing::Decodable,
                Standing::Undecodable,
                Standing::Undecodable,
                Standing::Decodable,
                Standing::Decodable,
            ]
        );
        // The one that never came, and the two that were of no use.
        assert_eq!(lost, 3);
    }

    #[test]
    fn a_keyframe_can_be_decoded_whatever_is_missing_before_it() {
        let (standings, lost) = standings(&[(3, KEY), (4, DELTA)]);

        assert_eq!(standings, [Standing::Decodable; 2]);
        assert_eq!(lost, 3);
    }

    #[test]
    fn a_stream_that_does_not_start_with_a_keyframe_waits_for_one() {
        let (standings, _) = standings(&[(0, DELTA), (1, KEY)]);

        assert_eq!(standings, [Standing::Undecodable, Standing::Decodable]);
    }

    #[test]
    fn a_frame_that_arrives_after_a_newer_one_is_late_and_counted_once() {
        let (standings, lost) = standings(&[(0, KEY), (2, KEY), (1, DELTA)]);

        assert_eq!(
            standings,
            [Standing::Decodable, Standing::Decodable, Standing::Late]
        );
        assert_eq!(lost, 1);
    }

    #[test]
    fn a_frame_that_fails_to_decode_breaks_the_stream_like_a_missing_one() {
        let mut stream = Continuity::starting();
        stream.arrival(0, KEY);
        stream.arrival(1, DELTA);

        stream.broke();

        assert_eq!(stream.arrival(2, DELTA), Standing::Undecodable);
        assert_eq!(stream.arrival(3, KEY), Standing::Decodable);
        assert_eq!(stream.lost, 2);
    }
}

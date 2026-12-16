//! The sending side: capture, encode, send.

use std::time::{Duration, Instant};

use cast_capture::{Captured, Capturer};
use cast_codec::Encoder;
use cast_core::metrics::{self, Unit};
use cast_proto::{Message, VideoPacket};
use cast_transport::{Connection, ReceiveLimits, TransportError};

use crate::handshake::{self, Outcome};
use crate::messaging::{self, Incoming};
use crate::progress::{PerSecond, Progress};
use crate::{SessionError, StopSignal};

/// How long the host waits to learn how a connection ended, once sending on
/// it has failed.
const VERDICT_PATIENCE: Duration = Duration::from_secs(1);

/// How long the host goes on skipping every frame before it sends one
/// anyway.
///
/// A connection that stays congested may belong to a client that stopped
/// taking data. Only a send finds that out: the transport gives up on a
/// peer that takes nothing, and a frame that is skipped asks nothing of it.
const SKIPPING_PATIENCE: Duration = Duration::from_secs(2);

/// Streams a capture source to one client.
pub struct HostPipeline {
    capturer: Box<dyn Capturer>,
    encoder: Box<dyn Encoder>,
    connection: Connection,
}

/// What a finished [`HostPipeline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSummary {
    /// Number of frames sent to the client.
    pub frames_sent: u64,
    /// Number of captured frames left out because the connection was
    /// falling behind.
    pub frames_skipped: u64,
    /// Time the pipeline ran, from the handshake to the close.
    pub duration: Duration,
}

impl HostPipeline {
    /// What the connection to a client should accept from it: the messages
    /// a client may send and nothing larger. A connection made with other
    /// limits lets a client make the host hold more than it has to.
    pub const RECEIVE_LIMITS: ReceiveLimits = messaging::HOST_RECEIVES;

    /// Assembles a pipeline from its stages and the connection to the client.
    #[must_use]
    pub fn new(
        capturer: Box<dyn Capturer>,
        encoder: Box<dyn Encoder>,
        connection: Connection,
    ) -> Self {
        Self {
            capturer,
            encoder,
            connection,
        }
    }

    /// Streams on the calling thread until the capture source ends, `stop`
    /// is requested or the client leaves. Unless the client has already
    /// ended the connection, closes it in an orderly way.
    ///
    /// A frame captured while the connection is falling behind is skipped:
    /// the client is better served by the next frame arriving on time than
    /// by every frame arriving late.
    ///
    /// A requested stop, and a client that left, take effect before the next
    /// frame is sent, and soon after they happen even if the source has no
    /// frame to give.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] as soon as the handshake is rejected or any
    /// stage fails. A client that vanishes surfaces as a transport error, and
    /// one that says anything after its greeting as an unexpected message.
    /// The client then sees the connection as lost. A client that takes no
    /// data for long surfaces as a transport error too.
    pub fn run(mut self, stop: &StopSignal) -> Result<HostSummary, SessionError> {
        let started = Instant::now();
        let mut tally = Tally::default();

        let greeted = handshake::perform(&mut self.connection, handshake::PROTOCOL_LIMITS, stop)?;
        let mut ending = match greeted {
            Outcome::Greeted => {
                tracing::info!("host stream started");
                self.stream(stop, &mut tally)?
            }
            Outcome::Stopped => Ending::Finished,
        };
        if ending == Ending::Finished
            && let Err(failure) = self.connection.sender.close()
        {
            ending = self.after(failure)?;
        }

        let summary = HostSummary {
            frames_sent: tally.sent,
            frames_skipped: tally.skipped,
            duration: started.elapsed(),
        };
        tracing::info!(
            frames_sent = summary.frames_sent,
            frames_skipped = summary.frames_skipped,
            client_left = ending == Ending::ClientLeft,
            "host stream finished"
        );
        metrics::count("host.frames_sent", summary.frames_sent);
        metrics::count("host.frames_skipped", summary.frames_skipped);
        metrics::duration("host.stream_duration", summary.duration);
        Ok(summary)
    }

    /// Captures and sends frames until the stream ends, and says how it
    /// ended.
    fn stream(&mut self, stop: &StopSignal, tally: &mut Tally) -> Result<Ending, SessionError> {
        let mut progress = Progress::starting_at(Instant::now());
        let mut last_sent = Instant::now();
        loop {
            // A source may have nothing new for long: a screen that does
            // not change. The wait is cut short so that the stop signal and
            // the client are looked at meanwhile.
            let captured = self.capturer.next_frame(StopSignal::CHECK_INTERVAL)?;
            // Looked at after the wait, so that a frame captured while a
            // stop was requested is not sent.
            if stop.is_requested() {
                break;
            }
            if self.client_left(Instant::now())? {
                return Ok(Ending::ClientLeft);
            }
            let frame = match captured {
                Captured::Frame(frame) => frame,
                Captured::TimedOut => continue,
                Captured::Ended => break,
            };

            // Decided before encoding: later frames may depend on a
            // compressed frame, so it can no longer be left out.
            let skipped_for_long = last_sent.elapsed() >= SKIPPING_PATIENCE;
            let rates = if self.connection.sender.is_congested() && !skipped_for_long {
                tally.skipped += 1;
                progress.skipped(Instant::now())
            } else {
                let frame = self.encoder.encode(&frame)?;
                let message = Message::Video(VideoPacket {
                    sequence: tally.sent,
                    frame,
                });
                let bytes = match messaging::send(self.connection.sender.as_mut(), &message) {
                    Ok(bytes) => bytes,
                    Err(failure) => return self.after(failure),
                };
                tally.sent += 1;
                last_sent = Instant::now();
                progress.frame(bytes, last_sent)
            };
            if let Some(rates) = rates {
                report(rates);
            }
        }
        Ok(Ending::Finished)
    }

    /// Whether the client has ended the connection, going by what it says
    /// until `deadline`.
    ///
    /// A client has nothing to say after its greeting, so anything else it
    /// sends is an error. Taking it off the connection is also what keeps a
    /// client from making the host hold what it sends.
    fn client_left(&mut self, deadline: Instant) -> Result<bool, SessionError> {
        // The wait is short and settles how the stream stands: no request
        // to stop cuts it short.
        let unstoppable = StopSignal::new();
        let receiver = self.connection.receiver.as_mut();
        match messaging::recv(receiver, Some(deadline), &unstoppable)? {
            Incoming::Ended => Ok(true),
            Incoming::Message(message, _) => Err(SessionError::UnexpectedMessage(message.kind())),
            Incoming::TimedOut | Incoming::Stopped => Ok(false),
        }
    }

    /// Decides what a `failure` to send or to close means.
    ///
    /// A client that leaves ends the connection, and sending on it fails
    /// from then on. That is the end of the stream and not an error, and
    /// only the receiving half can tell it from a connection that was lost.
    fn after(&mut self, failure: TransportError) -> Result<Ending, SessionError> {
        // Only the end of a connection can be the client's leaving. Any
        // other failure is what it says, and is not worth a wait.
        let ended = matches!(failure, TransportError::Lost(_) | TransportError::Closed);
        if ended && let Ok(true) = self.client_left(Instant::now() + VERDICT_PATIENCE) {
            return Ok(Ending::ClientLeft);
        }
        // Whatever else the receiving half has to say, the failure itself
        // is what happened.
        Err(failure.into())
    }
}

impl std::fmt::Debug for HostPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostPipeline").finish_non_exhaustive()
    }
}

/// How the stream of a host came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The source ended or a stop was requested: the host closes.
    Finished,
    /// The client closed the connection.
    ClientLeft,
}

/// What became of the frames of a stream.
#[derive(Debug, Default)]
struct Tally {
    sent: u64,
    skipped: u64,
}

fn report(rates: PerSecond) {
    rates.record("host");
    metrics::record("host.skipped", rates.skipped, Unit::FramesPerSecond);
}

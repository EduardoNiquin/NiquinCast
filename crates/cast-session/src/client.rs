//! The receiving side: receive, decode, present.

use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_core::metrics;
use cast_proto::{Message, VideoPacket};
use cast_render::Renderer;
use cast_transport::{Connection, ReceiveLimits};

use crate::handshake::{self, Outcome};
use crate::messaging::{self, Incoming};
use crate::progress::Progress;
use crate::{SessionError, StopSignal};

/// Presents the stream of one host.
pub struct ClientPipeline {
    connection: Connection,
    decoder: Box<dyn Decoder>,
    renderer: Box<dyn Renderer>,
}

/// What a finished [`ClientPipeline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientSummary {
    /// Number of frames handed to the renderer.
    pub frames_presented: u64,
    /// Number of frames the host sent that were never presented: they were
    /// lost, or arrived after a newer frame.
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
        decoder: Box<dyn Decoder>,
        renderer: Box<dyn Renderer>,
    ) -> Self {
        Self {
            connection,
            decoder,
            renderer,
        }
    }

    /// Presents frames on the calling thread until the host closes the
    /// connection or `stop` is requested.
    ///
    /// When stopped, it closes the connection in an orderly way, so the host
    /// learns that the client left instead of waiting for a lost one.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the handshake is rejected, as soon as
    /// any stage fails, or when the connection is lost instead of closed.
    pub fn run(mut self, stop: &StopSignal) -> Result<ClientSummary, SessionError> {
        let started = Instant::now();
        let mut tally = Tally::default();

        let greeted = handshake::perform(&mut self.connection, handshake::PROTOCOL_LIMITS, stop)?;
        let ending = match greeted {
            Outcome::Greeted => {
                tracing::info!("client stream started");
                self.watch(stop, &mut tally)?
            }
            Outcome::Stopped => Ending::Stopped,
        };
        if ending == Ending::Stopped {
            self.connection.sender.close()?;
        }

        let summary = ClientSummary {
            frames_presented: tally.presented,
            frames_lost: tally.lost,
            duration: started.elapsed(),
        };
        tracing::info!(
            frames_presented = summary.frames_presented,
            frames_lost = summary.frames_lost,
            "client stream finished"
        );
        metrics::count("client.frames_presented", summary.frames_presented);
        metrics::count("client.frames_lost", summary.frames_lost);
        metrics::duration("client.stream_duration", summary.duration);
        Ok(summary)
    }

    /// Presents the frames that arrive until the stream ends, and says how
    /// it ended.
    fn watch(&mut self, stop: &StopSignal, tally: &mut Tally) -> Result<Ending, SessionError> {
        let mut progress = Progress::starting_at(Instant::now());
        // Sequence number of the oldest frame still worth presenting.
        let mut next_sequence = 0;

        loop {
            let (message, len) =
                match messaging::recv(self.connection.receiver.as_mut(), None, stop)? {
                    Incoming::Message(message, len) => (message, len),
                    Incoming::Ended => return Ok(Ending::ClosedByHost),
                    Incoming::Stopped => return Ok(Ending::Stopped),
                    // Without a deadline there is none to pass.
                    Incoming::TimedOut => continue,
                };
            let packet = match message {
                Message::Video(packet) => packet,
                message @ Message::Hello { .. } => {
                    return Err(SessionError::UnexpectedMessage(message.kind()));
                }
            };
            // A frame older than one already presented would move the picture
            // backwards. It was counted as lost when it was skipped.
            if packet.sequence < next_sequence {
                continue;
            }
            tally.lost += packet.sequence - next_sequence;
            next_sequence = packet.sequence.saturating_add(1);

            self.present(&packet)?;
            tally.presented += 1;
            if let Some(rates) = progress.frame(len, Instant::now()) {
                rates.record("client");
            }
        }
    }

    fn present(&mut self, packet: &VideoPacket) -> Result<(), SessionError> {
        let frame = self.decoder.decode(&packet.frame)?;
        self.renderer.present(&frame)?;
        Ok(())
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

/// What became of the frames of a stream.
#[derive(Debug, Default)]
struct Tally {
    presented: u64,
    lost: u64,
}

impl std::fmt::Debug for ClientPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientPipeline").finish_non_exhaustive()
    }
}

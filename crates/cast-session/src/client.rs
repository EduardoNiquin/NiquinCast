//! The receiving side: receive, decode, present.

use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_core::metrics;
use cast_proto::{Message, VideoPacket};
use cast_render::Renderer;
use cast_transport::Connection;

use crate::progress::Progress;
use crate::{SessionError, handshake, messaging};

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
    /// Time from the handshake to the end of the stream.
    pub duration: Duration,
}

impl ClientPipeline {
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
    /// connection.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the handshake is rejected, as soon as
    /// any stage fails, or when the connection is lost instead of closed.
    pub fn run(mut self) -> Result<ClientSummary, SessionError> {
        let started = Instant::now();
        handshake::perform(&mut self.connection)?;
        tracing::info!("client stream started");

        let mut progress = Progress::starting_at(Instant::now());
        let mut frames_presented = 0;
        let mut frames_lost = 0;
        // Sequence number of the oldest frame still worth presenting.
        let mut next_sequence = 0;

        while let Some((message, len)) = messaging::recv(self.connection.receiver.as_mut())? {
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
            frames_lost += packet.sequence - next_sequence;
            next_sequence = packet.sequence.saturating_add(1);

            self.present(&packet)?;
            frames_presented += 1;
            if let Some(rates) = progress.frame(len, Instant::now()) {
                rates.record("client");
            }
        }

        let summary = ClientSummary {
            frames_presented,
            frames_lost,
            duration: started.elapsed(),
        };
        tracing::info!(frames_presented, frames_lost, "client stream finished");
        metrics::count("client.frames_presented", summary.frames_presented);
        metrics::count("client.frames_lost", summary.frames_lost);
        metrics::duration("client.stream_duration", summary.duration);
        Ok(summary)
    }

    fn present(&mut self, packet: &VideoPacket) -> Result<(), SessionError> {
        let frame = self.decoder.decode(&packet.frame)?;
        self.renderer.present(&frame)?;
        Ok(())
    }
}

impl std::fmt::Debug for ClientPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientPipeline").finish_non_exhaustive()
    }
}

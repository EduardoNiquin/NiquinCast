//! The receiving side: receive, decode, present.

use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_core::metrics;
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_render::Renderer;
use cast_transport::MessageReceiver;

use crate::SessionError;

/// Presents the stream of one host.
pub struct ClientPipeline {
    receiver: Box<dyn MessageReceiver>,
    decoder: Box<dyn Decoder>,
    renderer: Box<dyn Renderer>,
}

/// What a finished [`ClientPipeline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientSummary {
    /// Number of frames handed to the renderer.
    pub frames_presented: u64,
    /// Time from the handshake to the end of the stream.
    pub duration: Duration,
}

impl ClientPipeline {
    /// Assembles a pipeline from its three stages.
    #[must_use]
    pub fn new(
        receiver: Box<dyn MessageReceiver>,
        decoder: Box<dyn Decoder>,
        renderer: Box<dyn Renderer>,
    ) -> Self {
        Self {
            receiver,
            decoder,
            renderer,
        }
    }

    /// Presents frames on the calling thread until the host closes the
    /// connection.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the handshake is rejected or as soon as
    /// any stage fails.
    pub fn run(mut self) -> Result<ClientSummary, SessionError> {
        let started = Instant::now();
        self.handshake()?;
        tracing::info!(protocol_version = PROTOCOL_VERSION, "client stream started");

        let mut frames_presented = 0;
        while let Some(bytes) = self.receiver.recv()? {
            match Message::decode(&bytes)? {
                Message::Video(packet) => {
                    let frame = self.decoder.decode(&packet.frame)?;
                    self.renderer.present(&frame)?;
                    frames_presented += 1;
                }
                message @ Message::Hello { .. } => {
                    return Err(SessionError::UnexpectedMessage(message.kind()));
                }
            }
        }

        let summary = ClientSummary {
            frames_presented,
            duration: started.elapsed(),
        };
        tracing::info!(frames_presented, "client stream finished");
        metrics::count("client.frames_presented", summary.frames_presented);
        metrics::duration("client.stream_duration", summary.duration);
        Ok(summary)
    }

    /// Waits for the host's greeting and checks that it speaks our protocol.
    fn handshake(&mut self) -> Result<(), SessionError> {
        let bytes = self
            .receiver
            .recv()?
            .ok_or(SessionError::ClosedBeforeHandshake)?;

        match Message::decode(&bytes)? {
            Message::Hello {
                version: PROTOCOL_VERSION,
            } => Ok(()),
            Message::Hello { version } => Err(SessionError::IncompatibleVersion {
                ours: PROTOCOL_VERSION,
                theirs: version,
            }),
            message @ Message::Video(_) => Err(SessionError::UnexpectedMessage(message.kind())),
        }
    }
}

impl std::fmt::Debug for ClientPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientPipeline").finish_non_exhaustive()
    }
}

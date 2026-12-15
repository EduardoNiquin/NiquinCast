//! The sending side: capture, encode, send.

use std::time::{Duration, Instant};

use cast_capture::Capturer;
use cast_codec::Encoder;
use cast_core::metrics;
use cast_proto::{Message, PROTOCOL_VERSION, VideoPacket};
use cast_transport::MessageSender;

use crate::SessionError;

/// Streams a capture source to one client.
pub struct HostPipeline {
    capturer: Box<dyn Capturer>,
    encoder: Box<dyn Encoder>,
    sender: Box<dyn MessageSender>,
}

/// What a finished [`HostPipeline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSummary {
    /// Number of frames sent to the client.
    pub frames_sent: u64,
    /// Time from the handshake to the end of the stream.
    pub duration: Duration,
}

impl HostPipeline {
    /// Assembles a pipeline from its three stages.
    #[must_use]
    pub fn new(
        capturer: Box<dyn Capturer>,
        encoder: Box<dyn Encoder>,
        sender: Box<dyn MessageSender>,
    ) -> Self {
        Self {
            capturer,
            encoder,
            sender,
        }
    }

    /// Streams on the calling thread until the capture source ends.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] as soon as any stage fails; a client that
    /// disconnects surfaces as a transport error.
    pub fn run(mut self) -> Result<HostSummary, SessionError> {
        let started = Instant::now();
        self.sender.send(
            Message::Hello {
                version: PROTOCOL_VERSION,
            }
            .encode(),
        )?;
        tracing::info!(protocol_version = PROTOCOL_VERSION, "host stream started");

        let mut frames_sent = 0;
        while let Some(frame) = self.capturer.next_frame()? {
            let frame = self.encoder.encode(&frame)?;
            let packet = VideoPacket {
                sequence: frames_sent,
                frame,
            };
            self.sender.send(Message::Video(packet).encode())?;
            frames_sent += 1;
        }

        let summary = HostSummary {
            frames_sent,
            duration: started.elapsed(),
        };
        tracing::info!(frames_sent, "host stream finished");
        metrics::count("host.frames_sent", summary.frames_sent);
        metrics::duration("host.stream_duration", summary.duration);
        Ok(summary)
    }
}

impl std::fmt::Debug for HostPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostPipeline").finish_non_exhaustive()
    }
}

//! The sending side: capture, encode, send.

use std::time::{Duration, Instant};

use cast_capture::Capturer;
use cast_codec::Encoder;
use cast_core::metrics::{self, Unit};
use cast_proto::{Message, VideoPacket};
use cast_transport::Connection;

use crate::handshake::{self, Outcome};
use crate::progress::{PerSecond, Progress};
use crate::{SessionError, StopSignal, messaging};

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

    /// Streams on the calling thread until the capture source ends or `stop`
    /// is requested, then closes the connection in an orderly way.
    ///
    /// A frame captured while the connection is falling behind is skipped:
    /// the client is better served by the next frame arriving on time than
    /// by every frame arriving late.
    ///
    /// A requested stop takes effect before the next frame is captured.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] as soon as the handshake is rejected or any
    /// stage fails; a client that disconnects surfaces as a transport error.
    /// The client then sees the connection as lost.
    pub fn run(mut self, stop: &StopSignal) -> Result<HostSummary, SessionError> {
        let started = Instant::now();
        let mut frames_sent = 0;
        let mut frames_skipped = 0;

        let greeted = handshake::perform(&mut self.connection, handshake::PROTOCOL_LIMITS, stop)?;
        if greeted == Outcome::Greeted {
            tracing::info!("host stream started");
            let mut progress = Progress::starting_at(Instant::now());
            while !stop.is_requested()
                && let Some(frame) = self.capturer.next_frame()?
            {
                // Decided before encoding: later frames may depend on a
                // compressed frame, so it can no longer be left out.
                let rates = if self.connection.sender.is_congested() {
                    frames_skipped += 1;
                    progress.skipped(Instant::now())
                } else {
                    let frame = self.encoder.encode(&frame)?;
                    let message = Message::Video(VideoPacket {
                        sequence: frames_sent,
                        frame,
                    });
                    let bytes = messaging::send(self.connection.sender.as_mut(), &message)?;
                    frames_sent += 1;
                    progress.frame(bytes, Instant::now())
                };
                if let Some(rates) = rates {
                    report(rates);
                }
            }
        }
        self.connection.sender.close()?;

        let summary = HostSummary {
            frames_sent,
            frames_skipped,
            duration: started.elapsed(),
        };
        tracing::info!(frames_sent, frames_skipped, "host stream finished");
        metrics::count("host.frames_sent", summary.frames_sent);
        metrics::count("host.frames_skipped", summary.frames_skipped);
        metrics::duration("host.stream_duration", summary.duration);
        Ok(summary)
    }
}

fn report(rates: PerSecond) {
    rates.record("host");
    metrics::record("host.skipped", rates.skipped, Unit::FramesPerSecond);
}

impl std::fmt::Debug for HostPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostPipeline").finish_non_exhaustive()
    }
}

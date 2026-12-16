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
use cast_frame::Frame;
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
    /// Number of frames that arrived but were replaced by a newer one
    /// before the renderer was free to show them.
    pub frames_skipped: u64,
    /// Number of frames the host sent that never arrived, or arrived after
    /// a newer frame.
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

    /// Presents frames until the host closes the connection, the user
    /// closes what the renderer shows them on, or `stop` is requested.
    ///
    /// The renderer is used on the calling thread and no other, so a
    /// pipeline that shows a window runs on the thread the window belongs
    /// to.
    ///
    /// When the stream ends on this side, the connection is closed in an
    /// orderly way, so the host learns that the client left instead of
    /// waiting for a lost one.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the handshake is rejected, as soon as
    /// any stage fails, or when the connection is lost instead of closed.
    pub fn run(self, stop: &StopSignal) -> Result<ClientSummary, SessionError> {
        let started = Instant::now();
        let Self {
            connection,
            decoder,
            mut renderer,
        } = self;
        let reception = Reception {
            connection,
            decoder,
        };
        let frames = Latest::new();
        // Raised by the thread that presents when the other one has to end:
        // on a request from outside, a closed window or a failure.
        let leave = StopSignal::new();

        let (presented, received) = thread::scope(|threads| {
            let receiving = threads.spawn(|| {
                let _finished = Finished(&frames);
                reception.run(&frames, &leave)
            });

            let presented = present(renderer.as_mut(), &frames, stop, &leave);
            if presented.is_err() {
                leave.request();
            }
            let received = match receiving.join() {
                Ok(received) => received,
                Err(panic) => std::panic::resume_unwind(panic),
            };
            (presented, received)
        });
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

/// Presents every frame taken from `frames` until no more will come, and
/// returns how many there were.
///
/// Between frames it attends to the renderer, and raises `leave` once the
/// user has closed what the renderer shows them on, or `stop` was requested.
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
            leave.request();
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
    decoder: Box<dyn Decoder>,
}

impl Reception {
    /// Greets the host and leaves every frame of its stream in `frames`,
    /// until the host closes the connection or `stop` is requested. Returns
    /// how many frames were lost on the way.
    fn run(mut self, frames: &Latest<Frame>, stop: &StopSignal) -> Result<u64, SessionError> {
        let mut lost = 0;

        let greeted = handshake::perform(&mut self.connection, handshake::PROTOCOL_LIMITS, stop)?;
        let ending = match greeted {
            Outcome::Greeted => {
                tracing::info!("client stream started");
                self.receive(frames, stop, &mut lost)?
            }
            Outcome::Stopped => Ending::Stopped,
        };
        if ending == Ending::Stopped {
            self.connection.sender.close()?;
        }
        Ok(lost)
    }

    /// Leaves the frames that arrive in `frames` until the stream ends, and
    /// says how it ended.
    fn receive(
        &mut self,
        frames: &Latest<Frame>,
        stop: &StopSignal,
        lost: &mut u64,
    ) -> Result<Ending, SessionError> {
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
            // A frame older than one already decoded would move the picture
            // backwards. It was counted as lost when it was skipped.
            if packet.sequence < next_sequence {
                continue;
            }
            *lost += packet.sequence - next_sequence;
            next_sequence = packet.sequence.saturating_add(1);

            frames.put(self.decode(&packet)?);
            if let Some(rates) = progress.frame(len, Instant::now()) {
                rates.record("client");
            }
        }
    }

    fn decode(&mut self, packet: &VideoPacket) -> Result<Frame, SessionError> {
        Ok(self.decoder.decode(&packet.frame)?)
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

/// How the stream of a client came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The host closed the connection: the stream is over.
    ClosedByHost,
    /// A stop was requested on this side.
    Stopped,
}

impl std::fmt::Debug for ClientPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientPipeline").finish_non_exhaustive()
    }
}

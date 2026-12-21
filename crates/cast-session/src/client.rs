//! The receiving side: receive, decode, present.
//!
//! A client runs on two threads. The one that calls [`ClientPipeline::run`]
//! presents, because a window belongs to the thread that made it. The other
//! receives and decodes, and leaves each frame where the first one finds
//! it. Only the newest frame waits there: one that was not shown before the
//! next arrived is no longer worth showing.
//!
//! Both threads measure what they see of the stream. Once a second the one
//! that presents says how the stream went: in the metrics, in a line of the
//! log and in the caption of the renderer.

mod awaiting;
mod backlog;
mod continuity;
mod journey;
mod reception;
mod reorder;
mod report;

use std::thread;
use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_core::metrics;
use cast_frame::Frame;
use cast_render::{Renderer, SurfaceState};
use cast_transport::{Connection, ReceiveLimits};

use self::awaiting::Awaiting;
use self::journey::Journey;
use self::reception::Reception;
use self::report::Meter;
use crate::latest::{Latest, Taken};
use crate::{SessionError, StopSignal, measure, messaging};

/// How long the renderer goes unattended while no frame arrives. Short
/// enough for a window to answer its user without a delay that is felt.
const ATTEND_INTERVAL: Duration = Duration::from_millis(10);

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
        let reception = Reception::new(connection, decoders);
        let frames = Latest::new();
        let meter = Meter::starting_at(started);
        // Raised by the thread that presents when the other one has to end:
        // on a request from outside, a closed window or a failure.
        let leave = StopSignal::new();

        let (presented, received) = thread::scope(|threads| {
            let receiving = thread::Builder::new()
                .name("cast-receive".to_owned())
                .spawn_scoped(threads, || {
                    let _finished = Finished(&frames);
                    reception.run(&frames, &meter, &leave)
                })
                .map_err(SessionError::Thread)?;

            // However this thread stops presenting, the other one must not
            // be left running: the scope waits for it.
            let presented = {
                let _left = Leaving(&leave);
                let presented = present(renderer.as_mut(), &frames, &meter, stop, &leave);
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
        let tally = received?;

        let summary = ClientSummary {
            frames_presented,
            frames_skipped: frames.replaced().saturating_add(tally.skipped),
            frames_lost: tally.lost,
            latency: meter.latency(),
            duration: started.elapsed(),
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
        Ok(summary)
    }
}

impl std::fmt::Debug for ClientPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientPipeline").finish_non_exhaustive()
    }
}

/// A picture that is ready to be shown.
struct Ready {
    frame: Frame,
    /// How its frame got here, if the decoder said which frame it is of.
    journey: Option<Journey>,
}

/// Presents every frame taken from `frames` and returns how many there
/// were. It ends when no more frames will come, when the user closes what
/// the renderer shows them on, or when `stop` is requested.
///
/// Between frames it attends to the renderer, and once a second it reports
/// what `meter` measured. A frame is measured once the renderer says when
/// it reached the screen, or that it does not know.
fn present(
    renderer: &mut dyn Renderer,
    frames: &Latest<Ready>,
    meter: &Meter,
    stop: &StopSignal,
    leave: &StopSignal,
) -> Result<u64, SessionError> {
    let measured = |stages| meter.presented(stages);
    let mut presented = 0;
    let mut awaiting = Awaiting::default();
    loop {
        awaiting.learn(renderer.on_screen(), measured);
        let closed = renderer.attend()? == SurfaceState::Closed;
        if closed || stop.is_requested() {
            // Told now, so that the connection starts to close while this
            // thread lets go of the renderer.
            leave.request();
            break;
        }
        if let Some(report) = meter.report_if_due(frames.replaced(), Instant::now()) {
            // A stream that stands still says so to whoever looks at it,
            // and leaves the log alone.
            if !report.is_still() {
                report.publish();
            }
            renderer.caption(&report.to_string())?;
        }

        match frames.take(ATTEND_INTERVAL) {
            Taken::Value(ready) => {
                renderer.present(&ready.frame)?;
                presented += 1;
                awaiting.presented(presented, Instant::now(), ready.journey, measured);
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
    Ok(presented)
}

/// Says that no more frames will come when the thread that leaves them
/// ends, however it ends: the one that takes them must not wait for it.
struct Finished<'a>(&'a Latest<Ready>);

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

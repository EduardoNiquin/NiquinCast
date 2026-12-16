//! End-to-end checks: host and client pipelines connected in process.
//!
//! Where only one pipeline is under test, the test itself plays the other
//! side through the raw connection.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use cast_capture::backend::synthetic::SyntheticCapturer;
use cast_capture::{CaptureError, Capturer};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_frame::{Codec, EncodedFrame, Frame};
use cast_proto::{Message, PROTOCOL_VERSION, VideoPacket};
use cast_render::Renderer;
use cast_render::backend::null::NullRenderer;
use cast_session::{
    ClientPipeline, ClientSummary, HostPipeline, HostSummary, SessionError, StopSignal,
};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery, TransportError};

use crate::common::{
    RecordingRenderer, assert_presented, eventually, in_background, messages_until_the_close,
    next_message, synthetic_capturer, synthetic_host, video_message,
};

const FRAME_COUNT: u64 = 5;
/// Room for a whole stream and its greeting and close, so that the
/// connection never looks congested to the host.
const ROOMY: NonZeroUsize = NonZeroUsize::new(16).unwrap();
/// Fills up after a greeting and two frames.
const CRAMPED: NonZeroUsize = NonZeroUsize::new(3).unwrap();

/// How the side played by the test leaves the connection.
#[derive(Clone, Copy)]
enum Ending {
    /// With an orderly close.
    Closes,
    /// Without a word, as a crashed process would.
    Vanishes,
}

/// Queues `messages` on `peer` and ends its sending half as `ending` says.
///
/// Returns the receiving half, which must stay alive while the pipeline under
/// test runs so that it has somebody to greet.
fn script(peer: Connection, messages: &[Vec<u8>], ending: Ending) -> impl Sized {
    let Connection {
        mut sender,
        receiver,
    } = peer;
    for message in messages {
        sender.send(Delivery::Reliable, message.clone()).unwrap();
    }
    if matches!(ending, Ending::Closes) {
        sender.close().unwrap();
    }
    receiver
}

/// Room for every scripted message and the close that follows them.
fn capacity_for(messages: &[Vec<u8>]) -> NonZeroUsize {
    NonZeroUsize::MIN.saturating_add(messages.len())
}

/// Runs a client against a host that sends `messages` and ends as told.
fn client_outcome_with(
    renderer: Box<dyn Renderer>,
    messages: &[Vec<u8>],
    ending: Ending,
) -> Result<ClientSummary, SessionError> {
    let (host, client) = loopback::pair(capacity_for(messages));
    let _host = script(host, messages, ending);
    ClientPipeline::new(client, Box::new(RawDecoder), renderer).run(&StopSignal::new())
}

fn client_outcome(messages: &[Vec<u8>]) -> Result<ClientSummary, SessionError> {
    client_outcome_with(Box::new(NullRenderer), messages, Ending::Closes)
}

/// Runs a synthetic host against a client that sends `messages` and ends as
/// told.
fn host_outcome(messages: &[Vec<u8>], ending: Ending) -> Result<HostSummary, SessionError> {
    // Nobody reads what the host sends, so it all has to fit.
    let (host, client) = loopback::pair(ROOMY);
    let _client = script(client, messages, ending);
    synthetic_host(host, Some(FRAME_COUNT)).run(&StopSignal::new())
}

fn hello(version: u16) -> Vec<u8> {
    Message::Hello { version }.encode()
}

fn greeting() -> Vec<u8> {
    hello(PROTOCOL_VERSION)
}

/// The sequence numbers of `messages`, which must all be video.
fn video_sequences(messages: &[Message]) -> Vec<u64> {
    messages
        .iter()
        .map(|message| match message {
            Message::Video(packet) => packet.sequence,
            other @ Message::Hello { .. } => {
                panic!("unexpected `{}` message in the stream", other.kind())
            }
        })
        .collect()
}

/// A capturer that tells the test when its source has ended.
struct SignalsEnd {
    inner: SyntheticCapturer,
    ended: mpsc::Sender<()>,
}

impl Capturer for SignalsEnd {
    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError> {
        let frame = self.inner.next_frame()?;
        if frame.is_none() {
            // Nobody is waiting if the test has already failed.
            let _ = self.ended.send(());
        }
        Ok(frame)
    }
}

/// A video message whose payload no decoder accepts.
fn undecodable_video() -> Vec<u8> {
    let pts = Duration::ZERO;
    let frame = EncodedFrame {
        codec: Codec::Raw,
        keyframe: true,
        pts,
        data: vec![0xFF],
    };
    Message::Video(VideoPacket { sequence: 0, frame }).encode()
}

#[test]
fn every_frame_reaches_the_renderer_intact_and_in_order() {
    let (host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let client = ClientPipeline::new(client, Box::new(RawDecoder), Box::new(renderer));

    let host =
        thread::spawn(move || synthetic_host(host, Some(FRAME_COUNT)).run(&StopSignal::new()));
    let client_summary = client.run(&StopSignal::new()).unwrap();
    let host_summary = host.join().unwrap().unwrap();

    assert_eq!(
        (host_summary.frames_sent, host_summary.frames_skipped),
        (FRAME_COUNT, 0)
    );
    assert_eq!(client_summary.frames_presented, FRAME_COUNT);
    assert_eq!(client_summary.frames_lost, 0);
    assert_presented(&presented.lock().unwrap(), &[0, 1, 2, 3, 4]);
}

#[test]
fn host_greets_then_sends_frames_numbered_from_zero_and_closes() {
    let (host, mut client) = loopback::pair(ROOMY);
    let host =
        thread::spawn(move || synthetic_host(host, Some(FRAME_COUNT)).run(&StopSignal::new()));

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    let messages = messages_until_the_close(&mut client);
    host.join().unwrap().unwrap();

    assert_eq!(
        messages[0],
        Message::Hello {
            version: PROTOCOL_VERSION
        }
    );
    assert_eq!(
        video_sequences(&messages[1..]),
        (0..FRAME_COUNT).collect::<Vec<_>>()
    );
}

#[test]
fn host_serves_a_client_that_greets() {
    let summary = host_outcome(&[greeting()], Ending::Closes).unwrap();

    assert_eq!(summary.frames_sent, FRAME_COUNT);
}

#[test]
fn host_rejects_a_client_with_another_protocol_version() {
    let theirs = PROTOCOL_VERSION + 1;

    let error = host_outcome(&[hello(theirs)], Ending::Closes).unwrap_err();

    assert!(matches!(
        error,
        SessionError::IncompatibleVersion { ours: PROTOCOL_VERSION, theirs: version } if version == theirs
    ));
}

#[test]
fn host_does_not_stream_to_a_client_that_never_greets() {
    let error = host_outcome(&[], Ending::Closes).unwrap_err();

    assert!(matches!(error, SessionError::ClosedBeforeHandshake));
}

#[test]
fn host_skips_frames_while_the_client_falls_behind() {
    const CAPTURED: u64 = 50;
    let (host, mut client) = loopback::pair(CRAMPED);
    let (ended, source_ended) = mpsc::channel();
    let capturer = SignalsEnd {
        inner: synthetic_capturer(Some(CAPTURED)),
        ended,
    };
    let pipeline = HostPipeline::new(Box::new(capturer), Box::new(RawEncoder), host);

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    let host = thread::spawn(move || pipeline.run(&StopSignal::new()));
    // The client takes nothing until the host has gone through every frame.
    // A host that waits for room instead of skipping never gets there.
    source_ended
        .recv_timeout(Duration::from_secs(10))
        .expect("the host is stuck behind a client that reads nothing");
    let messages = messages_until_the_close(&mut client);
    let summary = host.join().unwrap().unwrap();

    // Two frames fit behind the greeting; the host never waited to send more.
    assert_eq!(
        (summary.frames_sent, summary.frames_skipped),
        (2, CAPTURED - 2)
    );
    // The frames that were sent are numbered without gaps, so the client
    // does not mistake the skipped ones for lost ones.
    assert_eq!(video_sequences(&messages[1..]), [0, 1]);
}

#[test]
fn host_stops_when_the_client_disconnects_mid_stream() {
    let (host, mut client) = loopback::pair(CRAMPED);
    let host = thread::spawn(move || synthetic_host(host, None).run(&StopSignal::new()));

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Once a frame has arrived the host is past the greeting and streaming.
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    assert!(matches!(next_message(&mut client), Some(Message::Video(_))));
    drop(client);

    assert!(matches!(
        host.join().unwrap(),
        Err(SessionError::Transport(_))
    ));
}

#[test]
fn client_accepts_a_stream_without_frames() {
    let summary = client_outcome(&[greeting()]).unwrap();

    assert_eq!((summary.frames_presented, summary.frames_lost), (0, 0));
}

#[test]
fn client_rejects_a_host_with_another_protocol_version() {
    let theirs = PROTOCOL_VERSION + 1;

    let error = client_outcome(&[hello(theirs)]).unwrap_err();

    assert!(matches!(
        error,
        SessionError::IncompatibleVersion { ours: PROTOCOL_VERSION, theirs: version } if version == theirs
    ));
}

#[test]
fn client_rejects_a_host_that_hangs_up_without_a_greeting() {
    let error = client_outcome(&[]).unwrap_err();

    assert!(matches!(error, SessionError::ClosedBeforeHandshake));
}

#[test]
fn client_discards_video_that_overtakes_the_greeting() {
    // Were the early frame not discarded, decoding it would fail the session.
    let summary = client_outcome(&[undecodable_video(), greeting()]).unwrap();

    assert_eq!(summary.frames_presented, 0);
}

#[test]
fn client_rejects_a_second_greeting() {
    let error = client_outcome(&[greeting(), greeting()]).unwrap_err();

    assert!(matches!(error, SessionError::UnexpectedMessage("hello")));
}

#[test]
fn client_rejects_bytes_that_are_not_a_message() {
    let error = client_outcome(&[b"GET / HTTP/1.1".to_vec()]).unwrap_err();

    assert!(matches!(error, SessionError::Protocol(_)));
}

#[test]
fn client_stops_on_a_frame_it_cannot_decode() {
    let error = client_outcome(&[greeting(), undecodable_video()]).unwrap_err();

    assert!(matches!(error, SessionError::Codec(_)));
}

#[test]
fn client_counts_the_frames_that_never_arrive() {
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let messages = [
        greeting(),
        video_message(0),
        video_message(3),
        video_message(4),
    ];

    let summary = client_outcome_with(Box::new(renderer), &messages, Ending::Closes).unwrap();

    assert_eq!((summary.frames_presented, summary.frames_lost), (3, 2));
    assert_presented(&presented.lock().unwrap(), &[0, 3, 4]);
}

#[test]
fn client_never_presents_a_frame_older_than_the_last_one() {
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let messages = [
        greeting(),
        video_message(0),
        video_message(2),
        video_message(1),
        video_message(3),
    ];

    let summary = client_outcome_with(Box::new(renderer), &messages, Ending::Closes).unwrap();

    assert_eq!((summary.frames_presented, summary.frames_lost), (3, 1));
    assert_presented(&presented.lock().unwrap(), &[0, 2, 3]);
}

#[test]
fn client_reports_a_host_that_vanishes_as_a_lost_connection() {
    let messages = [greeting(), video_message(0)];

    let error =
        client_outcome_with(Box::new(NullRenderer), &messages, Ending::Vanishes).unwrap_err();

    assert!(matches!(
        error,
        SessionError::Transport(TransportError::Lost(_))
    ));
}

#[test]
fn a_stopped_host_ends_its_stream_with_an_orderly_close() {
    let (host, mut client) = loopback::pair(ROOMY);
    let stop = StopSignal::new();
    let host = in_background({
        let stop = stop.clone();
        // A source without an end: only the stop can end this stream.
        move || synthetic_host(host, None).run(&stop)
    });

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Once a frame has arrived the host is past the greeting and streaming.
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    assert!(matches!(next_message(&mut client), Some(Message::Video(_))));
    stop.request();
    // The frames already on their way, then the close.
    messages_until_the_close(&mut client);

    let summary = host.finished().unwrap();
    assert!(summary.frames_sent >= 1);
}

#[test]
fn a_host_stopped_before_its_client_greets_closes_without_streaming() {
    let (host, mut client) = loopback::pair(ROOMY);
    let stop = StopSignal::new();
    stop.request();

    let summary = synthetic_host(host, None).run(&stop).unwrap();

    assert_eq!((summary.frames_sent, summary.frames_skipped), (0, 0));
    let messages = messages_until_the_close(&mut client);
    assert!(
        matches!(messages[..], [Message::Hello { .. }]),
        "the client received {messages:?}"
    );
}

#[test]
fn a_stopped_client_leaves_with_an_orderly_close_while_nothing_arrives() {
    let (mut host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let stop = StopSignal::new();
    let client = in_background({
        let stop = stop.clone();
        move || ClientPipeline::new(client, Box::new(RawDecoder), Box::new(renderer)).run(&stop)
    });

    for message in [greeting(), video_message(0)] {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }
    // With the frame on screen the client is past the greeting, waiting for
    // a host that sends nothing more and does not leave either.
    assert!(
        eventually(|| presented.lock().unwrap().len() == 1),
        "the client never presented the frame"
    );
    stop.request();

    let summary = client.finished().unwrap();
    assert_eq!((summary.frames_presented, summary.frames_lost), (1, 0));
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    assert_eq!(next_message(&mut host), None, "the client did not close");
}

#[test]
fn a_client_stopped_while_it_waits_for_the_greeting_leaves_too() {
    let (mut host, client) = loopback::pair(ROOMY);
    let stop = StopSignal::new();
    let client = in_background({
        let stop = stop.clone();
        move || ClientPipeline::new(client, Box::new(RawDecoder), Box::new(NullRenderer)).run(&stop)
    });

    // The client has greeted and now waits for a host that never does.
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    stop.request();

    let summary = client.finished().unwrap();
    assert_eq!(summary.frames_presented, 0);
    assert_eq!(next_message(&mut host), None, "the client did not close");
}

#[test]
fn a_client_is_stopped_even_while_frames_keep_arriving() {
    let (host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let stop = StopSignal::new();
    let client = in_background({
        let stop = stop.clone();
        move || ClientPipeline::new(client, Box::new(RawDecoder), Box::new(renderer)).run(&stop)
    });
    // A source without an end, which never leaves the client waiting long.
    let host = in_background(move || synthetic_host(host, None).run(&StopSignal::new()));

    assert!(
        eventually(|| presented.lock().unwrap().len() >= 3),
        "the stream never started"
    );
    stop.request();

    let summary = client.finished().unwrap();
    assert!(summary.frames_presented >= 3);
    // The host ends as well, now that nobody takes its frames.
    let _ = host.finished();
}

#[test]
fn a_connection_that_is_idle_for_long_is_not_a_failure() {
    let (mut host, client) = loopback::pair(ROOMY);
    let client = in_background(move || {
        ClientPipeline::new(client, Box::new(RawDecoder), Box::new(NullRenderer))
            .run(&StopSignal::new())
    });

    host.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Several times longer than the client waits before it looks at its
    // stop signal: running out of that time must not end the stream.
    thread::sleep(Duration::from_millis(300));
    host.sender
        .send(Delivery::Reliable, video_message(0))
        .unwrap();
    host.sender.close().unwrap();

    let summary = client.finished().unwrap();
    assert_eq!((summary.frames_presented, summary.frames_lost), (1, 0));
}

//! End-to-end checks: a host and a client pipeline connected in process.

// Clippy only exempts `#[test]` functions, not their helpers.
#![allow(clippy::unwrap_used)]

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::thread;

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig, test_pattern};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_frame::{Frame, PixelFormat, Size};
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_render::backend::null::NullRenderer;
use cast_render::{RenderError, Renderer};
use cast_session::{ClientPipeline, HostPipeline, SessionError};
use cast_transport::MessageSender;
use cast_transport::backend::loopback::{self, LoopbackReceiver};

const SIZE: Size = Size::new(16, 9);
const FRAME_COUNT: u64 = 5;
/// Small enough to make the host wait for the client.
const QUEUE_CAPACITY: usize = 2;

/// Keeps every presented frame so the test can inspect it afterwards.
#[derive(Default)]
struct RecordingRenderer {
    frames: Arc<Mutex<Vec<Frame>>>,
}

impl Renderer for RecordingRenderer {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        self.frames.lock().unwrap().push(frame.clone());
        Ok(())
    }
}

fn synthetic_host(sender: impl MessageSender + 'static) -> HostPipeline {
    let config = SyntheticConfig {
        size: SIZE,
        // A high rate keeps the paced test fast.
        frame_rate: NonZeroU32::new(1000).unwrap(),
        frame_limit: Some(FRAME_COUNT),
    };
    let capturer = SyntheticCapturer::new(config).unwrap();
    HostPipeline::new(Box::new(capturer), Box::new(RawEncoder), Box::new(sender))
}

fn headless_client(receiver: LoopbackReceiver) -> ClientPipeline {
    ClientPipeline::new(
        Box::new(receiver),
        Box::new(RawDecoder),
        Box::new(NullRenderer),
    )
}

#[test]
fn every_frame_reaches_the_renderer_intact_and_in_order() {
    let (sender, receiver) = loopback::channel(QUEUE_CAPACITY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.frames);
    let client = ClientPipeline::new(Box::new(receiver), Box::new(RawDecoder), Box::new(renderer));

    let host = thread::spawn(move || synthetic_host(sender).run());
    let client_summary = client.run().unwrap();
    let host_summary = host.join().unwrap().unwrap();

    assert_eq!(host_summary.frames_sent, FRAME_COUNT);
    assert_eq!(client_summary.frames_presented, FRAME_COUNT);

    let presented = presented.lock().unwrap();
    let mut previous_pts = None;
    for (index, frame) in (0..FRAME_COUNT).zip(presented.iter()) {
        let expected = test_pattern(SIZE, index);
        assert_eq!(
            *frame,
            Frame::from_packed(SIZE, PixelFormat::Bgra8, expected, frame.pts()).unwrap(),
            "frame {index} was altered in transit"
        );
        assert!(
            previous_pts < Some(frame.pts()),
            "frame {index} is out of order"
        );
        previous_pts = Some(frame.pts());
    }
    assert_eq!(presented.len(), usize::try_from(FRAME_COUNT).unwrap());
}

#[test]
fn client_rejects_a_host_with_another_protocol_version() {
    let (mut sender, receiver) = loopback::channel(QUEUE_CAPACITY);
    let theirs = PROTOCOL_VERSION + 1;
    sender
        .send(Message::Hello { version: theirs }.encode())
        .unwrap();

    let error = headless_client(receiver).run().unwrap_err();

    assert!(matches!(
        error,
        SessionError::IncompatibleVersion { ours: PROTOCOL_VERSION, theirs: version } if version == theirs
    ));
}

#[test]
fn client_rejects_a_host_that_skips_the_handshake() {
    let (sender, receiver) = loopback::channel(QUEUE_CAPACITY);
    drop(sender);

    let error = headless_client(receiver).run().unwrap_err();

    assert!(matches!(error, SessionError::ClosedBeforeHandshake));
}

#[test]
fn client_rejects_bytes_that_are_not_a_message() {
    let (mut sender, receiver) = loopback::channel(QUEUE_CAPACITY);
    sender.send(b"GET / HTTP/1.1".to_vec()).unwrap();

    let error = headless_client(receiver).run().unwrap_err();

    assert!(matches!(error, SessionError::Protocol(_)));
}

#[test]
fn host_stops_when_the_client_disconnects() {
    let (sender, receiver) = loopback::channel(QUEUE_CAPACITY);
    drop(receiver);

    let error = synthetic_host(sender).run().unwrap_err();

    assert!(matches!(error, SessionError::Transport(_)));
}

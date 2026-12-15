//! End-to-end checks: a host and a client pipeline connected in process.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig, test_pattern};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_frame::{Codec, EncodedFrame, Frame, FrameBuffer, Size};
use cast_proto::{Message, PROTOCOL_VERSION, VideoPacket};
use cast_render::backend::null::NullRenderer;
use cast_render::{RenderError, Renderer};
use cast_session::{ClientPipeline, ClientSummary, HostPipeline, SessionError};
use cast_transport::backend::loopback;
use cast_transport::{MessageReceiver, MessageSender};

const SIZE: Size = Size::new(16, 9);
/// High enough to keep the paced tests fast; one frame per millisecond.
const FRAME_RATE: NonZeroU32 = NonZeroU32::new(1000).unwrap();
const FRAME_COUNT: u64 = 5;
/// Small enough to make the host wait for the client.
const QUEUE_CAPACITY: usize = 2;

/// What the renderer was asked to present, copied out of the frame.
struct Presented {
    size: Size,
    pts: Duration,
    pixels: Vec<u8>,
}

/// Keeps every presented frame so the test can inspect it afterwards.
#[derive(Default)]
struct RecordingRenderer {
    presented: Arc<Mutex<Vec<Presented>>>,
}

impl Renderer for RecordingRenderer {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        let FrameBuffer::Cpu(buffer) = frame.buffer();
        let pixels = buffer.rows().flatten().copied().collect();
        let presented = Presented {
            size: frame.size(),
            pts: frame.pts(),
            pixels,
        };
        self.presented.lock().unwrap().push(presented);
        Ok(())
    }
}

fn synthetic_host(sender: impl MessageSender + 'static, frame_limit: Option<u64>) -> HostPipeline {
    let config = SyntheticConfig {
        size: SIZE,
        frame_rate: FRAME_RATE,
        frame_limit,
    };
    let capturer = SyntheticCapturer::new(config).unwrap();
    HostPipeline::new(Box::new(capturer), Box::new(RawEncoder), Box::new(sender))
}

/// Runs a headless client against a host that sends `messages` and hangs up.
///
/// Hanging up matters: a client that wrongly accepts the messages then ends
/// with `Ok` and fails the assertion, instead of waiting forever for more.
fn client_outcome(messages: &[Vec<u8>]) -> Result<ClientSummary, SessionError> {
    let (mut sender, receiver) = loopback::channel(messages.len());
    for message in messages {
        sender.send(message.clone()).unwrap();
    }
    drop(sender);

    ClientPipeline::new(
        Box::new(receiver),
        Box::new(RawDecoder),
        Box::new(NullRenderer),
    )
    .run()
}

fn hello(version: u16) -> Vec<u8> {
    Message::Hello { version }.encode()
}

fn video(data: Vec<u8>) -> Vec<u8> {
    let frame = EncodedFrame {
        codec: Codec::Raw,
        keyframe: true,
        pts: Duration::ZERO,
        data,
    };
    Message::Video(VideoPacket { sequence: 0, frame }).encode()
}

#[test]
fn every_frame_reaches_the_renderer_intact_and_in_order() {
    let (sender, receiver) = loopback::channel(QUEUE_CAPACITY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let client = ClientPipeline::new(Box::new(receiver), Box::new(RawDecoder), Box::new(renderer));

    let host = thread::spawn(move || synthetic_host(sender, Some(FRAME_COUNT)).run());
    let client_summary = client.run().unwrap();
    let host_summary = host.join().unwrap().unwrap();

    assert_eq!(host_summary.frames_sent, FRAME_COUNT);
    assert_eq!(client_summary.frames_presented, FRAME_COUNT);

    let presented = presented.lock().unwrap();
    assert_eq!(presented.len(), usize::try_from(FRAME_COUNT).unwrap());
    for (index, frame) in (0..FRAME_COUNT).zip(presented.iter()) {
        assert_eq!(frame.size, SIZE, "frame {index} changed size");
        assert_eq!(
            frame.pts,
            Duration::from_millis(index),
            "frame {index} is out of order"
        );
        assert_eq!(
            frame.pixels,
            test_pattern(SIZE, index),
            "frame {index} was altered"
        );
    }
}

#[test]
fn host_sends_a_greeting_followed_by_frames_numbered_from_zero() {
    let (sender, mut receiver) = loopback::channel(QUEUE_CAPACITY);
    let host = thread::spawn(move || synthetic_host(sender, Some(FRAME_COUNT)).run());

    let mut messages = Vec::new();
    while let Some(bytes) = receiver.recv().unwrap() {
        messages.push(Message::decode(&bytes).unwrap());
    }
    host.join().unwrap().unwrap();

    assert_eq!(
        messages[0],
        Message::Hello {
            version: PROTOCOL_VERSION
        }
    );
    let sequences: Vec<u64> = messages[1..]
        .iter()
        .map(|message| match message {
            Message::Video(packet) => packet.sequence,
            other @ Message::Hello { .. } => {
                panic!("unexpected `{}` message in the stream", other.kind())
            }
        })
        .collect();
    assert_eq!(sequences, (0..FRAME_COUNT).collect::<Vec<_>>());
}

#[test]
fn host_stops_when_the_client_disconnects_mid_stream() {
    let (sender, mut receiver) = loopback::channel(QUEUE_CAPACITY);
    let host = thread::spawn(move || synthetic_host(sender, None).run());

    // Once a frame has arrived the host is past the greeting and streaming.
    assert!(matches!(
        Message::decode(&receiver.recv().unwrap().unwrap()),
        Ok(Message::Hello { .. })
    ));
    assert!(matches!(
        Message::decode(&receiver.recv().unwrap().unwrap()),
        Ok(Message::Video(_))
    ));
    drop(receiver);

    assert!(matches!(
        host.join().unwrap(),
        Err(SessionError::Transport(_))
    ));
}

#[test]
fn client_accepts_a_stream_without_frames() {
    let summary = client_outcome(&[hello(PROTOCOL_VERSION)]).unwrap();

    assert_eq!(summary.frames_presented, 0);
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
fn client_rejects_a_host_that_sends_video_before_its_greeting() {
    let error = client_outcome(&[video(Vec::new())]).unwrap_err();

    assert!(matches!(error, SessionError::UnexpectedMessage("video")));
}

#[test]
fn client_rejects_a_second_greeting() {
    let greeting = hello(PROTOCOL_VERSION);

    let error = client_outcome(&[greeting.clone(), greeting]).unwrap_err();

    assert!(matches!(error, SessionError::UnexpectedMessage("hello")));
}

#[test]
fn client_rejects_bytes_that_are_not_a_message() {
    let error = client_outcome(&[b"GET / HTTP/1.1".to_vec()]).unwrap_err();

    assert!(matches!(error, SessionError::Protocol(_)));
}

#[test]
fn client_stops_on_a_frame_it_cannot_decode() {
    let error = client_outcome(&[hello(PROTOCOL_VERSION), video(vec![0xFF])]).unwrap_err();

    assert!(matches!(error, SessionError::Codec(_)));
}

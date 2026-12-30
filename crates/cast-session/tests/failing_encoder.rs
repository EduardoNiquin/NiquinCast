//! A host whose encoder fails in the middle of a stream.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cast_codec::{CodecError, Encoder, Target};
use cast_frame::{Codec, EncodedFrame, Frame};
use cast_proto::{Message, PROTOCOL_VERSION, VideoPacket};
use cast_session::{HostPipeline, HostSummary, SessionError};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery};

use crate::common::{
    Background, messages_until_the_close, next_message, start_host, synthetic_capturer,
};

const ROOMY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// An encoder that fails at some of the frames it is given, and forgets then
/// what it made before.
#[derive(Default)]
struct Fails {
    /// The first and the last that it fails at, counted from 0.
    at: (u32, u32),
    given: Arc<AtomicU32>,
    /// When the frames it failed at were captured.
    failed: Arc<Mutex<Vec<Duration>>>,
    keyframe_wanted: bool,
}

impl Encoder for Fails {
    fn codec(&self) -> Codec {
        Codec::Hevc
    }

    fn request_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        let keyframe = std::mem::take(&mut self.keyframe_wanted);
        let given = self.given.fetch_add(1, Ordering::SeqCst);
        if (self.at.0..=self.at.1).contains(&given) {
            self.failed.lock().unwrap().push(frame.pts());
            return Err(CodecError::Backend("the driver was restarted".into()));
        }
        Ok(EncodedFrame {
            codec: Codec::Hevc,
            keyframe,
            pts: frame.pts(),
            data: vec![0; 16].into(),
        })
    }

    fn can_refine(&self) -> bool {
        false
    }

    fn target(&self) -> Option<Target> {
        None
    }

    fn retarget(&mut self, _target: Target) {}
}

/// A host that sends `frames` frames through `encoder`, and its client, which
/// has greeted it.
fn streaming(
    encoder: Fails,
    frames: u64,
) -> (Background<Result<HostSummary, SessionError>>, Connection) {
    let (connection, mut client) = loopback::pair(ROOMY);
    let capturer = Box::new(synthetic_capturer(Some(frames)));
    let host = start_host(HostPipeline::new(
        capturer,
        vec![Box::new(encoder)],
        connection,
    ));
    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Hevc],
        window: None,
    };
    let sender = &mut client.sender;
    sender.send(Delivery::Reliable, hello.encode()).unwrap();
    (host, client)
}

fn frames_until_the_close(client: &mut Connection) -> Vec<VideoPacket> {
    let messages = messages_until_the_close(client).into_iter();
    messages
        .filter_map(|message| match message {
            Message::Video(packet) => Some(packet),
            _ => None,
        })
        .collect()
}

#[test]
fn a_stream_goes_on_with_a_keyframe_after_its_encoder_failed() {
    let encoder = Fails {
        at: (5, 6),
        ..Fails::default()
    };
    let failed = Arc::clone(&encoder.failed);
    let (host, mut client) = streaming(encoder, 1_000);

    let frames = frames_until_the_close(&mut client);

    host.finished().unwrap();
    let failed = failed.lock().unwrap().clone();
    assert_eq!(failed.len(), 2);
    let keyframes: Vec<_> = frames.iter().filter(|each| each.frame.keyframe).collect();
    assert_eq!(keyframes.len(), 2);
    // The numbers have no gap: nothing that was sent is missing.
    let numbers: Vec<_> = frames.iter().map(|each| each.sequence).collect();
    assert_eq!(numbers, (0..numbers.len() as u64).collect::<Vec<_>>());
    let after = keyframes[1];
    assert_eq!((after.sequence, after.independent_from), (5, 0));
    // It was not tried without a pause.
    assert!(after.frame.pts >= failed[0] + Duration::from_millis(400));
    assert!(numbers.len() > 20, "it went on: {numbers:?}");
}

#[test]
fn an_encoder_that_fails_at_the_first_frame_ends_the_stream() {
    let encoder = Fails {
        at: (0, u32::MAX),
        ..Fails::default()
    };
    let given = Arc::clone(&encoder.given);
    let (host, mut client) = streaming(encoder, 1_000);

    let mut said = std::iter::from_fn(|| next_message(&mut client));
    assert!(said.any(|message| matches!(message, Message::Refused(_))));
    // The host waits for it to hang up.
    drop(client);
    let ended = host.finished();

    assert!(matches!(ended, Err(SessionError::Codec(_))), "{ended:?}");
    assert_eq!(given.load(Ordering::SeqCst), 1);
}

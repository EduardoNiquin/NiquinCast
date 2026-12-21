//! A host whose source may put its pictures on the graphics card: the
//! source is told to keep them in memory when the encoder of the stream
//! takes none there (ADR 0031).

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::SyntheticCapturer;
use cast_capture::{CaptureError, Captured, Capturer};
use cast_codec::backend::raw::RawEncoder;
use cast_codec::{CodecError, Encoder, Target};
use cast_frame::{Codec, EncodedFrame, Frame};
use cast_render::backend::null::NullRenderer;
use cast_session::HostPipeline;
use cast_transport::backend::loopback;

use crate::common::{start_client, start_host, synthetic_capturer};

/// Room for a short stream, so that the connection never looks congested.
const ROOMY: NonZeroUsize = NonZeroUsize::new(16).unwrap();

/// What a source was asked, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// For a frame.
    Frame,
    /// To keep its pictures in memory.
    Memory,
}

/// The test pattern, from a source that notes what it is asked.
struct Recording {
    pattern: SyntheticCapturer,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Capturer for Recording {
    fn epoch(&self) -> Instant {
        self.pattern.epoch()
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.asked.lock().unwrap().push(Asked::Frame);
        self.pattern.next_frame(timeout)
    }

    fn keep_to_memory(&mut self) {
        self.asked.lock().unwrap().push(Asked::Memory);
    }
}

/// The raw codec, as an encoder that takes pictures on the card would be:
/// NVENC given the card it encodes on.
struct TakesThemOnTheCard(RawEncoder);

impl Encoder for TakesThemOnTheCard {
    fn codec(&self) -> Codec {
        self.0.codec()
    }

    fn request_keyframe(&mut self) {
        self.0.request_keyframe();
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        self.0.encode(frame)
    }

    fn can_refine(&self) -> bool {
        self.0.can_refine()
    }

    fn target(&self) -> Option<Target> {
        self.0.target()
    }

    fn retarget(&mut self, target: Target) {
        self.0.retarget(target);
    }

    fn takes_gpu_pictures(&self) -> bool {
        true
    }
}

/// What the source of a stream of three frames through `encoder` was
/// asked.
fn asked_through(encoder: Box<dyn Encoder>) -> Vec<Asked> {
    let (host, client) = loopback::pair(ROOMY);
    let asked = Arc::default();
    let source = Recording {
        pattern: synthetic_capturer(Some(3)),
        asked: Arc::clone(&asked),
    };
    let client = start_client(client, NullRenderer);

    let host = start_host(HostPipeline::new(Box::new(source), vec![encoder], host));

    host.finished().unwrap();
    client.finished().unwrap();
    std::mem::take(&mut *asked.lock().unwrap())
}

#[test]
fn a_source_keeps_to_memory_from_its_first_frame_for_an_encoder_that_takes_none_on_the_card() {
    let asked = asked_through(Box::new(RawEncoder));

    assert_eq!(asked.first(), Some(&Asked::Memory), "asked {asked:?}");
    let told = asked
        .iter()
        .filter(|asked| **asked == Asked::Memory)
        .count();
    assert_eq!(told, 1, "asked {asked:?}");
}

#[test]
fn a_source_is_left_as_it_is_for_an_encoder_that_takes_pictures_on_the_card() {
    let asked = asked_through(Box::new(TakesThemOnTheCard(RawEncoder)));

    assert!(!asked.contains(&Asked::Memory), "asked {asked:?}");
    assert!(asked.contains(&Asked::Frame), "asked {asked:?}");
}

//! End-to-end checks of how many frames a second a stream has: as many as
//! the display of the client shows, as the screen of the host has, and as the
//! bitrate is enough for.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::{NonZeroU16, NonZeroU32, NonZeroUsize};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_capture::{CaptureError, Captured, Capturer};
use cast_codec::{CodecError, Encoder, Target};
use cast_frame::{Codec, EncodedFrame, Frame};
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{ClientPipeline, HostPipeline, StopSignal};
use cast_transport::Delivery;
use cast_transport::backend::loopback;

use crate::common::{
    BatchingHost, Noting, PATIENCE, SIZE, in_background, next_message, next_message_or_ping,
};

/// What a screen is asked for until a client says what it shows.
const AT_FIRST: NonZeroU32 = NonZeroU32::new(60).unwrap();
/// What the screen of the host has.
const REFRESHES: u32 = 165;
/// More than twice what every frame of it takes.
const PLENTY: u32 = 8_000_000;
/// The bytes of a frame at its finest.
const FINEST: u32 = 2_000;

/// A screen of [`REFRESHES`] a second whose picture always changes, for two
/// seconds.
struct Screen(SyntheticCapturer);

impl Screen {
    const PICTURES: u64 = 2 * REFRESHES as u64;

    fn opened() -> Self {
        let config = SyntheticConfig {
            size: SIZE,
            frame_rate: NonZeroU32::new(REFRESHES).unwrap(),
            frame_limit: Some(Self::PICTURES),
        };
        let mut screen = Self(SyntheticCapturer::new(config).unwrap());
        screen.keep_to_rate(None);
        screen
    }
}

impl Capturer for Screen {
    fn epoch(&self) -> Instant {
        self.0.epoch()
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.0.next_frame(timeout)
    }

    fn keep_to_rate(&mut self, most: Option<NonZeroU32>) {
        self.0.keep_to_rate(Some(most.unwrap_or(AT_FIRST)));
    }

    fn frame_rate(&self) -> Option<NonZeroU32> {
        self.0.frame_rate()
    }
}

/// An encoder that gives each frame what a second takes divided by the frames
/// a second it is told of, up to [`FINEST`].
struct KeepsToTheRate {
    target: Target,
    /// The frames a second it was told of last.
    told: Arc<AtomicU32>,
}

impl Encoder for KeepsToTheRate {
    fn codec(&self) -> Codec {
        Codec::Hevc
    }

    fn request_keyframe(&mut self) {}

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        let share = self.target.bitrate.get() / 8 / self.target.frame_rate;
        Ok(EncodedFrame {
            codec: Codec::Hevc,
            keyframe: frame.pts() == Duration::ZERO,
            pts: frame.pts(),
            data: vec![0; usize::try_from(share.clamp(1, FINEST)).unwrap()].into(),
        })
    }

    fn can_refine(&self) -> bool {
        false
    }

    fn target(&self) -> Option<Target> {
        Some(self.target)
    }

    fn retarget(&mut self, target: Target) {
        self.target = target;
        self.told.store(target.frame_rate.get(), Ordering::Relaxed);
    }
}

fn hello() -> Message {
    Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Hevc],
        window: None,
    }
}

/// The frames of the second second of the screen that a client is sent which
/// says that its display `refreshes` so often, or nothing, by a host whose
/// stream may take `bitrate`: how many there are, and how many a second its
/// encoder was told of last.
fn frames_for(refreshes: Option<u16>, bitrate: u32) -> (usize, u32) {
    let (host, mut client) = loopback::pair(NonZeroUsize::new(1_024).unwrap());
    let shows = refreshes.map(|refreshes| Message::DisplayRate {
        refreshes: NonZeroU16::new(refreshes),
    });
    for message in std::iter::once(hello()).chain(shows) {
        let sent = client.sender.send(Delivery::Reliable, message.encode());
        sent.unwrap();
    }
    let told = Arc::new(AtomicU32::new(AT_FIRST.get()));
    let encoder = KeepsToTheRate {
        target: Target {
            bitrate: NonZeroU32::new(bitrate).unwrap(),
            frame_rate: AT_FIRST,
        },
        told: Arc::clone(&told),
    };
    let host = HostPipeline::new(Box::new(Screen::opened()), vec![Box::new(encoder)], host);
    let host = in_background(move || host.run(&StopSignal::new()));

    let mut frames = 0;
    while let Some(message) = next_message(&mut client) {
        if let Message::Video(packet) = message
            && packet.frame.pts >= Duration::from_secs(1)
        {
            frames += 1;
        }
    }
    host.finished().unwrap();
    (frames, told.load(Ordering::Relaxed))
}

/// Whether `frames` are those of a second at `frame_rate`: not one more than
/// that, and at the most a few fewer, which a busy machine leaves out.
fn is_a_second_of(frame_rate: usize, frames: usize) -> bool {
    (frame_rate * 9 / 10..=frame_rate + 1).contains(&frames)
}

#[test]
fn a_client_is_sent_as_many_frames_as_its_display_shows() {
    let (frames, told) = frames_for(Some(144), PLENTY);

    assert!(is_a_second_of(144, frames), "{frames} frames");
    // And the encoder is told so.
    assert_eq!(told, 144);
}

#[test]
fn a_client_whose_display_is_faster_than_the_screen_is_sent_every_picture() {
    let (frames, told) = frames_for(Some(u16::MAX), PLENTY);

    assert!(is_a_second_of(165, frames), "{frames} frames");
    assert_eq!(told, 165);
}

#[test]
fn a_client_that_does_not_say_what_it_shows_is_sent_60_frames_a_second() {
    for refreshes in [None, Some(0)] {
        let (frames, told) = frames_for(refreshes, PLENTY);

        assert!(is_a_second_of(60, frames), "{frames} frames");
        assert_eq!(told, 60);
    }
}

#[test]
fn a_bitrate_that_is_not_enough_for_more_than_60_frames_a_second_is_spent_on_60() {
    // A frame takes all it is given, even of 60 a second.
    let (frames, told) = frames_for(Some(165), 60 * 8 * FINEST / 2);

    assert!(is_a_second_of(60, frames), "{frames} frames");
    assert_eq!(told, 60);
}

/// A renderer on a display that refreshes as often as the test says.
struct On(Arc<AtomicU16>);

impl Renderer for On {
    fn present(&mut self, _: &Frame) -> Result<(), RenderError> {
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }

    fn refresh_rate(&self) -> Option<NonZeroU16> {
        NonZeroU16::new(self.0.load(Ordering::Relaxed))
    }
}

#[test]
fn a_client_tells_its_host_how_often_its_display_refreshes_and_when_that_changes() {
    let (mut host, connection) = BatchingHost::with_client();
    let refreshes = Arc::new(AtomicU16::new(60));
    let renderer = On(Arc::clone(&refreshes));
    let decoder = Noting {
        codec: Codec::Hevc,
        decoded: Arc::default(),
    };
    let client = in_background(move || {
        ClientPipeline::new(connection, vec![Box::new(decoder)], Box::new(renderer))
            .run(&StopSignal::new())
    });
    host.hand(vec![(hello().encode(), Instant::now())]);
    let greeting = next_message(&mut host.hears);
    assert!(matches!(greeting, Some(Message::Hello { .. })));

    // A client goes on asking what the clock reads, whatever else it says.
    let mut says_by = |deadline: Instant| {
        std::iter::from_fn(|| next_message_or_ping(&mut host.hears))
            .take_while(|_| Instant::now() < deadline)
            .find(|message| !matches!(message, Message::Ping { .. }))
    };
    // Its window goes to another display, and to one that does not say.
    for on in [60, 144, 0] {
        refreshes.store(on, Ordering::Relaxed);

        let told = Message::DisplayRate {
            refreshes: NonZeroU16::new(on),
        };
        assert_eq!(says_by(Instant::now() + PATIENCE), Some(told));
    }

    host.close();
    client.finished().unwrap();
}

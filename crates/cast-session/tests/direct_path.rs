//! A stream whose direct path dies in the middle of it, and opens again.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_frame::{Frame, Input, Key, Switch};
use cast_identity::Identity;
use cast_input::Action;
use cast_input::backend::synthetic::SyntheticInjector;
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{ClientPipeline, HostPipeline, StopSignal};
use cast_transport::Listener;

use crate::common::links::Links;
use crate::common::{PATIENCE, SIZE, eventually, in_background};

const SHIFT: Switch = Switch::Key(Key(0xE1));
const LETTER: Switch = Switch::Key(Key(0x04));

/// A screen that changes sixty times a second, and that may be controlled.
struct Screen(SyntheticCapturer);

impl Screen {
    fn that_changes() -> Self {
        let config = SyntheticConfig {
            size: SIZE,
            frame_rate: NonZeroU32::new(60).unwrap(),
            frame_limit: None,
        };
        Self(SyntheticCapturer::new(config).unwrap())
    }
}

impl Capturer for Screen {
    fn epoch(&self) -> Instant {
        self.0.epoch()
    }

    fn region(&self) -> Option<Region> {
        Some(Region {
            x: 0,
            y: 0,
            size: SIZE,
        })
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.0.next_frame(timeout)
    }
}

/// A window whose user does what the test says, and that counts what it
/// shows. It closes once the test does no more.
struct Window {
    done: mpsc::Receiver<Input>,
    closed: bool,
    shown: Arc<AtomicU64>,
}

impl Renderer for Window {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        self.shown.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(if self.closed {
            SurfaceState::Closed
        } else {
            SurfaceState::Open
        })
    }

    fn input(&mut self) -> Option<Input> {
        let done = self.done.try_recv();
        self.closed = done == Err(mpsc::TryRecvError::Disconnected);
        done.ok()
    }
}

#[test]
fn a_stream_outlives_its_direct_path_with_its_picture_and_a_key_that_is_held() {
    let (mut listener, links) = Links::to_a_host(&Identity::generate().unwrap(), |_| true);
    let client = links.connect(&Identity::generate().unwrap());
    let host = listener.accept(PATIENCE).expect("no client arrived");
    let desktop = SyntheticInjector::default();
    let host = in_background({
        let desktop = desktop.clone();
        move || {
            HostPipeline::new(
                Box::new(Screen::that_changes()),
                vec![Box::new(RawEncoder)],
                host.connection,
            )
            .controlled_through(Box::new(desktop))
            .run(&StopSignal::new())
        }
    });
    let (does, done) = mpsc::channel();
    let shown = Arc::new(AtomicU64::new(0));
    let window = Window {
        done,
        closed: false,
        shown: Arc::clone(&shown),
    };
    let client = in_background(move || {
        ClientPipeline::new(client, vec![Box::new(RawDecoder)], Box::new(window))
            .run(&StopSignal::new())
    });
    // Half a second of the picture, from now on.
    let goes_on = || {
        let before = shown.load(Ordering::Relaxed);
        eventually(|| shown.load(Ordering::Relaxed) >= before + 30)
    };
    let went_on = goes_on();
    does.send(Input::Down(SHIFT)).unwrap();
    let held = eventually(|| desktop.actions() == [Action::Press(SHIFT)]);

    // Far more than it takes to find the path: the picture.
    let found = eventually(|| links.carried_by_the_path() > 100_000);
    links.cut_the_path();
    does.send(Input::Down(LETTER)).unwrap();
    does.send(Input::Up(LETTER)).unwrap();
    let went_on_without_the_path = goes_on();
    let typed = [
        Action::Press(SHIFT),
        Action::Press(LETTER),
        Action::Release(LETTER),
    ];
    let still_held = eventually(|| desktop.actions() == typed);

    let before = links.carried_by_the_path();
    links.mend_the_path();
    let taken_again = eventually(|| links.carried_by_the_path() > before + 100_000);
    let went_on_by_the_path = goes_on();
    does.send(Input::Up(SHIFT)).unwrap();
    let let_go = eventually(|| desktop.actions().last() == Some(&Action::Release(SHIFT)));
    drop(does);
    client.finished().unwrap();
    host.finished().unwrap();

    assert!(went_on && held, "the stream did not begin");
    assert!(found, "no direct path was found");
    assert!(went_on_without_the_path, "the picture stood still");
    assert!(still_held, "the host did {:?}", desktop.actions());
    assert!(taken_again, "no direct path was taken again");
    assert!(went_on_by_the_path && let_go);
}

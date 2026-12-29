//! A stream whose direct path dies in the middle of it, and opens again.
//!
//! Host and client have two links between them on the loopback interface: a
//! long one, by which the client connects, and a short one between where the
//! STUN servers of the test say that the two are.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_frame::{Frame, Input, Key, Switch};
use cast_impair::{Conditions, Relay, Way};
use cast_input::Action;
use cast_input::backend::synthetic::SyntheticInjector;
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{ClientPipeline, HostPipeline, StopSignal};
use cast_transport::backend::quic::{Direct, Identity, QuicListener, connect_directly};
use cast_transport::{Connection, Listener};

use crate::common::{PATIENCE, SIZE, eventually, in_background};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

const SHIFT: Switch = Switch::Key(Key(0xE1));
const LETTER: Switch = Switch::Key(Key(0x04));

/// A link that takes `delay` each way.
fn link(delay: Duration) -> Conditions {
    Conditions {
        bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
        delay,
        queue_bytes: 1024 * 1024,
        loss: None,
    }
}

/// Where nobody answers: the port that throws away what it is sent, which
/// nothing listens on here.
const NOBODY: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 9);

/// A STUN server that tells whoever asks that the internet sees them at what
/// `says` makes of their address.
fn stun_server(says: impl Fn(SocketAddr) -> SocketAddr + Send + 'static) -> String {
    const MAGIC: u32 = 0x2112_A442;
    let socket = UdpSocket::bind(LOCALHOST).unwrap();
    let server = socket.local_addr().unwrap();
    // It ends with the tests: nothing waits for it.
    thread::spawn(move || {
        let mut request = [0; 512];
        loop {
            // On Windows an error says that an answer found nobody.
            let Ok((_, from)) = socket.recv_from(&mut request) else {
                continue;
            };
            let SocketAddr::V4(seen_at) = says(from) else {
                unreachable!("every address here is of IPv4");
            };
            let port = seen_at.port() ^ u16::try_from(MAGIC >> 16).unwrap();
            let address = u32::from(*seen_at.ip()) ^ MAGIC;
            // A success, 12 bytes long, to the request with this cookie and
            // number: XOR-MAPPED-ADDRESS, 8 bytes long, of IPv4.
            let mut answer = vec![0x01, 0x01, 0, 12];
            answer.extend(&request[4..20]);
            answer.extend([0x00, 0x20, 0, 8, 0, 0x01]);
            answer.extend(port.to_be_bytes());
            answer.extend(address.to_be_bytes());
            let _ = socket.send_to(&answer, from);
        }
    });
    server.to_string()
}

/// Connects a host and its client, and returns them with the short link
/// between the two. The long one lasts until the last of what is returned
/// is dropped.
fn connected() -> (Connection, Connection, Relay, Relay) {
    // The port of the end that the host keeps, which is free. The short link
    // leads to that one, and to no other.
    let kept = UdpSocket::bind(LOCALHOST).unwrap().local_addr().unwrap();
    let path = Relay::start(LOCALHOST, kept, link(Duration::from_millis(3))).unwrap();
    let (to_host, to_client) = (path.address(), path.address_of_the_client().unwrap());
    let of_the_host = stun_server(move |end| {
        if end.port() == kept.port() {
            to_host
        } else {
            NOBODY
        }
    });
    let of_the_host = Direct::within_this_machine(vec![of_the_host], kept.port());
    let of_the_client = Direct::within_this_machine(vec![stun_server(move |_| to_client)], 0);

    let identity = Identity::generate().unwrap();
    let limits = HostPipeline::RECEIVE_LIMITS;
    let mut listener =
        QuicListener::bind_with_direct_paths(LOCALHOST, &identity, limits, of_the_host).unwrap();
    let conditions = link(Duration::from_millis(30));
    let first = Relay::start(LOCALHOST, listener.local_address(), conditions).unwrap();
    let client = connect_directly(
        [first.address()],
        identity.fingerprint(),
        &Identity::generate().unwrap(),
        ClientPipeline::RECEIVE_LIMITS,
        &of_the_client,
    )
    .unwrap();
    let host = listener.accept(PATIENCE).expect("no client arrived");
    (host.connection, client, path, first)
}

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
    let (host, client, path, _first) = connected();
    let desktop = SyntheticInjector::default();
    let host = in_background({
        let desktop = desktop.clone();
        move || {
            HostPipeline::new(
                Box::new(Screen::that_changes()),
                vec![Box::new(RawEncoder)],
                host,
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

    path.cut(Way::ToHost);
    path.cut(Way::ToClient);
    does.send(Input::Down(LETTER)).unwrap();
    does.send(Input::Up(LETTER)).unwrap();
    let went_on_without_the_path = goes_on();
    let typed = [
        Action::Press(SHIFT),
        Action::Press(LETTER),
        Action::Release(LETTER),
    ];
    let still_held = eventually(|| desktop.actions() == typed);

    let carried = || path.totals().to_client.forwarded_bytes;
    let before = carried();
    path.mend(Way::ToHost);
    path.mend(Way::ToClient);
    // Far more than it takes to find the path: the picture.
    let taken_again = eventually(|| carried() > before + 100_000);
    let went_on_by_the_path = goes_on();
    does.send(Input::Up(SHIFT)).unwrap();
    let let_go = eventually(|| desktop.actions().last() == Some(&Action::Release(SHIFT)));
    drop(does);
    client.finished().unwrap();
    host.finished().unwrap();

    assert!(went_on && held, "the stream did not begin");
    assert!(went_on_without_the_path, "the picture stood still");
    assert!(still_held, "the host did {:?}", desktop.actions());
    assert!(taken_again, "no direct path was taken again");
    assert!(went_on_by_the_path && let_go);
}

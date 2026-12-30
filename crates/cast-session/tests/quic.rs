//! End-to-end checks: host and client pipelines connected over QUIC on the
//! loopback interface.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use cast_codec::backend::raw::RawDecoder;
use cast_codec::{BITSTREAM_PADDING, CodecError, Decoder};
use cast_frame::{Codec, EncodedFrame, Frame, Payload};
use cast_identity::Identity;
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_render::Renderer;
use cast_session::{ClientPipeline, ClientSummary, HostPipeline, SessionError, StopSignal};
use cast_transport::backend::quic::{self, QuicListener};
use cast_transport::{
    Connection, Delivery, HangUp, Listener, MessageSender, PromptSender, TransportError,
};

use crate::common::{
    Background, PATIENCE, RecordingRenderer, assert_intact, eventually, frame_indices,
    in_background, next_message, start_client, start_host, start_stoppable_client, synthetic_host,
    video_message,
};

const FRAME_COUNT: u64 = 30;

/// A host waiting for clients on a port the system chose.
struct Host {
    listener: QuicListener,
    identity: Identity,
}

impl Host {
    fn listening() -> Self {
        let identity = Identity::generate().unwrap();
        let any_port = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let listener =
            QuicListener::bind(any_port, &identity, HostPipeline::RECEIVE_LIMITS).unwrap();
        Self { listener, identity }
    }

    /// Waits for a client, which must arrive.
    fn accept(&mut self) -> Connection {
        let accepted = self.listener.accept(PATIENCE);
        accepted.expect("no client arrived").connection
    }

    /// Connects to this host as a client does.
    fn connect(&self) -> Connection {
        let address = self.listener.local_address();
        let fingerprint = self.identity.fingerprint();
        let own = Identity::generate().unwrap();
        let limits = ClientPipeline::RECEIVE_LIMITS;
        quic::connect([address], fingerprint, &own, limits).unwrap()
    }

    /// Starts a client that presents this host's stream on `renderer` until
    /// the stream ends or `stop` is requested.
    fn client(
        &self,
        renderer: impl Renderer + Send + 'static,
        stop: &StopSignal,
    ) -> Background<Result<ClientSummary, SessionError>> {
        start_stoppable_client(self.connect(), renderer, stop)
    }
}

#[test]
fn a_stream_crosses_a_real_network_connection_intact() {
    let mut host = Host::listening();
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let client = host.client(renderer, &StopSignal::new());

    let host_summary = start_host(synthetic_host(host.accept(), Some(FRAME_COUNT)))
        .finished()
        .unwrap();
    let client_summary = client.finished().unwrap();

    // A machine busy enough to stall the test may make the host skip a
    // frame, so what is checked is that every frame it did send arrived.
    assert_eq!(
        host_summary.frames_sent + host_summary.frames_skipped,
        FRAME_COUNT
    );
    assert_eq!(
        client_summary.frames_presented + client_summary.frames_skipped,
        host_summary.frames_sent
    );
    assert_eq!(client_summary.frames_lost, 0);
    let presented = presented.lock().unwrap();
    assert_eq!(
        u64::try_from(presented.len()).unwrap(),
        client_summary.frames_presented
    );
    let indices = frame_indices(&presented);
    assert!(
        indices.is_sorted_by(|a, b| a < b),
        "out of order: {indices:?}"
    );
    assert_intact(&presented);
}

#[test]
fn a_stopped_host_ends_the_stream_of_its_client_in_an_orderly_way() {
    let mut host = Host::listening();
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let client = host.client(renderer, &StopSignal::new());
    let stop = StopSignal::new();
    let stream = in_background({
        let connection = host.accept();
        let stop = stop.clone();
        // A source without an end: only the stop can end this stream.
        move || synthetic_host(connection, None).run(&stop)
    });

    assert!(
        eventually(|| presented.lock().unwrap().len() >= 3),
        "the stream never started"
    );
    stop.request();

    let host_summary = stream.finished().unwrap();
    // An error here would mean the client saw the connection as lost.
    let client_summary = client.finished().unwrap();
    assert_eq!(
        client_summary.frames_presented + client_summary.frames_skipped,
        host_summary.frames_sent
    );
    assert_eq!(client_summary.frames_lost, 0);
}

/// The sending half of a client that gets to say anything after its
/// greeting only once its host has closed the connection, as on a machine
/// too busy to run it sooner.
struct Late {
    inner: Box<dyn MessageSender>,
    greeted: bool,
    /// Disconnected once the host is done.
    host_done: mpsc::Receiver<()>,
    /// Whether the connection refused what it said for being closed.
    refused: Arc<AtomicBool>,
}

impl MessageSender for Late {
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        if !std::mem::replace(&mut self.greeted, true) {
            return self.inner.send(delivery, message);
        }
        let _ = self.host_done.recv_timeout(PATIENCE);
        // The host is done a moment before this side knows it.
        let mut outcome = Ok(());
        eventually(|| {
            outcome = self.inner.send(delivery, message.clone());
            outcome.is_err()
        });
        let closed = matches!(outcome, Err(TransportError::Closed));
        self.refused.fetch_or(closed, Ordering::Relaxed);
        outcome
    }

    fn is_congested(&mut self) -> bool {
        self.inner.is_congested()
    }

    fn capacity(&self) -> Option<u64> {
        self.inner.capacity()
    }

    fn was_interrupted(&mut self) -> bool {
        self.inner.was_interrupted()
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        self.inner.prompt()
    }

    fn hang_up(&self) -> Box<dyn HangUp> {
        self.inner.hang_up()
    }

    fn close(&mut self) -> Result<(), TransportError> {
        self.inner.close()
    }
}

#[test]
fn a_client_that_speaks_after_its_host_closed_still_shows_the_stream_to_its_end() {
    let mut host = Host::listening();
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let (host_is_done, host_done) = mpsc::channel::<()>();
    let refused = Arc::default();
    let Connection {
        sender,
        receiver,
        route,
    } = host.connect();
    let connection = Connection {
        sender: Box::new(Late {
            inner: sender,
            greeted: false,
            host_done,
            refused: Arc::clone(&refused),
        }),
        receiver,
        route,
    };
    let client = start_client(connection, renderer);

    let sent = start_host(synthetic_host(host.accept(), Some(3)))
        .finished()
        .unwrap()
        .frames_sent;
    drop(host_is_done);
    // An error here would mean that a stream which came whole failed.
    let summary = client.finished().unwrap();

    assert!(
        refused.load(Ordering::Relaxed),
        "the client said nothing after its host had closed"
    );
    assert_eq!(summary.frames_presented + summary.frames_skipped, sent);
    assert_eq!(summary.frames_lost, 0);
    assert_intact(&presented.lock().unwrap());
}

#[test]
fn a_stopped_client_tells_its_host_that_it_left() {
    let mut host = Host::listening();
    let stop = StopSignal::new();
    let client = host.client(RecordingRenderer::default(), &stop);
    let mut connection = host.accept();
    let greeting = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };

    connection
        .sender
        .send(Delivery::Reliable, greeting.encode())
        .unwrap();
    let said = next_message(&mut connection);
    assert!(
        matches!(&said, Some(Message::Hello { codecs, .. }) if codecs == &[Codec::Raw]),
        "it said {said:?}"
    );
    stop.request();

    client.finished().unwrap();
    // The end of the connection, not its loss: receiving would fail.
    assert_eq!(next_message(&mut connection), None);
}

#[test]
fn a_client_that_leaves_ends_the_stream_of_its_host_without_an_error() {
    let mut host = Host::listening();
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let stop = StopSignal::new();
    let client = host.client(renderer, &stop);
    // A source without an end: only the client leaving ends this stream.
    let stream = start_host(synthetic_host(host.accept(), None));

    assert!(
        eventually(|| presented.lock().unwrap().len() >= 3),
        "the stream never started"
    );
    stop.request();

    client.finished().unwrap();
    let summary = stream.finished().unwrap();
    assert!(summary.frames_sent >= 3);
}

#[test]
fn a_host_takes_no_video_from_its_client() {
    let mut host = Host::listening();
    let mut client = host.connect();
    let stream = start_host(synthetic_host(host.accept(), None));
    let greeting = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };

    client
        .sender
        .send(Delivery::Reliable, greeting.encode())
        .unwrap();
    client
        .sender
        .send(Delivery::Unreliable, video_message(0))
        .unwrap();

    // Refused by the connection itself, before the host has to hold it.
    let outcome = stream.finished();
    assert!(
        matches!(
            &outcome,
            Err(SessionError::Transport(TransportError::BrokenRules(reason)))
                if reason.contains("size limit")
        ),
        "the stream ended with {outcome:?}"
    );
}

/// A raw decoder that notes the room each frame has after its bitstream,
/// in the memory it reached the decoder in.
struct NotesRoom {
    rooms: Arc<Mutex<Vec<usize>>>,
}

impl Decoder for NotesRoom {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        let (memory, start) = frame.data.into_parts();
        self.rooms
            .lock()
            .unwrap()
            .push(memory.capacity() - memory.len());
        let data = Payload::after(memory, start);
        RawDecoder.decode(EncodedFrame { data, ..frame })
    }
}

#[test]
fn a_frame_reaches_the_decoder_with_the_room_a_decoder_reads_past_its_end() {
    let mut host = Host::listening();
    let rooms = Arc::new(Mutex::new(Vec::new()));
    let decoder = NotesRoom {
        rooms: Arc::clone(&rooms),
    };
    let client = in_background({
        let connection = host.connect();
        move || {
            let renderer = Box::new(RecordingRenderer::default());
            ClientPipeline::new(connection, vec![Box::new(decoder)], renderer)
                .run(&StopSignal::new())
        }
    });

    start_host(synthetic_host(host.accept(), Some(3)))
        .finished()
        .unwrap();
    client.finished().unwrap();

    let rooms = rooms.lock().unwrap();
    assert!(!rooms.is_empty(), "no frame reached the decoder");
    assert!(
        rooms.iter().all(|&room| room >= BITSTREAM_PADDING),
        "frames came with {rooms:?} bytes of room"
    );
}

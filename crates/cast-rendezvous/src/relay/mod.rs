//! The side of a machine whose datagrams the server passes on to another one.
//!
//! The server gives each of the two a [`Pass`] when the host has answered the
//! client. With it a machine comes to the port of the relay: by UDP, where its
//! network lets that out, and otherwise by TCP and TLS, as it came to the
//! server before. What it sends then reaches the other machine and nobody
//! else. See ADR 0072.
//!
//! A server that is started anew knows nothing of the two, and the address of a
//! machine may change under it. So whoever hears nothing for a moment shows
//! its pass again, and goes on where it was.

mod by_tcp;
mod by_udp;
pub(crate) mod frames;
pub(crate) mod knock;
mod pass;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout};

pub(crate) use self::pass::{KEY_LEN, Pass, SEALED_LEN};
use crate::reach::Reaching;

/// How long it may take until both machines are there: that UDP is tried in
/// vain, and TLS then takes as long as it may.
const BOTH_THERE: Duration = Duration::from_secs(10);

/// Silence of the server after which it is given up. A connection between the
/// two that nothing came by is over after half of it.
const GIVE_UP: Duration = Duration::from_secs(10);

/// Datagrams that wait on their way out. Few: QUIC has room for more, where
/// they can still be left out.
const OUTGOING: usize = 32;

/// Datagrams that wait for whoever reads them: a keyframe of some hundred
/// kilobytes that arrives at once. Beyond them the next is lost.
const INCOMING: usize = 512;

/// A way to another machine that the server carries.
///
/// It lasts until one of its ends is dropped, or the server is away for more
/// than some seconds. What is put in is lost when it cannot be passed on: it
/// is a network, and neither end is told.
#[derive(Debug)]
pub struct Relayed {
    /// Takes datagrams for the other machine.
    pub outgoing: mpsc::Sender<Bytes>,
    /// Gives those that come from it.
    pub incoming: mpsc::Receiver<Bytes>,
    /// Bits a second that the server passes on, each way.
    pub rate: u64,
}

/// Reasons why the server passes nothing on between two machines that it has
/// introduced.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    /// The server says so.
    #[error(
        "the server passes on no stream now: it has as many as it may, or its traffic for this \
         month is used up"
    )]
    Closed,
    /// It did not come about in the time there is.
    #[error("the two did not both come to the relay of the server in time")]
    NotBothThere,
    /// This side could not begin.
    #[error("what it takes to use the relay of the server could not be set up")]
    Setup(#[from] io::Error),
}

/// What comes and goes between the program and whatever carries it.
struct Ends {
    outgoing: mpsc::Receiver<Bytes>,
    incoming: mpsc::Sender<Bytes>,
    /// Told once, when both machines are there.
    ready: Option<oneshot::Sender<Result<(), RelayError>>>,
}

impl Ends {
    /// Takes note that both machines are there.
    fn are_ready(&mut self) {
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(Ok(()));
        }
    }

    /// Whether they were at any time.
    const fn were_ready(&self) -> bool {
        self.ready.is_none()
    }

    /// Hands on what came. One for which there is no room is lost, as on any
    /// network.
    fn came(&self, datagram: Bytes) {
        let _ = self.incoming.try_send(datagram);
    }
}

/// How it came to an end by one of the two ways to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// The program needs it no more.
    Done,
    /// The server passes nothing on for these two any more.
    Closed,
    /// Nothing comes from the server.
    Silent,
}

/// Comes with `pass` to the server at `server`, or by TCP as `reaching` says,
/// and waits until the other machine is there too.
pub(crate) async fn enter(
    reaching: Arc<Reaching>,
    server: SocketAddr,
    pass: Pass,
) -> Result<Relayed, RelayError> {
    let (outgoing, to_leave) = mpsc::channel(OUTGOING);
    let (arrived, incoming) = mpsc::channel(INCOMING);
    let (ready, is_ready) = oneshot::channel();
    let rate = pass.rate();
    let ends = Ends {
        outgoing: to_leave,
        incoming: arrived,
        ready: Some(ready),
    };
    // It goes on for as long as the connection between the two, and with
    // nothing else of this crate.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    thread::Builder::new()
        .name("cast-relayed".to_owned())
        .spawn(move || runtime.block_on(stay(&reaching, server, &pass, ends)))?;

    match timeout(BOTH_THERE, is_ready).await {
        Ok(Ok(ready)) => ready.map(|()| Relayed {
            outgoing,
            incoming,
            rate,
        }),
        _ => Err(RelayError::NotBothThere),
    }
}

/// Carries what comes and goes, by UDP if the server answers there and by TCP
/// if not, until it is over.
async fn stay(reaching: &Reaching, server: SocketAddr, pass: &Pass, mut ends: Ends) {
    let mut ended = by_udp::carry(server, pass, &mut ends).await;
    if ended == Ended::Silent && !ends.were_ready() {
        tracing::info!("the server does not answer by UDP; its relay is used by TCP");
        ended = by_tcp::carry(reaching, pass, &mut ends).await;
    }
    match ended {
        Ended::Done => {}
        Ended::Closed => {
            // As when the other machine has left, which is how most of them
            // end. Whoever has not says more.
            tracing::info!("the server passes nothing on between the two any more");
            if let Some(ready) = ends.ready.take() {
                let _ = ready.send(Err(RelayError::Closed));
            }
        }
        Ended::Silent => tracing::warn!("the relay of the server is gone"),
    }
}

/// Whether the server has been silent since `heard_at` for so long that it is
/// given up.
fn is_given_up(heard_at: Instant) -> bool {
    heard_at.elapsed() >= GIVE_UP
}

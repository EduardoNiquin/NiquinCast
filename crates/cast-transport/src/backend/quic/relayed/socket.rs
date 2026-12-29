//! What QUIC takes for its socket where somebody else carries the datagrams.
//!
//! It keeps to the rate of the relay, and takes no datagram while those before
//! it wait to leave. QUIC then holds back what it has, and a host that asks
//! whether its connection is congested hears that it is, and skips a frame.
//! So what is late waits where it can still be left out, and not in a queue
//! on the way.

use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use bytes::Bytes;
use cast_core::allowance::{Allowance, DATAGRAM_HEADERS};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use super::PEER;
use crate::Relay;

/// How long the rate may be run ahead of: enough for a keyframe of a stream
/// that keeps to the rate to leave as fast as QUIC lets it. The server allows
/// more.
const ROOM: Duration = Duration::from_millis(100);

/// The end of a relay, as a socket.
#[derive(Debug)]
pub(in super::super) struct Socket {
    outgoing: mpsc::Sender<Bytes>,
    incoming: Mutex<mpsc::Receiver<Bytes>>,
    allowance: Mutex<Allowance>,
}

impl Socket {
    pub(in super::super) fn over(relay: Relay) -> Self {
        let Relay {
            outgoing,
            incoming,
            rate,
        } = relay;
        Self {
            outgoing,
            incoming: Mutex::new(incoming),
            allowance: Mutex::new(Allowance::new(rate / 8, ROOM, Instant::now())),
        }
    }

    /// Waits until another datagram may leave.
    async fn writable(self: Arc<Self>) {
        // Nobody takes them any more, and they are lost without a wait.
        if self.outgoing.reserve().await.is_err() {
            return;
        }
        let wait = lock(&self.allowance).wait(Instant::now());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

impl AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Poller {
            socket: self,
            waiting: None,
        })
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        let place = match self.outgoing.try_reserve() {
            Ok(place) => place,
            Err(TrySendError::Full(())) => return Err(io::ErrorKind::WouldBlock.into()),
            // QUIC finds out by the silence, as of any network that is gone.
            Err(TrySendError::Closed(())) => return Ok(()),
        };
        // The server counts the headers too.
        let len = transmit.contents.len() + DATAGRAM_HEADERS;
        let taken = lock(&self.allowance).take(len, Instant::now());
        if taken.is_err() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        place.send(Bytes::copy_from_slice(transmit.contents));
        Ok(())
    }

    fn poll_recv(
        &self,
        context: &mut Context<'_>,
        buffers: &mut [IoSliceMut<'_>],
        metas: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let mut incoming = lock(&self.incoming);
        let mut count = 0;
        for (buffer, meta) in buffers.iter_mut().zip(metas) {
            let datagram = loop {
                match incoming.poll_recv(context) {
                    // One that QUIC has no room for is none of its peer's.
                    Poll::Ready(Some(datagram)) if datagram.len() > buffer.len() => {}
                    Poll::Ready(Some(datagram)) => break datagram,
                    // Nothing more comes, and nothing says so but the silence.
                    Poll::Ready(None) | Poll::Pending if count == 0 => return Poll::Pending,
                    Poll::Ready(None) | Poll::Pending => return Poll::Ready(Ok(count)),
                }
            };
            buffer[..datagram.len()].copy_from_slice(&datagram);
            *meta = RecvMeta {
                addr: PEER,
                len: datagram.len(),
                stride: datagram.len(),
                ecn: None,
                dst_ip: None,
            };
            count += 1;
        }
        Poll::Ready(Ok(count))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        // Of the family of the peer, which is all that is read of it.
        Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
    }
}

/// Tells one task when the socket takes another datagram.
struct Poller {
    socket: Arc<Socket>,
    waiting: Option<Pin<Box<dyn Future<Output = ()> + Send + Sync>>>,
}

impl UdpPoller for Poller {
    fn poll_writable(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let socket = Arc::clone(&self.socket);
        let waiting = self
            .waiting
            .get_or_insert_with(|| Box::pin(socket.writable()));
        ready!(waiting.as_mut().poll(context));
        self.waiting = None;
        Poll::Ready(Ok(()))
    }
}

impl fmt::Debug for Poller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Poller").finish_non_exhaustive()
    }
}

/// Every change leaves what is locked consistent, so it is usable even if a
/// task panicked while holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

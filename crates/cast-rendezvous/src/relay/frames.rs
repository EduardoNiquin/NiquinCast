//! Datagrams over a stream of bytes, for a network that lets out nothing else.
//!
//! A stream delivers all it is given, in order. One packet of it that is lost
//! holds up all that come after, for a round trip or more, and what was sent
//! meanwhile waits: in the system of the sender, where nobody can take it back.
//! For frames that are worth nothing once they are late that is the wrong way
//! round. So little is let wait there ([`limit_the_wait`]), and what waits
//! before is for its [`Source`] to leave out.

use std::time::Duration;

use bytes::{Buf, BufMut, Bytes, BytesMut};
use socket2::SockRef;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, split};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::backend::hold_back_no_more_than;

/// The largest datagram that is passed on. QUIC sends none of more than 1,200
/// bytes here.
pub(crate) const MOST_DATAGRAM: usize = 1_500;

/// Bytes of the length that comes before each datagram.
const LENGTH_LEN: usize = 2;

/// Bytes that are written, or read, at once.
const CHUNK: usize = 16 * 1024;

/// How long the other side may take to take a chunk. One that is slower than
/// that has no use for a stream.
const PATIENCE: Duration = Duration::from_secs(10);

/// How much of what is on its way, or waits to be, the system holds: what the
/// rate carries in this time. A machine further away than that gets less than
/// the rate.
const HELD_BY_THE_SYSTEM: Duration = Duration::from_millis(200);

/// The least the system is asked to hold, in bytes, whatever the rate.
const LEAST_HELD: usize = 32 * 1024;

/// What the system may hold back of what it was given, in bytes: little more than
/// is written at once. What waits before can still be left out.
const HELD_BACK: u32 = 16 * 1024;

/// How a stream of datagrams ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// There are no more to be sent, and the other side was told.
    Done,
    /// The other side says that it has no more.
    Closed,
    /// The stream broke, or the other side takes nothing or says nonsense.
    Broken,
}

/// Where the datagrams to be sent come from.
pub(crate) trait Source {
    /// Waits for the next one. None, or an empty one, once there are no more.
    /// May be dropped and called again.
    fn next(&mut self) -> impl Future<Output = Option<Bytes>> + Send;

    /// The next one, if it is there already.
    fn next_now(&mut self) -> Option<Bytes>;
}

impl Source for mpsc::Receiver<Bytes> {
    async fn next(&mut self) -> Option<Bytes> {
        self.recv().await
    }

    fn next_now(&mut self) -> Option<Bytes> {
        self.try_recv().ok()
    }
}

/// A stream that a TCP connection may be under.
pub(crate) trait OverTcp {
    /// That connection, if it is there.
    fn connection(&self) -> Option<&TcpStream>;
}

impl OverTcp for tokio_rustls::client::TlsStream<TcpStream> {
    fn connection(&self) -> Option<&TcpStream> {
        Some(self.get_ref().0)
    }
}

impl OverTcp for tokio_rustls::server::TlsStream<TcpStream> {
    fn connection(&self) -> Option<&TcpStream> {
        Some(self.get_ref().0)
    }
}

#[cfg(test)]
impl OverTcp for tokio::io::DuplexStream {
    fn connection(&self) -> Option<&TcpStream> {
        None
    }
}

/// Has the system keep little of what is sent on `stream` and has not arrived,
/// for a stream of datagrams at `rate` bits a second.
fn limit_the_wait(stream: &TcpStream, rate: u64) {
    let bytes = u128::from(rate) / 8 * HELD_BY_THE_SYSTEM.as_millis() / 1_000;
    let bytes = usize::try_from(bytes).unwrap_or(usize::MAX).max(LEAST_HELD);
    let socket = SockRef::from(stream);
    let limited = socket
        .set_send_buffer_size(bytes)
        .and_then(|()| hold_back_no_more_than(HELD_BACK, &socket));
    // Without it what is late arrives late.
    if let Err(error) = limited {
        tracing::debug!(%error, "the system refused to limit what waits in a connection");
    }
}

/// Sends what `source` gives over `stream`, which is some `rate` bits a second,
/// and hands what comes by it to `came`, until either ends. What has `arrived`
/// already was read from it before.
pub(crate) async fn exchange(
    stream: impl AsyncRead + AsyncWrite + OverTcp,
    rate: u64,
    arrived: Vec<u8>,
    source: &mut impl Source,
    came: impl FnMut(Bytes),
) -> Ending {
    if let Some(connection) = stream.connection() {
        limit_the_wait(connection, rate);
    }
    // Each on its own: a side that waits for the other to read must go on
    // reading, or both wait.
    let (read, write) = split(stream);
    let mut read = std::pin::pin!(read);
    let mut write = std::pin::pin!(write);
    tokio::select! {
        ending = send(&mut write, source) => {
            let _ = timeout(PATIENCE, write.shutdown()).await;
            ending
        }
        ending = receive(&mut read, arrived, came) => ending,
    }
}

async fn send(write: &mut (impl AsyncWrite + Unpin), source: &mut impl Source) -> Ending {
    let mut chunk = BytesMut::with_capacity(CHUNK + MOST_DATAGRAM);
    let mut is_last = false;
    while !is_last {
        // An empty one says that there are no more.
        let mut next = Some(source.next().await.unwrap_or_default());
        while let Some(datagram) = next {
            let Ok(len) = u16::try_from(datagram.len()) else {
                return Ending::Broken;
            };
            chunk.put_u16_le(len);
            chunk.put(datagram);
            is_last = len == 0;
            let has_room = !is_last && chunk.len() < CHUNK;
            next = if has_room { source.next_now() } else { None };
        }
        let written = timeout(PATIENCE, async {
            write.write_all(&chunk).await?;
            write.flush().await
        });
        if !matches!(written.await, Ok(Ok(()))) {
            return Ending::Broken;
        }
        chunk.clear();
    }
    Ending::Done
}

async fn receive(
    read: &mut (impl AsyncRead + Unpin),
    arrived: Vec<u8>,
    mut came: impl FnMut(Bytes),
) -> Ending {
    let mut arrived = BytesMut::from(&arrived[..]);
    loop {
        while let Some((len, rest)) = arrived.split_first_chunk::<LENGTH_LEN>() {
            let len = usize::from(u16::from_le_bytes(*len));
            if len == 0 {
                return Ending::Closed;
            }
            if len > MOST_DATAGRAM {
                return Ending::Broken;
            }
            if rest.len() < len {
                break;
            }
            arrived.advance(LENGTH_LEN);
            came(arrived.split_to(len).freeze());
        }
        arrived.reserve(CHUNK);
        if !matches!(read.read_buf(&mut arrived).await, Ok(1..)) {
            return Ending::Broken;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::duplex;

    use super::*;
    use crate::reach::runtime;

    /// What comes out when `bytes` are cut in pieces of `size` on their way.
    async fn received(bytes: &[u8], size: usize) -> (Vec<Bytes>, Ending) {
        let (mut from, mut to) = duplex(64 * 1024);
        let mut came = Vec::new();
        let (begun, rest) = bytes.split_at(bytes.len().min(1));
        for piece in rest.chunks(size) {
            from.write_all(piece).await.unwrap();
        }
        drop(from);
        let ending = receive(&mut to, begun.to_vec(), |datagram| came.push(datagram)).await;
        (came, ending)
    }

    #[test]
    fn datagrams_arrive_whole_and_in_order_however_the_stream_is_cut() {
        runtime().unwrap().block_on(async {
            let sent: Vec<Bytes> = [1, 1_200, 7, MOST_DATAGRAM]
                .iter()
                .map(|len| Bytes::from(vec![u8::try_from(len % 251).unwrap(); *len]))
                .collect();
            let (mut write, mut written) = duplex(64 * 1024);
            let (give, mut source) = mpsc::channel(8);
            for datagram in &sent {
                give.try_send(datagram.clone()).unwrap();
            }
            drop(give);
            assert_eq!(send(&mut write, &mut source).await, Ending::Done);
            drop(write);
            let mut bytes = Vec::new();
            written.read_to_end(&mut bytes).await.unwrap();

            for size in [1, 3, 1_000, bytes.len()] {
                let (came, ending) = received(&bytes, size).await;
                assert_eq!((came, ending), (sent.clone(), Ending::Closed), "{size}");
            }
        });
    }

    #[test]
    fn an_empty_one_ends_it_and_one_that_is_cut_or_too_long_breaks_it() {
        runtime().unwrap().block_on(async {
            assert_eq!(
                received(&[1, 0, 9, 0, 0, 1, 0, 9], 8).await.1,
                Ending::Closed
            );
            assert_eq!(received(&[2, 0, 9], 8).await.1, Ending::Broken);
            let too_long = u16::try_from(MOST_DATAGRAM + 1).unwrap().to_le_bytes();
            let too_long = [&too_long[..], &[9; MOST_DATAGRAM + 1]].concat();
            assert_eq!(received(&too_long, 100).await, (Vec::new(), Ending::Broken));

            let (mut write, mut written) = duplex(64);
            let (give, mut source) = mpsc::channel(8);
            for datagram in [Bytes::from_static(&[9]), Bytes::new(), Bytes::new()] {
                give.try_send(datagram).unwrap();
            }
            assert_eq!(send(&mut write, &mut source).await, Ending::Done);
            drop(write);
            let mut bytes = Vec::new();
            written.read_to_end(&mut bytes).await.unwrap();
            assert_eq!(bytes, [1, 0, 9, 0, 0]);
        });
    }

    #[test]
    fn two_that_both_have_much_to_say_do_not_wait_for_each_other() {
        const EACH: usize = 1_000;
        runtime().unwrap().block_on(async {
            // Far less than either says before it is done.
            let (one, other) = duplex(4 * 1024);
            let heard = [(); 2].map(|()| AtomicUsize::new(0));
            let talk = async |stream, heard: &AtomicUsize| {
                let (give, mut source) = mpsc::channel(EACH);
                for _ in 0..EACH {
                    give.try_send(Bytes::from(vec![1; 1_200])).unwrap();
                }
                let came = |_| {
                    heard.fetch_add(1, Ordering::Relaxed);
                };
                exchange(stream, 1_000_000, Vec::new(), &mut source, came).await
            };
            let heard_all = async {
                while heard
                    .iter()
                    .any(|heard| heard.load(Ordering::Relaxed) < EACH)
                {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            tokio::select! {
                _ = talk(one, &heard[0]) => panic!("one ended"),
                _ = talk(other, &heard[1]) => panic!("the other ended"),
                done = timeout(PATIENCE / 2, heard_all) => {
                    assert!(done.is_ok(), "they heard {heard:?}");
                }
            }
        });
    }
}

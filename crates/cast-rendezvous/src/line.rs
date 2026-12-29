//! A connection between a machine and the server, message by message.

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

use crate::message::{LENGTH_LEN, MOST_LEN, Malformed, Message};

/// How long the other side may take to take one message, or to hear that the
/// connection ends. One that is slower holds up more than it is worth.
const PATIENCE: Duration = Duration::from_secs(10);

/// Bytes that are read at once.
pub(crate) const CHUNK: usize = 2 * MOST_LEN;

/// One side of a connection over `stream`.
#[derive(Debug)]
pub(crate) struct Line<S> {
    stream: S,
    /// What has arrived and was not taken: less than a message and a chunk.
    arrived: Vec<u8>,
}

/// How a connection ended.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LineError {
    #[error("the other side hung up")]
    Ended,
    #[error("the connection broke: {0}")]
    Broken(#[from] io::Error),
    #[error("the other side takes nothing any more")]
    Stalled,
    #[error(transparent)]
    Malformed(#[from] Malformed),
}

impl<S: AsyncRead + AsyncWrite + Unpin> Line<S> {
    pub(crate) fn over(stream: S) -> Self {
        Self {
            stream,
            arrived: Vec::new(),
        }
    }

    /// Waits for the next message. May be dropped and called again: what had
    /// arrived is kept.
    pub(crate) async fn next(&mut self) -> Result<Message, LineError> {
        loop {
            if let Some(message) = self.take()? {
                return Ok(message);
            }
            let mut chunk = [0; CHUNK];
            let read = match self.stream.read(&mut chunk).await {
                Ok(0) => return Err(LineError::Ended),
                // One that ended without a farewell of TLS has ended too.
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(LineError::Ended);
                }
                read => read?,
            };
            self.arrived.extend(&chunk[..read]);
        }
    }

    /// How many bytes have arrived and were not taken.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.arrived.len()
    }

    /// The next message, if it has arrived whole.
    fn take(&mut self) -> Result<Option<Message>, Malformed> {
        let Some((len, rest)) = self.arrived.split_first_chunk() else {
            return Ok(None);
        };
        let len = usize::from(u16::from_le_bytes(*len));
        if len > MOST_LEN {
            return Err(Malformed);
        }
        let Some(body) = rest.get(..len) else {
            return Ok(None);
        };
        let message = Message::read(body)?;
        self.arrived.drain(..LENGTH_LEN + len);
        Ok(Some(message))
    }

    /// Says `message`. One that is dropped while it does is not to be used
    /// any more.
    pub(crate) async fn say(&mut self, message: &Message) -> Result<(), LineError> {
        self.say_within(PATIENCE, message).await
    }

    /// Sends `bytes` as they are.
    #[cfg(test)]
    pub(crate) async fn write(&mut self, bytes: &[u8]) -> Result<(), LineError> {
        Ok(self.stream.write_all(bytes).await?)
    }

    async fn say_within(&mut self, patience: Duration, message: &Message) -> Result<(), LineError> {
        let written = message.written();
        let saying = async {
            self.stream.write_all(&written).await?;
            self.stream.flush().await
        };
        timeout(patience, saying)
            .await
            .map_err(|_| LineError::Stalled)??;
        Ok(())
    }

    /// The stream, once there are no messages on it any more, and what of it
    /// had arrived already.
    pub(crate) fn into_parts(self) -> (S, Vec<u8>) {
        (self.stream, self.arrived)
    }

    /// Ends the connection once what was said has left.
    pub(crate) async fn end(mut self) {
        let _ = timeout(PATIENCE, self.stream.shutdown()).await;
    }
}

impl Line<TlsStream<TcpStream>> {
    /// The address at which the server answered.
    pub(crate) fn server(&self) -> io::Result<SocketAddr> {
        self.stream.get_ref().0.peer_addr()
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::duplex;

    use super::*;

    fn run<T>(test: impl Future<Output = T>) -> T {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build();
        runtime.unwrap().block_on(test)
    }

    #[test]
    fn messages_arrive_one_by_one_however_they_are_cut_on_their_way() {
        run(async {
            let sent = [
                Message::Words(1, vec![1; 1_000]),
                Message::Beat,
                Message::Over(1),
            ];
            let bytes: Vec<u8> = sent.iter().flat_map(Message::written).collect();
            for size in [1, 7, 500, bytes.len()] {
                let (mut from, to) = duplex(64 * 1024);
                let mut line = Line::over(to);
                for piece in bytes.chunks(size) {
                    from.write_all(piece).await.unwrap();
                }
                drop(from);

                for message in &sent {
                    assert_eq!(line.next().await.unwrap(), *message);
                }
                assert!(matches!(line.next().await, Err(LineError::Ended)));
            }
        });
    }

    #[test]
    fn a_message_that_is_too_long_ends_the_connection_before_it_has_come() {
        run(async {
            let (mut from, to) = duplex(1_024);
            let too_long = u16::try_from(MOST_LEN + 1).unwrap();
            from.write_all(&too_long.to_le_bytes()).await.unwrap();

            let refused = Line::over(to).next().await;

            assert!(matches!(refused, Err(LineError::Malformed(_))));
        });
    }

    #[test]
    fn somebody_who_takes_nothing_is_not_waited_for_without_end() {
        run(async {
            let (_takes_nothing, to) = duplex(16);
            let mut line = Line::over(to);

            let stalled = line
                .say_within(Duration::from_millis(20), &Message::Words(1, vec![0; 100]))
                .await;

            assert!(matches!(stalled, Err(LineError::Stalled)));
        });
    }
}

//! Messages through a pipe that somebody else carries between two machines
//! which do not know each other yet, for the few words of a pairing.
//!
//! Over the pipe the two speak TLS with each other, in which each proves an
//! identity. That says who is there and not that it is who was meant, so
//! whoever carries the bytes may have put themselves in the middle: it is for
//! the pairing to find that out, which is about the two identities that this
//! gives (ADR 0085). Every message is reliable, and goes as its length in four
//! bytes, the lowest first, and then its bytes.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_core::going::By;
use cast_identity::{Fingerprint, Identity, tls};
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf, split};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};

use crate::{
    Connection, Delivery, HangUp, MessageReceiver, MessageSender, PromptSender, Received, Route,
    TransportError,
};

/// What the two name to each other in the TLS handshake. The number is the
/// version of what is said here, below the messages.
const ALPN: &[u8] = b"niquincast-pairing/1";

/// The name that TLS wants for the host. Nobody checks it.
const HOST_NAME: &str = "niquincast";

/// Largest message, either way: far more than any of a pairing has.
const MOST_LEN: usize = 4 * 1024;

const LENGTH_LEN: usize = 4;

/// How long the handshake may take, and the pipe to take a message.
const PATIENCE: Duration = Duration::from_secs(5);

const TAKES_NOTHING: &str = "the pipe takes nothing";

/// Speaks as the client that proves `identity` with whoever is at the other end
/// of `pipe` and calls [`accept`]. Returns the connection, and the identity that
/// the other side proved.
///
/// Must not be called inside an async runtime.
///
/// # Errors
///
/// Returns [`TransportError::Connect`] when nobody there proves an identity,
/// and [`TransportError::Setup`] when this side cannot begin.
pub fn connect(
    pipe: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    identity: &Identity,
) -> Result<(Connection, Fingerprint), TransportError> {
    let (inside, _) = tls::client(None, identity, &[ALPN]).map_err(setup_error)?;
    let name = ServerName::try_from(HOST_NAME).map_err(setup_error)?;
    let met = async {
        TlsConnector::from(Arc::new(inside))
            .connect(name, pipe)
            .await
    };
    established(async { met.await.map(TlsStream::from) })
}

/// The same for the host that proves `identity`, whose client calls
/// [`connect`].
///
/// # Errors
///
/// Like [`connect`].
pub fn accept(
    pipe: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    identity: &Identity,
) -> Result<(Connection, Fingerprint), TransportError> {
    let inside = tls::server(identity, &[ALPN]).map_err(setup_error)?;
    let met = async { TlsAcceptor::from(Arc::new(inside)).accept(pipe).await };
    established(async { met.await.map(TlsStream::from) })
}

fn established<P>(
    met: impl Future<Output = std::io::Result<TlsStream<P>>>,
) -> Result<(Connection, Fingerprint), TransportError>
where
    P: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let runtime = Builder::new_current_thread().enable_time().build();
    let runtime = runtime.map_err(setup_error)?;
    let met = runtime
        .block_on(async { timeout(PATIENCE, met).await })
        .map_err(|_| TransportError::Connect("the other machine did not go on".to_owned()))?
        .map_err(|error| TransportError::Connect(error.to_string()))?;
    let end = met.get_ref().1;
    // Over a stream of bytes, rustls lets in whoever names no protocol at all.
    let speaks_this = end.alpn_protocol() == Some(ALPN);
    let shown: &[CertificateDer<'_>] = end.peer_certificates().unwrap_or_default();
    let proved = tls::proved_by(shown).filter(|_| speaks_this);
    let peer = proved.ok_or_else(|| {
        TransportError::Connect("the other machine speaks another protocol".to_owned())
    })?;

    let (receive, send) = split(met);
    let line = Arc::new(Line {
        runtime,
        is_hung_up: watch::Sender::new(false),
    });
    let connection = Connection {
        sender: Box::new(Sender {
            line: Arc::clone(&line),
            send,
            is_closed: false,
        }),
        receiver: Box::new(Receiver {
            line,
            receive,
            heard: Vec::new(),
        }),
        route: Route::by(By::Server),
    };
    Ok((connection, peer))
}

fn setup_error(error: impl std::error::Error + Send + Sync + 'static) -> TransportError {
    TransportError::Setup(Box::new(error))
}

fn lost(why: impl fmt::Display) -> TransportError {
    TransportError::Lost(why.to_string())
}

/// What both halves share.
struct Line {
    /// Where they wait. It has no thread of its own.
    runtime: Runtime,
    is_hung_up: watch::Sender<bool>,
}

impl Line {
    /// Waits for `what` until it is done, or `patience` runs out, which is none,
    /// or somebody hangs up.
    fn wait_for<T>(
        &self,
        patience: Duration,
        what: impl Future<Output = T>,
    ) -> Result<Option<T>, TransportError> {
        let mut is_hung_up = self.is_hung_up.subscribe();
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = is_hung_up.wait_for(|&is| is) => Err(lost("this side hung up")),
                done = timeout(patience, what) => Ok(done.ok()),
            }
        })
    }
}

struct Sender<P> {
    line: Arc<Line>,
    send: WriteHalf<TlsStream<P>>,
    is_closed: bool,
}

impl<P: AsyncRead + AsyncWrite + Send + Unpin> MessageSender for Sender<P> {
    fn send(&mut self, _: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        if self.is_closed {
            return Err(TransportError::Closed);
        }
        let len = message.len();
        let too_large = TransportError::MessageTooLarge {
            len,
            limit: MOST_LEN,
        };
        let length = u32::try_from(len).ok().filter(|_| len <= MOST_LEN);
        let length = length.ok_or(too_large)?;
        let sending = async {
            self.send.write_all(&length.to_le_bytes()).await?;
            self.send.write_all(&message).await?;
            self.send.flush().await
        };
        let sent = self.line.wait_for(PATIENCE, sending)?;
        sent.ok_or_else(|| lost(TAKES_NOTHING))?.map_err(lost)
    }

    fn is_congested(&mut self) -> bool {
        false
    }

    fn capacity(&self) -> Option<u64> {
        None
    }

    fn was_interrupted(&mut self) -> bool {
        false
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        Box::new(Nowhere)
    }

    fn hang_up(&self) -> Box<dyn HangUp> {
        Box::new(Hook(Arc::clone(&self.line)))
    }

    /// Ends the connection once whoever carries the pipe has taken everything.
    /// More is not known of it here.
    fn close(&mut self) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.is_closed, true) {
            return Ok(());
        }
        let ended = self.line.wait_for(PATIENCE, self.send.shutdown())?;
        ended.ok_or_else(|| lost(TAKES_NOTHING))?.map_err(lost)
    }
}

/// Takes prompt messages, of which a pairing has none, and loses them.
struct Nowhere;

impl PromptSender for Nowhere {
    fn send(&mut self, _: Vec<u8>) -> Result<(), TransportError> {
        Ok(())
    }
}

struct Hook(Arc<Line>);

impl HangUp for Hook {
    fn hang_up(&self) {
        self.0.is_hung_up.send_replace(true);
    }
}

struct Receiver<P> {
    line: Arc<Line>,
    receive: ReadHalf<TlsStream<P>>,
    /// What has arrived and was not taken: less than a message, and what came
    /// with it.
    heard: Vec<u8>,
}

impl<P: AsyncRead + AsyncWrite + Send + Unpin> MessageReceiver for Receiver<P> {
    fn recv(&mut self, patience: Duration) -> Result<Received, TransportError> {
        let deadline = Instant::now() + patience;
        loop {
            if let Some(message) = next_of(&mut self.heard)? {
                return Ok(Received::Message(message, Instant::now()));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            // Nothing is lost of a read that is given up.
            let reading = self.receive.read_buf(&mut self.heard);
            let read = self.line.wait_for(left, reading)?;
            match read {
                None => return Ok(Received::TimedOut),
                Some(Ok(0)) if self.heard.is_empty() => return Ok(Received::Ended),
                Some(Ok(0)) => return Err(lost("it ended within a message")),
                Some(Ok(_)) => {}
                Some(Err(error)) => return Err(lost(error)),
            }
        }
    }
}

/// Takes the first message out of `heard`, if it is there whole.
fn next_of(heard: &mut Vec<u8>) -> Result<Option<Vec<u8>>, TransportError> {
    let Some((length, rest)) = heard.split_first_chunk::<LENGTH_LEN>() else {
        return Ok(None);
    };
    let len = usize::try_from(u32::from_le_bytes(*length)).unwrap_or(usize::MAX);
    if len > MOST_LEN {
        return Err(TransportError::BrokenRules("a message is too large"));
    }
    if rest.len() < len {
        return Ok(None);
    }
    let message = rest[..len].to_vec();
    heard.drain(..LENGTH_LEN + len);
    Ok(Some(message))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use tokio::io::{DuplexStream, duplex};

    use super::*;

    /// Longer than anything here takes.
    const LONG: Duration = Duration::from_secs(20);

    fn identities() -> [Identity; 2] {
        [(); 2].map(|()| Identity::generate().unwrap())
    }

    /// A client and a host through a pipe with less room than a message may
    /// have, and what each learned of the other.
    fn joined(client: &Identity, host: &Identity) -> [(Connection, Fingerprint); 2] {
        let (near, far) = duplex(2 * 1024);
        thread::scope(|scope| {
            let accepted = scope.spawn(|| accept(far, host).unwrap());
            let connected = connect(near, client).unwrap();
            [connected, accepted.join().unwrap()]
        })
    }

    fn message_of(connection: &mut Connection) -> Vec<u8> {
        match connection.receiver.recv(LONG) {
            Ok(Received::Message(message, _)) => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn each_learns_who_the_other_is_and_messages_keep_their_bounds() {
        let [client, host] = identities();

        let [(mut near, met_by_client), (mut far, met_by_host)] = joined(&client, &host);

        assert_eq!(met_by_client, host.fingerprint());
        assert_eq!(met_by_host, client.fingerprint());
        let messages = [vec![], vec![1; MOST_LEN], vec![2, 3]];
        thread::scope(|scope| {
            scope.spawn(|| {
                for message in &messages {
                    near.sender
                        .send(Delivery::Reliable, message.clone())
                        .unwrap();
                }
            });
            for message in &messages {
                assert_eq!(message_of(&mut far), *message);
            }
        });
        let silent = far.receiver.recv(Duration::ZERO).unwrap();
        assert_eq!(silent, Received::TimedOut);
    }

    #[test]
    fn the_end_is_in_order_only_if_the_other_side_closed() {
        let [client, host] = identities();

        let [(mut near, _), (mut far, _)] = joined(&client, &host);
        near.sender.close().unwrap();
        assert_eq!(far.receiver.recv(LONG).unwrap(), Received::Ended);
        let after = near.sender.send(Delivery::Reliable, vec![1]);
        assert!(matches!(after, Err(TransportError::Closed)));

        // As whoever carries the pipe can have it end at any time.
        let [(near, _), (mut far, _)] = joined(&client, &host);
        drop(near);
        let cut = far.receiver.recv(LONG);
        assert!(matches!(cut, Err(TransportError::Lost(_))), "{cut:?}");
    }

    #[test]
    fn whoever_hangs_up_ends_a_wait() {
        let [client, host] = identities();
        let [(mut near, _), _far] = joined(&client, &host);
        let hook = near.sender.hang_up();

        let waited = thread::scope(|scope| {
            let waiting = scope.spawn(|| near.receiver.recv(LONG));
            hook.hang_up();
            waiting.join().unwrap()
        });

        assert!(matches!(waited, Err(TransportError::Lost(_))), "{waited:?}");
    }

    #[test]
    fn a_message_beyond_the_limit_is_neither_sent_nor_taken() {
        let [client, host] = identities();
        let [(mut near, _), _far] = joined(&client, &host);

        let sent = near.sender.send(Delivery::Reliable, vec![0; MOST_LEN + 1]);

        assert!(matches!(sent, Err(TransportError::MessageTooLarge { .. })));
        for length in [MOST_LEN + 1, u32::MAX as usize] {
            let mut said = u32::try_from(length).unwrap().to_le_bytes().to_vec();
            let taken = next_of(&mut said);
            assert!(matches!(taken, Err(TransportError::BrokenRules(_))));
        }
    }

    #[test]
    fn whoever_does_not_name_the_protocol_is_turned_away() {
        let [client, host] = identities();
        let (near, far) = duplex(1024);
        let (inside, _) = tls::client(None, &client, &[]).unwrap();
        let connecting = async move {
            let name = ServerName::try_from(HOST_NAME).unwrap();
            let connector = TlsConnector::from(Arc::new(inside));
            let met: std::io::Result<tokio_rustls::client::TlsStream<DuplexStream>> =
                connector.connect(name, near).await;
            // Until the other side has made up its mind.
            let _ = met.unwrap().read_u8().await;
        };

        let accepted = thread::scope(|scope| {
            scope.spawn(|| {
                let runtime = Builder::new_current_thread().build().unwrap();
                runtime.block_on(connecting);
            });
            accept(far, &host).map(drop)
        });

        let Err(TransportError::Connect(why)) = accepted else {
            panic!("{accepted:?}");
        };
        assert!(why.contains("another protocol"), "{why}");
    }
}

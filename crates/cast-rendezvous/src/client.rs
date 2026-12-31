//! The side of a client: asks the server for a host.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use cast_identity::{Fingerprint, Identity};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf, duplex};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

use crate::Met;
use crate::address::ServerAddress;
use crate::carry::{PIPE_ROOM, QUEUE, carry};
use crate::line::{Line, LineError};
use crate::message::{ANSWER_TIME, Message, ONLY_VISIT};
use crate::name::ShortName;
use crate::reach::{ReachError, Reaching, runtime};
use crate::relay::{self, Pass, RelayError};

/// How long the server is waited for beyond the time in which it answers.
const ON_ITS_WAY: Duration = Duration::from_secs(5);

/// What a server did that does not keep to what is said here.
const SOMETHING_ELSE: &str = "it said something else";

/// Reasons why a client does not find a host.
#[derive(Debug, thiserror::Error)]
pub enum FindError {
    /// The server cannot be reached.
    #[error(transparent)]
    Server(#[from] ReachError),
    /// The server does not say which of these it is, nor does it know.
    #[error(
        "the host is not there, or does not know this machine: it has to run, be connected to \
         the same server, and be paired with this machine"
    )]
    NotThere,
    /// The same of a host that was asked for by a name.
    #[error(
        "no host has this name: it has one for as long as it shows a code and is connected to the \
         same server, and another with each code"
    )]
    NoSuchName,
    /// The server left before it had answered.
    #[error("the server ended the connection before it had answered: {0}")]
    HungUp(String),
    /// The host was found, and the server passes nothing on between the two.
    #[error("the host was found, and there is no way to it through the server")]
    Relay(#[from] RelayError),
    /// This side could not begin.
    #[error("what it takes to ask could not be set up")]
    Setup(#[from] io::Error),
}

/// This side's end of the pipe to a host that knows it.
///
/// Nobody has proved yet that it is the host that is at the other end, and
/// the server reads what goes through. It lasts for some seconds and carries
/// some kilobytes: enough to agree on a way that needs no server.
#[derive(Debug)]
pub struct Introduction {
    pipe: DuplexStream,
    /// What carries it. There until this is dropped.
    runtime: Option<Runtime>,
}

/// Asks the server at `server` for the host that proves `host`, as the client
/// that proves `identity`. The server says whether it gives the two a pipe or
/// a relay.
///
/// Blocks for some seconds at the most. Must not be called inside an async
/// runtime.
///
/// # Errors
///
/// Returns a [`FindError`] when the server cannot be reached, the host is not
/// there, it does not know this client, or the two do not meet at the relay.
pub fn find(
    server: &ServerAddress,
    host: Fingerprint,
    identity: &Identity,
) -> Result<Met<Introduction>, FindError> {
    let reaching = Arc::new(Reaching::of(server.clone(), identity)?);
    let runtime = runtime()?;
    let asked = runtime.block_on(async {
        let mut line = reaching.connect().await?;
        let Some(pass) = ask(&mut line, &Message::Ask(host)).await? else {
            let (pipe, other_end) = duplex(PIPE_ROOM);
            tokio::spawn(carry_over(line, other_end));
            return Ok(Met::Pipe(pipe));
        };
        let server = line.server()?;
        line.end().await;
        let relayed = relay::enter(Arc::clone(&reaching), server, pass);
        Ok(Met::Relay(relayed.await?))
    });
    let relayed = match asked {
        Ok(Met::Pipe(pipe)) => {
            return Ok(Met::Pipe(Introduction {
                pipe,
                runtime: Some(runtime),
            }));
        }
        Ok(Met::Relay(relayed)) => Ok(Met::Relay(relayed)),
        Err(error) => Err(error),
    };
    // The system may still look up the name of the server.
    runtime.shutdown_background();
    relayed
}

/// Asks the server at `server` for the host that has `name` now, because it
/// pairs, as the client that proves `identity`. Whoever has the name may come,
/// so nothing is to be said in the pipe but what finds out who is there.
///
/// Blocks for some seconds at the most. Must not be called inside an async
/// runtime.
///
/// # Errors
///
/// Returns a [`FindError`] when the server cannot be reached, or no host has
/// that name: it may be mistyped, or have been tried too often.
pub fn find_by_name(
    server: &ServerAddress,
    name: ShortName,
    identity: &Identity,
) -> Result<Introduction, FindError> {
    let reaching = Reaching::of(server.clone(), identity)?;
    let runtime = runtime()?;
    let asked = runtime.block_on(async {
        let mut line = reaching.connect().await?;
        match ask(&mut line, &Message::AskByName(name)).await {
            Ok(None) => {}
            // Who pairs is given no relay.
            Ok(Some(_)) => return Err(FindError::HungUp(SOMETHING_ELSE.to_owned())),
            Err(FindError::NotThere) => return Err(FindError::NoSuchName),
            Err(error) => return Err(error),
        }
        let (pipe, other_end) = duplex(PIPE_ROOM);
        tokio::spawn(carry_over(line, other_end));
        Ok(pipe)
    });
    match asked {
        Ok(pipe) => Ok(Introduction {
            pipe,
            runtime: Some(runtime),
        }),
        Err(error) => {
            runtime.shutdown_background();
            Err(error)
        }
    }
}

/// Asks for a host with the message `asks`. Returns the pass to a relay, if the
/// two are not given a pipe over this `line`.
async fn ask(
    line: &mut Line<TlsStream<TcpStream>>,
    asks: &Message,
) -> Result<Option<Pass>, FindError> {
    let hung_up = |error: LineError| FindError::HungUp(error.to_string());
    line.say(asks).await.map_err(hung_up)?;
    match timeout(ANSWER_TIME + ON_ITS_WAY, line.next()).await {
        Ok(Ok(Message::Answer(ONLY_VISIT))) => Ok(None),
        Ok(Ok(Message::Relay(ONLY_VISIT, pass))) => Ok(Some(pass)),
        Ok(Ok(Message::NotThere)) => Err(FindError::NotThere),
        Ok(Ok(_)) => Err(FindError::HungUp(SOMETHING_ELSE.to_owned())),
        Ok(Err(error)) => Err(hung_up(error)),
        Err(_) => Err(FindError::HungUp("it said nothing".to_owned())),
    }
}

/// Carries `pipe` over `line` until either ends.
async fn carry_over(mut line: Line<TlsStream<TcpStream>>, pipe: DuplexStream) {
    let (say, mut to_say) = mpsc::channel(QUEUE);
    let (hear, heard) = mpsc::channel(QUEUE);
    tokio::spawn(async move { carry(pipe, ONLY_VISIT, heard, &say).await });
    loop {
        tokio::select! {
            said = to_say.recv() => {
                let Some(message) = said else { break };
                if line.say(&message).await.is_err() {
                    return;
                }
            }
            came = line.next() => {
                let Ok(Message::Words(ONLY_VISIT, words)) = came else { break };
                if hear.try_send(words).is_err() {
                    break;
                }
            }
        }
    }
    line.end().await;
}

impl AsyncRead for Introduction {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_read(context, buffer)
    }
}

impl AsyncWrite for Introduction {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.pipe).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_shutdown(context)
    }
}

impl Drop for Introduction {
    fn drop(&mut self) {
        // It may be let go of inside a runtime, where nothing may wait for
        // another to end.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

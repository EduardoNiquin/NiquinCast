//! The side of a host: stays connected to the server, to be found.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_identity::{Fingerprint, Identity};
use tokio::io::{DuplexStream, duplex};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};
use tokio_rustls::client::TlsStream;

use crate::address::ServerAddress;
use crate::carry::{PIPE_ROOM, QUEUE, carry};
use crate::line::{Line, LineError};
use crate::message::{BEAT_INTERVAL, Message, SILENCE};
use crate::reach::{ReachError, Reaching, runtime};

/// How many clients are attended to at once, those included of which it is
/// being looked up whether the host knows them. The server decides how many
/// it says there are, and it is not trusted.
const MOST_VISITS: usize = 8;

/// How long a host waits before it connects again: after a connection that
/// lasted, and then twice as long after every one that did not, up to
/// [`LONGEST_WAIT`].
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_mins(1);

/// How long a connection has to last for the waits to begin anew. Another
/// host with the identity of this one takes its place at the server, and the
/// two must not take it from each other all the time.
const LASTED: Duration = Duration::from_mins(1);

/// Reasons why a host cannot begin to be found.
#[derive(Debug, thiserror::Error)]
pub enum PresenceError {
    /// The identity of the host cannot be used.
    #[error(transparent)]
    Identity(#[from] ReachError),
    /// What it takes could not be set up.
    #[error("what it takes to stay connected to the server could not be set up")]
    Setup(#[from] io::Error),
}

/// Keeps a host connected to a server, so that the clients it knows find it.
///
/// It connects in the background, and again whenever the connection is lost,
/// for as long as this lives. The log says when that changes. Nothing else of
/// the host depends on it: a stream that has begun goes on without a server.
#[derive(Debug)]
pub struct Presence {
    /// There until this is dropped.
    runtime: Option<Runtime>,
}

impl Presence {
    /// Has the host that proves `identity` found through the server at
    /// `server`.
    ///
    /// When the server says that a client asks for the host, `is_known` is
    /// asked whether the host knows it, on a thread that may block. To one
    /// that it does not know nothing is said, not even that the host is
    /// there. For one that it does, `meet` is given this side's end of a pipe
    /// to it, and has to return at once. Nobody has proved yet that it is
    /// that client: the server says so. The pipe lasts for some seconds and
    /// carries some kilobytes.
    ///
    /// # Errors
    ///
    /// Returns a [`PresenceError`] when this side cannot begin. That the
    /// server is not there is none: it may come.
    pub fn begin(
        server: ServerAddress,
        identity: &Identity,
        is_known: impl Fn(Fingerprint) -> bool + Send + Sync + 'static,
        meet: impl Fn(DuplexStream) + Send + Sync + 'static,
    ) -> Result<Self, PresenceError> {
        let reaching = Reaching::of(server, identity)?;
        let host = Arc::new(Host {
            is_known: Box::new(is_known),
            meet: Box::new(meet),
        });
        let runtime = runtime()?;
        runtime.spawn(stay_there(reaching, host));
        Ok(Self {
            runtime: Some(runtime),
        })
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        // The system may still look up a name or a client.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// What a host does for those who ask for it.
struct Host {
    is_known: Box<dyn Fn(Fingerprint) -> bool + Send + Sync>,
    meet: Box<dyn Fn(DuplexStream) + Send + Sync>,
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

/// Connects to the server again and again.
async fn stay_there(reaching: Reaching, host: Arc<Host>) {
    let mut waits = Waits::default();
    // A server that is away for a week is said to be so once.
    let mut is_said = false;
    loop {
        let why = match reaching.connect().await {
            Ok(line) => {
                let since = Instant::now();
                let ended = be_there(line, &host, || {
                    is_said = false;
                    tracing::info!("the clients that are paired find this host through the server");
                })
                .await;
                if since.elapsed() >= LASTED {
                    waits = Waits::default();
                }
                ended.to_string()
            }
            Err(error) => error.to_string(),
        };
        let wait = waits.next_wait();
        if is_said {
            tracing::debug!(why, ?wait, "the server is still not there");
        } else {
            is_said = true;
            tracing::warn!(
                why,
                "nobody finds this host through the server; it is tried again until it is there"
            );
        }
        sleep(wait).await;
    }
}

/// Is there to be asked for over `line` until that ends, and calls `begun`
/// once the server has said something. Returns why it ended.
async fn be_there(
    mut line: Line<TlsStream<TcpStream>>,
    host: &Arc<Host>,
    begun: impl FnOnce(),
) -> LineError {
    if let Err(error) = line.say(&Message::Here).await {
        return error;
    }
    let mut begun = Some(begun);
    let mut visits = Visits {
        host: Arc::clone(host),
        open: HashMap::new(),
    };
    // Every visit has the first end of it, and this keeps one.
    let (say, mut to_say) = mpsc::channel(QUEUE);
    let mut beats = interval(BEAT_INTERVAL);
    beats.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut heard_at = tokio::time::Instant::now();
    loop {
        let said = tokio::select! {
            _ = beats.tick() => Message::Beat,
            Some(message) = to_say.recv() => message,
            came = timeout(SILENCE.saturating_sub(heard_at.elapsed()), line.next()) => {
                let message = match came {
                    Ok(Ok(message)) => message,
                    Ok(Err(error)) => return error,
                    Err(_) => return LineError::Stalled,
                };
                heard_at = tokio::time::Instant::now();
                if let Some(begun) = begun.take() {
                    begun();
                }
                visits.take(message, &say);
                continue;
            }
        };
        if let Err(error) = line.say(&said).await {
            return error;
        }
    }
}

/// The clients that ask for the host.
struct Visits {
    host: Arc<Host>,
    /// Where the words of each go, by its number. Closed once it is over.
    open: HashMap<u32, mpsc::Sender<Vec<u8>>>,
}

impl Visits {
    /// Does what the server says, and leaves with `say` what there is to say
    /// to it.
    fn take(&mut self, message: Message, say: &mpsc::Sender<Message>) {
        match message {
            Message::Asked(visit, client) => {
                self.open.retain(|_, words| !words.is_closed());
                if self.open.len() >= MOST_VISITS {
                    tracing::debug!("the server says that too many clients ask at once");
                    return;
                }
                let (words, heard) = mpsc::channel(QUEUE);
                self.open.insert(visit, words);
                let host = Arc::clone(&self.host);
                tokio::spawn(attend(host, client, visit, heard, say.clone()));
            }
            Message::Words(visit, words) => {
                let end = self.open.get(&visit);
                // One that takes nothing is over.
                if end.is_some_and(|end| end.try_send(words).is_err()) {
                    self.open.remove(&visit);
                }
            }
            Message::Over(visit) => {
                self.open.remove(&visit);
            }
            // The rest is not for a host, and does it no harm.
            _ => {}
        }
    }
}

/// Attends to `client`, if the host knows it.
async fn attend(
    host: Arc<Host>,
    client: Fingerprint,
    visit: u32,
    words: mpsc::Receiver<Vec<u8>>,
    say: mpsc::Sender<Message>,
) {
    let looking = Arc::clone(&host);
    let known = tokio::task::spawn_blocking(move || (looking.is_known)(client)).await;
    if !known.unwrap_or(false) {
        // The server is not told either: it finds out by the silence.
        tracing::debug!("a client that is not known asks for this host");
        return;
    }
    if say.send(Message::Answer(visit)).await.is_err() {
        return;
    }
    let (pipe, other_end) = duplex(PIPE_ROOM);
    (host.meet)(other_end);
    carry(pipe, visit, words, &say).await;
    let _ = say.send(Message::Over(visit)).await;
}

/// How long to wait before each connection.
#[derive(Debug)]
struct Waits {
    next: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self { next: FIRST_WAIT }
    }
}

impl Waits {
    fn next_wait(&mut self) -> Duration {
        let wait = self.next;
        self.next = (wait * 2).min(LONGEST_WAIT);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_stays_away_is_looked_for_less_and_less_often() {
        let mut waits = Waits::default();

        let seconds: Vec<u64> = (0..8).map(|_| waits.next_wait().as_secs()).collect();

        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60]);
    }
}

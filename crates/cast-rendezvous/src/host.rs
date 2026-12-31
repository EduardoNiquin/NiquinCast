//! The side of a host: stays connected to the server, to be found.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cast_identity::{Fingerprint, Identity};
use tokio::io::{DuplexStream, duplex};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};
use tokio_rustls::client::TlsStream;

use crate::Met;
use crate::address::ServerAddress;
use crate::carry::{PIPE_ROOM, QUEUE, carry};
use crate::line::{Line, LineError};
use crate::message::{ANSWER_TIME, BEAT_INTERVAL, Message, SILENCE};
use crate::name::ShortName;
use crate::reach::{ReachError, Reaching, runtime};
use crate::relay::{self, Pass};

/// How many clients are attended to at once, those included of which it is
/// being looked up whether the host knows them. The server decides how many
/// it says there are, and it is not trusted: what counts is what the host
/// still does for them, whatever the server says is over.
const MOST_VISITS: usize = 8;

/// How many of those may be clients that asked by the name of the host, whom it
/// does not know. They leave room for those that it does.
const MOST_STRANGERS: usize = 2;

/// How often a host looks whether it shows a code, for which it wants a name.
const LOOK_INTERVAL: Duration = Duration::from_millis(250);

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

/// What a host does for clients that it does not know, while it shows a code.
pub struct Strangers {
    /// Tells which invitation is open, by a number that each has for itself, if
    /// one is. It is asked for some times a second.
    pub invitation: Box<dyn Fn() -> Option<u64> + Send + Sync>,
    /// Is given this side's end of a pipe to a client that asked for this host
    /// by its name, and has to return at once. Who that is it has yet to prove.
    pub meet: Box<dyn Fn(DuplexStream) + Send + Sync>,
}

impl fmt::Debug for Strangers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Strangers").finish_non_exhaustive()
    }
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
    said: Arc<Said>,
}

/// How a host stands with its server, for whoever wants to know.
#[derive(Debug, Default)]
struct Said {
    is_connected: AtomicBool,
    name: Mutex<Option<ShortName>>,
}

impl Said {
    fn is_named(&self, name: Option<ShortName>) {
        *self.name.lock().unwrap_or_else(PoisonError::into_inner) = name;
    }
}

impl Presence {
    /// Has the host that proves `identity` found through the server at
    /// `server`.
    ///
    /// When the server says that a client asks for the host, `is_known` is
    /// asked whether the host knows it, on a thread that may block. To one
    /// that it does not know nothing is said, not even that the host is
    /// there. For one that it does, `meet` is given it and this side's end of a pipe
    /// to it, or of a relay, as the server says, and has to return at once.
    /// Nobody has proved yet that it is that client. The pipe lasts for some
    /// seconds and carries some kilobytes.
    ///
    /// If there is something to do for `strangers`, the host has a
    /// [name](Self::name) for as long as an invitation is open.
    ///
    /// # Errors
    ///
    /// Returns a [`PresenceError`] when this side cannot begin. That the
    /// server is not there is none: it may come.
    pub fn begin(
        server: ServerAddress,
        identity: &Identity,
        is_known: impl Fn(Fingerprint) -> bool + Send + Sync + 'static,
        meet: impl Fn(Fingerprint, Met<DuplexStream>) + Send + Sync + 'static,
        strangers: Option<Strangers>,
    ) -> Result<Self, PresenceError> {
        let host = Arc::new(Host {
            reaching: Arc::new(Reaching::of(server, identity)?),
            is_known: Box::new(is_known),
            meet: Box::new(meet),
            places: Arc::new(Semaphore::new(MOST_VISITS)),
            strangers,
            for_strangers: Arc::new(Semaphore::new(MOST_STRANGERS)),
        });
        let runtime = runtime()?;
        let said = Arc::<Said>::default();
        runtime.spawn(stay_there(host, Arc::clone(&said)));
        Ok(Self {
            runtime: Some(runtime),
            said,
        })
    }

    /// Whether the host is connected to the server at this moment.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.said.is_connected.load(Ordering::Relaxed)
    }

    /// The name by which a client can ask for the host at this moment that it
    /// does not know, if an invitation is open and the server has given it one.
    #[must_use]
    pub fn name(&self) -> Option<ShortName> {
        *self
            .said
            .name
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The same, for whoever has just invited somebody: waits for it for as long
    /// as `patience` lasts.
    #[must_use]
    pub fn name_within(&self, patience: Duration) -> Option<ShortName> {
        let deadline = Instant::now() + patience;
        loop {
            let name = self.name();
            if name.is_some() || Instant::now() >= deadline {
                return name;
            }
            std::thread::sleep(LOOK_INTERVAL / 5);
        }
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
    reaching: Arc<Reaching>,
    is_known: Box<dyn Fn(Fingerprint) -> bool + Send + Sync>,
    meet: Box<dyn Fn(Fingerprint, Met<DuplexStream>) + Send + Sync>,
    /// Places for clients that are attended to. They are those of the host
    /// and not of a connection: a lookup goes on when that ends.
    places: Arc<Semaphore>,
    strangers: Option<Strangers>,
    /// Places for clients that the host does not know, beside those.
    for_strangers: Arc<Semaphore>,
}

impl Host {
    /// Which invitation is open, if one is.
    fn invitation(&self) -> Option<u64> {
        (self.strangers.as_ref()?.invitation)()
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

/// Connects to the server again and again, and has it `said` how it stands.
async fn stay_there(host: Arc<Host>, said: Arc<Said>) {
    let mut waits = Waits::default();
    // A server that is away for a week is said to be so once.
    let mut is_said = false;
    loop {
        let why = match host.reaching.connect().await {
            Ok(line) => {
                let since = Instant::now();
                let ended = be_there(line, &host, &said, || {
                    is_said = false;
                    said.is_connected.store(true, Ordering::Relaxed);
                    tracing::info!("the clients that are paired find this host through the server");
                })
                .await;
                said.is_connected.store(false, Ordering::Relaxed);
                said.is_named(None);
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
/// once the server has said something. The name that the server gives the host is
/// `said`. Returns why it ended.
async fn be_there(
    mut line: Line<TlsStream<TcpStream>>,
    host: &Arc<Host>,
    own: &Said,
    begun: impl FnOnce(),
) -> LineError {
    if let Err(error) = line.say(&Message::Here).await {
        return error;
    }
    let mut begun = Some(begun);
    let server = match line.server() {
        Ok(server) => server,
        Err(error) => return error.into(),
    };
    let mut visits = Visits {
        host: Arc::clone(host),
        server,
        open: HashMap::new(),
    };
    // Every visit has the first end of it, and this keeps one.
    let (say, mut to_say) = mpsc::channel(QUEUE);
    let mut beats = interval(BEAT_INTERVAL);
    beats.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut looks = interval(LOOK_INTERVAL);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // The invitation for which the server was last asked for a name.
    let mut invited = None;
    let mut heard_at = tokio::time::Instant::now();
    loop {
        let said = tokio::select! {
            _ = beats.tick() => Message::Beat,
            _ = looks.tick() => {
                let open = host.invitation();
                if open == invited {
                    continue;
                }
                // The name of one that is over is not to be typed any more.
                own.is_named(None);
                invited = open;
                if open.is_some() { Message::Invite } else { Message::Uninvite }
            }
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
                if let Message::Invited(name) = message {
                    own.is_named(invited.is_some().then_some(name));
                } else {
                    visits.take(message, &say);
                }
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
    /// Where the server answered, and its relay does.
    server: SocketAddr,
    /// Where what the server says of each goes, by its number.
    open: HashMap<u32, Told>,
}

/// Where goes what the server says of one client. Closed once it is over.
struct Told {
    /// What the client says in the pipe.
    words: mpsc::Sender<Vec<u8>>,
    /// What carries the two, which is said once: the relay for which this is
    /// the pass, or the pipe.
    carried_by: Option<oneshot::Sender<Option<Pass>>>,
}

impl Visits {
    /// Does what the server says, and leaves with `say` what there is to say
    /// to it.
    fn take(&mut self, message: Message, say: &mpsc::Sender<Message>) {
        match message {
            Message::Asked(visit, client) => self.asked(visit, Some(client), say),
            Message::AskedByName(visit) => self.asked(visit, None, say),
            Message::Words(visit, words) => {
                let told = self.open.get(&visit);
                // One that takes nothing is over.
                if told.is_some_and(|told| told.words.try_send(words).is_err()) {
                    self.open.remove(&visit);
                }
            }
            Message::Answer(visit) => self.carried_by(visit, None),
            Message::Relay(visit, pass) => self.carried_by(visit, Some(pass)),
            Message::Over(visit) => {
                self.open.remove(&visit);
            }
            // The rest is not for a host, and does it no harm.
            _ => {}
        }
    }

    /// Attends to `client`, or to one that asks by the name of the host if that
    /// is none, whose `visit` the server has announced, if there is a place for
    /// it.
    fn asked(&mut self, visit: u32, client: Option<Fingerprint>, say: &mpsc::Sender<Message>) {
        self.open.retain(|_, told| !told.words.is_closed());
        if self.open.contains_key(&visit) {
            tracing::debug!("the server says again that a client asks");
            return;
        }
        let places = match client {
            Some(_) => &self.host.places,
            None => &self.host.for_strangers,
        };
        let Ok(place) = Arc::clone(places).try_acquire_owned() else {
            tracing::debug!("the server says that too many clients ask at once");
            return;
        };
        let (words, heard) = mpsc::channel(QUEUE);
        let (carried_by, answer) = oneshot::channel();
        let told = Told {
            words,
            carried_by: Some(carried_by),
        };
        self.open.insert(visit, told);
        let asking = Asking {
            client,
            visit,
            server: self.server,
            words: heard,
            carried_by: answer,
        };
        let host = Arc::clone(&self.host);
        tokio::spawn(attend(host, place, asking, say.clone()));
    }

    fn carried_by(&mut self, visit: u32, relay: Option<Pass>) {
        let told = self.open.get_mut(&visit);
        if let Some(tell) = told.and_then(|told| told.carried_by.take()) {
            let _ = tell.send(relay);
        }
    }
}

/// A client that asks for the host.
struct Asking {
    /// Who it is, unless it asked by the name of the host.
    client: Option<Fingerprint>,
    visit: u32,
    server: SocketAddr,
    words: mpsc::Receiver<Vec<u8>>,
    carried_by: oneshot::Receiver<Option<Pass>>,
}

/// Attends to the client that is `asking`, if the host knows it or has invited
/// somebody whom it does not, and gives `place` back when nothing is done for it
/// any more.
async fn attend(
    host: Arc<Host>,
    place: OwnedSemaphorePermit,
    asking: Asking,
    say: mpsc::Sender<Message>,
) {
    let Asking {
        client,
        visit,
        server,
        words,
        carried_by,
    } = asking;
    let looking = Arc::clone(&host);
    // The place goes with the lookup, which ends when it does and not when
    // somebody stops waiting for it.
    let looked_up = tokio::task::spawn_blocking(move || {
        let is_met = match client {
            Some(client) => (looking.is_known)(client),
            None => looking.invitation().is_some(),
        };
        is_met.then_some(place)
    });
    let Ok(Some(_place)) = looked_up.await else {
        // The server is not told either: it finds out by the silence.
        tracing::debug!("a client that is not known asks for this host");
        return;
    };
    if say.send(Message::Answer(visit)).await.is_err() {
        return;
    }
    match (timeout(ANSWER_TIME, carried_by).await, client) {
        (Ok(Ok(Some(pass))), Some(client)) => {
            match relay::enter(Arc::clone(&host.reaching), server, pass).await {
                Ok(relayed) => (host.meet)(client, Met::Relay(relayed)),
                Err(error) => tracing::debug!(%error, "a client did not come by the relay"),
            }
        }
        (Ok(Ok(None)), client) => {
            let (pipe, other_end) = duplex(PIPE_ROOM);
            match (client, &host.strangers) {
                (Some(client), _) => (host.meet)(client, Met::Pipe(other_end)),
                (None, Some(strangers)) => (strangers.meet)(other_end),
                (None, None) => return,
            }
            carry(pipe, visit, words, &say).await;
            let _ = say.send(Message::Over(visit)).await;
        }
        // The client has left, or the server says nothing more of it. Or it
        // has a relay for one that the host does not know, which it meets in a
        // pipe alone.
        _ => {}
    }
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, RwLock};

    use super::*;
    use crate::nonsense::{EACH, Numbers, PATIENCE};

    /// Long enough for lookups to begin that should not.
    const A_MOMENT: Duration = Duration::from_millis(300);

    /// Where nobody is.
    const SERVER: SocketAddr =
        SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 9);

    /// What it takes to connect there.
    fn nowhere() -> Arc<Reaching> {
        let identity = Identity::generate().unwrap();
        let server = format!("{SERVER}/{}", identity.fingerprint());
        Arc::new(Reaching::of(server.parse().unwrap(), &identity).unwrap())
    }

    /// Waits until `is_so`.
    fn wait_until(is_so: impl Fn() -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !is_so() {
            assert!(Instant::now() < deadline, "it does not come to that");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A host that looks up every client for as long as `gate` is held, and
    /// how many lookups it has begun.
    fn host_that_waits_for(gate: &Arc<RwLock<()>>) -> (Arc<Host>, Arc<AtomicUsize>) {
        let begun = Arc::new(AtomicUsize::new(0));
        let (gate, count) = (Arc::clone(gate), Arc::clone(&begun));
        let host = Host {
            reaching: nowhere(),
            is_known: Box::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                drop(gate.read());
                false
            }),
            meet: Box::new(|_, _| {}),
            places: Arc::new(Semaphore::new(MOST_VISITS)),
            strangers: None,
            for_strangers: Arc::new(Semaphore::new(MOST_STRANGERS)),
        };
        (Arc::new(host), begun)
    }

    fn visits_to(host: &Arc<Host>) -> Visits {
        Visits {
            host: Arc::clone(host),
            server: SERVER,
            open: HashMap::new(),
        }
    }

    /// How many lookups run at once when a server has said what `says` makes
    /// of each number, one connection for each of `connections`.
    fn lookups_when_a_server(connections: usize, says: impl Fn(u32) -> Vec<Message>) -> usize {
        let gate = Arc::new(RwLock::new(()));
        let (host, begun) = host_that_waits_for(&gate);
        let runtime = runtime().unwrap();
        let held = gate.write().unwrap();
        let (say, _to_say) = mpsc::channel(QUEUE);
        runtime.block_on(async {
            for _ in 0..connections {
                let mut visits = visits_to(&host);
                for number in 0..100 {
                    for message in says(number) {
                        visits.take(message, &say);
                    }
                }
            }
        });
        let taken = MOST_VISITS - host.places.available_permits();
        wait_until(|| begun.load(Ordering::SeqCst) >= taken);
        std::thread::sleep(A_MOMENT);
        let at_once = begun.load(Ordering::SeqCst);

        // Once they have ended there is room for others.
        drop(held);
        wait_until(|| host.places.available_permits() == MOST_VISITS);
        assert_eq!(begun.load(Ordering::SeqCst), at_once, "some had waited");
        runtime.block_on(async { visits_to(&host).take(asked(0), &say) });
        wait_until(|| begun.load(Ordering::SeqCst) == at_once + 1);
        at_once
    }

    fn asked(visit: u32) -> Message {
        Message::Asked(visit, Fingerprint::from([7; 32]))
    }

    #[test]
    fn a_server_that_says_the_same_again_has_nothing_looked_up_again() {
        assert_eq!(lookups_when_a_server(1, |_| vec![asked(7)]), 1);
    }

    #[test]
    fn a_server_cannot_have_more_looked_up_than_there_are_places() {
        let says_many = |number| vec![asked(number)];
        assert_eq!(lookups_when_a_server(1, says_many), MOST_VISITS);
        // What the server says is over goes on here.
        let says_over = |_| vec![asked(7), Message::Over(7)];
        assert_eq!(lookups_when_a_server(1, says_over), MOST_VISITS);
        // As it does when the server has the host connect again.
        let says_one = |number| if number == 0 { vec![asked(0)] } else { vec![] };
        assert_eq!(lookups_when_a_server(100, says_one), MOST_VISITS);
    }

    #[test]
    fn those_that_the_host_does_not_know_are_few_and_leave_room_for_those_that_it_does() {
        let strangers = Strangers {
            invitation: Box::new(|| Some(1)),
            meet: Box::new(|_| {}),
        };
        let host = Arc::new(Host {
            reaching: nowhere(),
            is_known: Box::new(|_| true),
            meet: Box::new(|_, _| {}),
            places: Arc::new(Semaphore::new(MOST_VISITS)),
            strangers: Some(strangers),
            for_strangers: Arc::new(Semaphore::new(MOST_STRANGERS)),
        });
        let (say, _to_say) = mpsc::channel(100);
        runtime().unwrap().block_on(async {
            let mut visits = visits_to(&host);
            // Each waits for the server to say how it is carried.
            for visit in 0..20 {
                visits.take(Message::AskedByName(visit), &say);
            }
            assert_eq!(visits.open.len(), MOST_STRANGERS);
            for visit in 20..40 {
                visits.take(asked(visit), &say);
            }
            assert_eq!(visits.open.len(), MOST_STRANGERS + MOST_VISITS);
        });
    }

    #[test]
    fn a_server_that_says_nonsense_is_given_no_more_than_the_places() {
        let held = Arc::new(Mutex::new(Vec::new()));
        let pipes = Arc::clone(&held);
        let strangers = Strangers {
            invitation: Box::new(|| Some(1)),
            meet: Box::new(|_| {}),
        };
        let host = Arc::new(Host {
            reaching: nowhere(),
            is_known: Box::new(|client| client.as_bytes()[0] % 2 == 0),
            meet: Box::new(move |_, pipe| {
                // Some are met for longer than others.
                let mut pipes = pipes.lock().unwrap();
                pipes.push(pipe);
                if pipes.len() > MOST_VISITS / 2 {
                    pipes.clear();
                }
            }),
            places: Arc::new(Semaphore::new(MOST_VISITS)),
            strangers: Some(strangers),
            for_strangers: Arc::new(Semaphore::new(MOST_STRANGERS)),
        });
        let mut numbers = Numbers(5);
        runtime().unwrap().block_on(async {
            let (say, mut to_say) = mpsc::channel(QUEUE);
            for _ in 0..10 {
                let mut visits = visits_to(&host);
                for _ in 0..EACH / 10 {
                    visits.take(numbers.message(), &say);
                    assert!(visits.open.len() <= MOST_VISITS + MOST_STRANGERS);
                    while to_say.try_recv().is_ok() {}
                    tokio::task::yield_now().await;
                }
            }
            // Nobody listens any more, as when the connection has ended.
            drop(to_say);
            held.lock().unwrap().clear();
            let all = host.places.acquire_many(MOST_VISITS.try_into().unwrap());
            assert!(timeout(PATIENCE, all).await.is_ok(), "a place is kept");
            let strangers = u32::try_from(MOST_STRANGERS).unwrap();
            let all = host.for_strangers.acquire_many(strangers);
            assert!(
                timeout(PATIENCE, all).await.is_ok(),
                "a stranger keeps a place"
            );
        });
    }

    #[test]
    fn a_server_that_stays_away_is_looked_for_less_and_less_often() {
        let mut waits = Waits::default();

        let seconds: Vec<u64> = (0..8).map(|_| waits.next_wait().as_secs()).collect();

        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60]);
    }
}

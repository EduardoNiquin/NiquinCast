//! Passes datagrams on between two machines that the server has introduced to
//! each other, where they find no way of their own.
//!
//! - It does so for hosts alone that the user of the server has named, and for
//!   whoever such a host has answered. Each of the two is given a [pass](seal)
//!   then, over TLS.
//! - They come with it [by UDP](Relays::serve) or [by TCP](by_tcp). An address
//!   is taken in once it has shown that it receives, and nothing but its
//!   datagrams go to the one other machine of its [pair](pairs).
//! - What each may send has a limit, and so have the number of pairs and the
//!   [traffic] of a month.
//!
//! What it passes on is QUIC between the two, which it cannot read. See ADR
//! 0072.

pub(super) mod by_tcp;
mod pairs;
mod seal;
mod traffic;

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use cast_identity::{Fingerprint, Identity};
use socket2::SockRef;

use self::pairs::{End, Entered, Entry, Pairs, ToEnd};
use self::seal::{Holder, Seal};
use self::traffic::Traffic;
use super::ServerError;
use crate::relay::Pass;
use crate::relay::frames::MOST_DATAGRAM;
use crate::relay::knock::{self, KNOCK_LEN, Knock, Reply, Wish};

/// How long the thread of the port waits for a datagram before it looks
/// whether the server is over.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How long a datagram may wait for the system to take it, before it is lost.
const SEND_PATIENCE: Duration = Duration::from_millis(5);

/// Bytes the socket of the port is asked to hold of what arrives while its
/// thread is held up: some keyframes. The system may grant less.
const RECEIVE_BUFFER: usize = 2 * 1024 * 1024;

/// How a server passes streams on.
#[derive(Debug, Clone)]
pub struct Relaying {
    /// Thousands of bits a second that each machine may send. The two are told,
    /// and keep to it.
    pub kilobits: u32,
    /// How many streams it passes on at once.
    pub streams: usize,
    /// Bytes that may leave the server for this in a month of the calendar, if
    /// there is a limit. After that nothing is passed on until the next one.
    pub month: Option<u64>,
    /// The file in which the traffic of the month is kept.
    pub ledger: PathBuf,
}

/// Two machines that belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Couple {
    host: Fingerprint,
    client: Fingerprint,
}

/// Which of the two one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Host,
    Client,
}

impl Side {
    const fn other(self) -> Self {
        match self {
            Self::Host => Self::Client,
            Self::Client => Self::Host,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Host => 0,
            Self::Client => 1,
        }
    }
}

impl Holder {
    /// The machine whose pass it is.
    fn machine(&self) -> Fingerprint {
        match self.side {
            Side::Host => self.couple.host,
            Side::Client => self.couple.client,
        }
    }
}

/// The relay of a server.
pub(super) struct Relays {
    seal: Seal,
    kilobits: u32,
    /// The hosts for whose streams it is.
    hosts: Vec<Fingerprint>,
    port: UdpSocket,
    /// Raised when the server ends.
    is_over: AtomicBool,
    state: Mutex<State>,
}

struct State {
    pairs: Pairs,
    traffic: Traffic,
    /// Bytes that were passed on since that was last asked for.
    passed: u64,
}

/// How the relay is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Doing {
    /// Streams it passes on now.
    pub(super) streams: usize,
    /// Bytes since it was last asked.
    pub(super) passed: u64,
    pub(super) of_this_month: u64,
}

impl Relays {
    /// Passes on by `port` the streams of `hosts`, for the server that proves
    /// `identity`. There is none if what it passes on cannot be counted: that is
    /// no reason to keep hosts from being found, and the log says so.
    pub(super) fn open(
        port: UdpSocket,
        identity: &Identity,
        hosts: Vec<Fingerprint>,
        relaying: Relaying,
    ) -> Result<Option<Self>, ServerError> {
        if hosts.is_empty() {
            return Err(ServerError::ForAnybody);
        }
        let Relaying {
            kilobits,
            streams,
            month,
            ledger,
        } = relaying;
        let traffic = match Traffic::continued(ledger, month, SystemTime::now()) {
            Ok(traffic) => traffic,
            Err(error) => {
                let error = cast_core::app::chain(&error);
                tracing::error!(
                    error,
                    "what this server passes on cannot be counted, so it passes on no stream"
                );
                return Ok(None);
            }
        };
        port.set_read_timeout(Some(LOOK_INTERVAL))
            .and_then(|()| port.set_write_timeout(Some(SEND_PATIENCE)))
            .map_err(ServerError::Setup)?;
        let _ = SockRef::from(&port).set_recv_buffer_size(RECEIVE_BUFFER);
        let rate = u64::from(kilobits) * 1_000 / 8;
        Ok(Some(Self {
            seal: Seal::of(identity).ok_or(ServerError::NoKeys)?,
            kilobits,
            hosts,
            port,
            is_over: AtomicBool::new(false),
            state: Mutex::new(State {
                pairs: Pairs::new(streams, rate, Instant::now()),
                traffic,
                passed: 0,
            }),
        }))
    }

    /// Passes for `host` and for `client`, which the host has answered, if
    /// there is a place and traffic for a stream between them.
    pub(super) fn introduce(&self, host: Fingerprint, client: Fingerprint) -> Option<[Pass; 2]> {
        if !self.hosts.contains(&host) {
            return None;
        }
        let couple = Couple { host, client };
        let number = {
            let mut state = self.state();
            if state.traffic.is_used_up() {
                return None;
            }
            state.pairs.introduce(couple, Instant::now())
        };
        self.tell_the_gone();
        let number = number?;
        let pass = |side| self.seal.pass(couple, number, side, self.kilobits);
        Some([pass(Side::Host)?, pass(Side::Client)?])
    }

    /// Attends to the port until the server is over.
    pub(super) fn serve(&self) {
        let mut buffer = [0; MOST_DATAGRAM + 1];
        while !self.is_over.load(Ordering::Relaxed) {
            match self.port.recv_from(&mut buffer) {
                Ok((len @ 1..=MOST_DATAGRAM, from)) => self.hear(&buffer[..len], from),
                Ok(_) => {}
                Err(error) if is_a_wait(&error) => {}
                // Windows says here that nobody was where something was sent.
                // Whatever else it is, it is no reason to go round in circles.
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// Has [`serve`](Self::serve) end.
    pub(super) fn end(&self) {
        self.is_over.store(true, Ordering::Relaxed);
    }

    fn hear(&self, datagram: &[u8], from: SocketAddr) {
        if knock::is_one(datagram) {
            if let Some(knock) = Knock::read(datagram) {
                self.answer(&knock, from);
            }
            return;
        }
        let entry = self.state().pairs.at(from);
        if let Some(entry) = entry {
            self.pass_on(entry, datagram);
        }
    }

    /// Answers whoever knocks from `from`, if they have a pass that is good and
    /// say nothing that was said before. Nobody else hears anything. What costs
    /// the least is looked at first.
    fn answer(&self, knock: &Knock<'_>, from: SocketAddr) {
        let Some(holder) = self.holder_of(knock.sealed) else {
            return;
        };
        let now = Instant::now();
        if !self.state().pairs.may_knock(&holder, knock.count, now)
            || !knock.is_signed_with(&holder.key)
        {
            return;
        }
        self.state()
            .pairs
            .knocked(&holder, knock.count, KNOCK_LEN, now);
        let end = End::Udp(from, holder.key);
        // The address may be somebody else's. What goes there until it has
        // shown that it is not is one packet for each that came, and smaller.
        if !self.seal.is_cookie_of(knock.cookie, from) {
            self.tell(&end, Reply::Show(self.seal.cookie(from)));
            return;
        }
        match knock.wish {
            Wish::Enter => {
                if self.enter(&holder, &end).is_none() {
                    self.tell(&end, Reply::Closed);
                }
            }
            Wish::Leave => {
                let entry = self.state().pairs.at(from);
                // Somebody else may be there by now.
                if let Some(entry) = entry.filter(|entry| entry.is_of(&holder)) {
                    self.leave(entry);
                }
            }
        }
    }

    /// Whose pass `sealed` is, if it is one for a host that is still named.
    fn holder_of(&self, sealed: &[u8; crate::relay::SEALED_LEN]) -> Option<Holder> {
        let holder = self.seal.open(sealed)?;
        self.hosts.contains(&holder.couple.host).then_some(holder)
    }

    /// Takes in the `holder` of a pass, who is at `end`, and tells both when
    /// both are there. Returns nothing if there is no place for them.
    fn enter(&self, holder: &Holder, end: &End) -> Option<Entry> {
        let entered = {
            let mut state = self.state();
            if state.traffic.is_used_up() {
                return None;
            }
            state.pairs.enter(holder, end.clone(), Instant::now())
        };
        self.tell_the_gone();
        let Entered {
            entry,
            other,
            again,
        } = entered?;
        if let Some(other) = other {
            self.tell(end, Reply::Ready);
            if !again {
                self.tell(&other, Reply::Ready);
            }
        } else {
            self.tell(end, Reply::Wait);
        }
        Some(entry)
    }

    /// Lets `entry` go, and tells the machine it belonged with.
    fn leave(&self, entry: Entry) {
        let other = self.state().pairs.leave(entry);
        if let Some(other) = other {
            self.tell(&other, Reply::Closed);
        }
    }

    /// Passes `datagram` on, which `entry` sent, to the machine it belongs
    /// with. One for which there is no room anywhere is lost.
    fn pass_on(&self, entry: Entry, datagram: &[u8]) {
        let now = Instant::now();
        let end = {
            let mut state = self.state();
            let State {
                pairs,
                traffic,
                passed,
            } = &mut *state;
            let Some(end) = pairs.way_from(entry, datagram.len(), now) else {
                return;
            };
            if traffic.spend(datagram.len()) {
                *passed += u64::try_from(datagram.len()).unwrap_or(u64::MAX);
                Some(end.clone())
            } else {
                None
            }
        };
        match end {
            Some(End::Udp(address, _)) => {
                let _ = self.port.send_to(datagram, address);
            }
            Some(End::Tcp(queue)) => {
                let datagram = Bytes::copy_from_slice(datagram);
                let _ = queue.try_send(ToEnd::Datagram(now, datagram));
            }
            None => self.close(),
        }
    }

    /// Sends everybody away because the traffic of the month is used up.
    fn close(&self) {
        let ends = self.state().pairs.close();
        if ends.is_empty() {
            return;
        }
        tracing::warn!(
            "the traffic of this month is used up: no stream is passed on until the next one"
        );
        for end in &ends {
            self.tell(end, Reply::Closed);
        }
    }

    /// Tells those who lost their place that they have none any more.
    fn tell_the_gone(&self) {
        let gone = self.state().pairs.gone();
        for end in &gone {
            self.tell(end, Reply::Closed);
        }
    }

    /// Tells the machine at `end` how things stand.
    fn tell(&self, end: &End, reply: Reply) {
        match end {
            End::Udp(address, key) => {
                let _ = self.port.send_to(&reply.write(key), address);
            }
            End::Tcp(queue) => {
                let told = match reply {
                    Reply::Ready => ToEnd::Ready,
                    Reply::Closed => ToEnd::Closed,
                    Reply::Wait | Reply::Show(_) => return,
                };
                let _ = queue.try_send(told);
            }
        }
    }

    /// Gives back the places of those who are gone, and looks whether another
    /// month has begun.
    pub(super) fn look_after(&self) {
        {
            let mut state = self.state();
            state.pairs.forget_the_silent(Instant::now());
            state.traffic.look_at_the_calendar(SystemTime::now());
        }
        self.tell_the_gone();
    }

    /// Writes down the traffic of the month, if there was any since. If that
    /// fails it is tried again the next time.
    pub(super) fn write_down(&self) {
        // Not with the state: the disk takes its time.
        let Some(page) = self.state().traffic.news() else {
            return;
        };
        match page.write() {
            Ok(()) => self.state().traffic.is_written(&page),
            Err(error) => {
                let error = cast_core::app::chain(&error);
                tracing::warn!(error, "the traffic of this month could not be written down");
            }
        }
    }

    /// How it is doing.
    pub(super) fn doing(&self) -> Doing {
        let mut state = self.state();
        Doing {
            streams: state.pairs.len(),
            passed: std::mem::take(&mut state.passed),
            of_this_month: state.traffic.of_this_month(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if a
        // thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether `error` says that nothing came in the time there was.
fn is_a_wait(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests;

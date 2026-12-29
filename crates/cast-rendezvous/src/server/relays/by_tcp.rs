//! A machine that comes to the relay by TCP, because its network lets out
//! nothing else.

use std::time::Duration;

use bytes::Bytes;
use cast_identity::Fingerprint;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::Relays;
use super::pairs::{End, ToEnd};
use crate::line::Line;
use crate::message::Message;
use crate::relay::SEALED_LEN;
use crate::relay::frames::{self, Ending, OverTcp, Source};

/// Datagrams that wait for a connection to take them. Beyond them the next is
/// lost.
const QUEUE: usize = 256;

/// How long one may wait there and still be worth sending. While a packet of
/// the connection is sent again nothing leaves, and a stream goes on coming:
/// what piled up is left out then, and not shown late. The two find out by its
/// absence, as of any loss.
const STALE: Duration = Duration::from_millis(100);

/// How long the other machine may take to come.
const BOTH_THERE: Duration = Duration::from_secs(15);

/// Attends to the machine that proved `who` over `line` and shows the pass
/// `sealed`, until it leaves or nothing is passed on for it any more.
pub(in super::super) async fn attend<S>(
    mut line: Line<S>,
    who: Fingerprint,
    sealed: &[u8; SEALED_LEN],
    relays: &Relays,
) where
    S: AsyncRead + AsyncWrite + OverTcp + Unpin,
{
    let (enter, queue) = mpsc::channel(QUEUE);
    let holder = relays.holder_of(sealed);
    // A pass that somebody else was given is good for nobody.
    let holder = holder.filter(|holder| holder.machine() == who);
    let entry = holder.and_then(|holder| relays.enter(&holder, &End::Tcp(enter)));
    let Some(entry) = entry else {
        let _ = line.say(&Message::Closed).await;
        line.end().await;
        return;
    };
    let mut waiting = Waiting(queue);

    let is_ready = tokio::select! {
        ready = timeout(BOTH_THERE, waiting.is_ready()) => ready == Ok(true),
        // It has left, or says something before it is its turn.
        _ = line.next() => false,
    };
    if !is_ready || line.say(&Message::Ready).await.is_err() {
        relays.state().pairs.broke(entry);
        return;
    }
    let (stream, arrived) = line.into_parts();
    let ended = frames::exchange(
        stream,
        u64::from(relays.kilobits) * 1_000,
        arrived,
        &mut waiting,
        |datagram| {
            relays.pass_on(entry, &datagram);
        },
    );
    match ended.await {
        Ending::Closed => relays.leave(entry),
        Ending::Done | Ending::Broken => relays.state().pairs.broke(entry),
    }
}

/// What waits for a connection to take it.
struct Waiting(mpsc::Receiver<ToEnd>);

impl Waiting {
    /// Waits until the other machine is there. Returns whether it is, and not
    /// the relay closed before.
    async fn is_ready(&mut self) -> bool {
        loop {
            match self.0.recv().await {
                Some(ToEnd::Ready) => return true,
                // The other was there all the time, and did not wait for this
                // one to be told.
                Some(ToEnd::Datagram(..)) => {}
                Some(ToEnd::Closed) | None => return false,
            }
        }
    }

    /// What is to be sent of `next`, if anything is.
    fn worth_sending(next: ToEnd) -> Option<Bytes> {
        match next {
            ToEnd::Datagram(came, datagram) => (came.elapsed() < STALE).then_some(datagram),
            ToEnd::Closed => Some(Bytes::new()),
            // It came back, where this one never left.
            ToEnd::Ready => None,
        }
    }
}

impl Source for Waiting {
    async fn next(&mut self) -> Option<Bytes> {
        loop {
            let worth = Self::worth_sending(self.0.recv().await?);
            if worth.is_some() {
                return worth;
            }
        }
    }

    fn next_now(&mut self) -> Option<Bytes> {
        while let Ok(next) = self.0.try_recv() {
            let worth = Self::worth_sending(next);
            if worth.is_some() {
                return worth;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use cast_identity::Identity;
    use tokio::io::duplex;

    use super::super::{Relaying, Side};
    use super::*;
    use crate::reach::runtime;

    #[test]
    fn what_has_waited_for_long_is_left_out_and_what_is_said_of_the_relay_never() {
        let now = Instant::now();
        let old = now.checked_sub(STALE).unwrap();
        let (give, queue) = mpsc::channel(8);
        for waits in [
            ToEnd::Datagram(old, Bytes::from_static(b"old")),
            ToEnd::Ready,
            ToEnd::Datagram(now, Bytes::from_static(b"new")),
            ToEnd::Datagram(old, Bytes::from_static(b"old")),
            ToEnd::Closed,
        ] {
            give.try_send(waits).unwrap();
        }
        let mut waiting = Waiting(queue);

        let first = runtime().unwrap().block_on(waiting.next());

        assert_eq!(first.unwrap(), "new");
        assert_eq!(waiting.next_now().unwrap(), "");
        assert_eq!(waiting.next_now(), None);
    }

    #[test]
    fn one_that_comes_back_to_a_stream_that_goes_on_is_told_that_it_may() {
        let ready_after = |queued: Vec<ToEnd>| {
            let (give, queue) = mpsc::channel(8);
            for waits in queued {
                give.try_send(waits).unwrap();
            }
            drop(give);
            runtime().unwrap().block_on(Waiting(queue).is_ready())
        };
        let datagram = || ToEnd::Datagram(Instant::now(), Bytes::from_static(b"on its way"));

        assert!(ready_after(vec![datagram(), datagram(), ToEnd::Ready]));
        assert!(!ready_after(vec![datagram(), ToEnd::Closed, ToEnd::Ready]));
        assert!(!ready_after(vec![datagram()]));
    }

    #[test]
    fn a_pass_is_good_for_nobody_but_the_machine_it_was_given_to() {
        let home = tempfile::tempdir().unwrap();
        let [host, client] = [1, 2].map(|number| Fingerprint::from([number; 32]));
        let relaying = Relaying {
            kilobits: 1_000,
            streams: 1,
            month: None,
            ledger: home.path().join("traffic"),
        };
        let port = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let identity = Identity::generate().unwrap();
        let relays = Relays::open(port, &identity, vec![host], relaying);
        let relays = relays.unwrap().unwrap();
        let passes = relays.introduce(host, client).unwrap();
        let of_the_client = &passes[Side::Client.index()].sealed;
        // What somebody who proved `who` hears first, if anything.
        let hears = |who| {
            runtime().unwrap().block_on(async {
                let (theirs, ours) = duplex(1_024);
                let mut theirs = Line::over(theirs);
                let attending = attend(Line::over(ours), who, of_the_client, &relays);
                let hearing = timeout(Duration::from_millis(200), theirs.next());
                tokio::select! {
                    () = attending => theirs.next().await.ok(),
                    heard = hearing => heard.ok().and_then(Result::ok),
                }
            })
        };

        assert_eq!(hears(host), Some(Message::Closed));
        assert_eq!(hears(client), None);
    }
}

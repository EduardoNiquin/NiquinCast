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
use crate::relay::frames::{self, Ending, Source};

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
    S: AsyncRead + AsyncWrite + Unpin,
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
    let ended = frames::exchange(stream, arrived, &mut waiting, |datagram| {
        relays.pass_on(entry, &datagram);
    });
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
        matches!(self.0.recv().await, Some(ToEnd::Ready))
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

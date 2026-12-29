//! A relay by TCP and TLS, for a network that lets out nothing else.

use std::time::Duration;

use tokio::time::{Instant, sleep, timeout};

use super::frames::{self, Ending};
use super::pass::Pass;
use super::{Ended, Ends, is_given_up};
use crate::message::Message;
use crate::reach::Reaching;

/// Between two attempts to connect, when a connection has ended.
const AGAIN: Duration = Duration::from_millis(300);

/// How long the server may take to say that both machines are there. It gives
/// their places up after that.
const BOTH_THERE: Duration = Duration::from_secs(15);

/// Carries what comes and goes between `ends` and the server that `reaching`
/// leads to, until it is over. A connection that ends is made again.
pub(super) async fn carry(reaching: &Reaching, pass: &Pass, ends: &mut Ends) -> Ended {
    let mut heard_at = Instant::now();
    loop {
        match once(reaching, pass, ends, &mut heard_at).await {
            Some(ended) => return ended,
            None if ends.outgoing.is_closed() => return Ended::Done,
            None if is_given_up(heard_at) => return Ended::Silent,
            None => sleep(AGAIN).await,
        }
    }
}

/// Carries by one connection. Returns nothing if it ended and another may do.
async fn once(
    reaching: &Reaching,
    pass: &Pass,
    ends: &mut Ends,
    heard_at: &mut Instant,
) -> Option<Ended> {
    let mut line = reaching.connect().await.ok()?;
    line.say(&Message::Enter(pass.sealed)).await.ok()?;
    match timeout(BOTH_THERE, line.next()).await {
        Ok(Ok(Message::Ready)) => ends.are_ready(),
        Ok(Ok(Message::Closed)) => return Some(Ended::Closed),
        _ => return None,
    }
    let (stream, arrived) = line.into_parts();
    let incoming = ends.incoming.clone();
    let ended = frames::exchange(
        stream,
        pass.rate(),
        arrived,
        &mut ends.outgoing,
        |datagram| {
            *heard_at = Instant::now();
            let _ = incoming.try_send(datagram);
        },
    );
    match ended.await {
        Ending::Done => Some(Ended::Done),
        Ending::Closed => Some(Ended::Closed),
        Ending::Broken => None,
    }
}

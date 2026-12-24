//! The thread that listens to the client of a host.
//!
//! The thread that streams waits for frames, encodes them and hands them to
//! the connection, and each of those takes its time. What the client says
//! meanwhile is taken off the connection here, as it arrives, and left for
//! the thread that streams to serve between two frames.

use std::num::NonZeroU16;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use cast_proto::Message;
use cast_transport::MessageReceiver;

use crate::messaging::{self, Incoming};
use crate::stop::RequestOnDrop;
use crate::{SessionError, StopSignal};

/// How much of what a client said may wait to be served. A client that says
/// more is not listened to until some of it was: what it goes on saying
/// waits on its side of the connection, and is not held here.
pub(super) const MOST_WAITING: usize = 64;

/// What a client said after its greeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Heard {
    /// That it leaves: it closed the connection.
    Left,
    /// That it cannot go on without a keyframe.
    KeyframeRequest,
    /// That it lacks the frames from `since` on.
    Missing {
        /// The first of them.
        since: u64,
    },
    /// That it wants to know what the stream clock reads.
    Ping {
        /// What the client's own clock read when it asked.
        asked: Duration,
        /// When its question arrived.
        arrived: Instant,
    },
    /// How many frames a second it is to be sent at the most.
    DecodeRate {
        /// That many, or as many as there are.
        most: Option<NonZeroU16>,
        /// When it said so.
        arrived: Instant,
    },
}

impl Heard {
    /// What `message` says, which `arrived` then.
    ///
    /// After its greeting a client may ask for a keyframe or for what the
    /// clock reads, say which frames it lacks and how many frames it
    /// decodes, and nothing else, so anything else it sends is an error.
    fn from(message: &Message, arrived: Instant) -> Result<Self, SessionError> {
        match *message {
            Message::KeyframeRequest => Ok(Self::KeyframeRequest),
            Message::Missing { since } => Ok(Self::Missing { since }),
            Message::Ping { asked } => Ok(Self::Ping { asked, arrived }),
            Message::DecodeRate { most } => Ok(Self::DecodeRate { most, arrived }),
            Message::Hello { .. } | Message::Video(_) | Message::Pong { .. } => {
                Err(SessionError::UnexpectedMessage(message.kind()))
            }
        }
    }
}

/// What a client said and nobody has served yet, in the order it was said.
///
/// The end comes last: that the client left, or how it was lost or broke
/// the protocol.
#[derive(Debug)]
pub(super) struct Said(Receiver<Result<Heard, SessionError>>);

impl Said {
    /// What the client said next, if it said anything.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the connection was lost, or the
    /// client said what it may not.
    pub(super) fn next(&self) -> Result<Option<Heard>, SessionError> {
        match self.0.try_recv() {
            Ok(said) => said.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            // The thread that listens ends after the last word of the
            // client, which ends the stream. One that ended before it
            // panicked, which is told as soon as the stream has ended.
            Err(TryRecvError::Disconnected) => Ok(Some(Heard::Left)),
        }
    }

    /// Whether the client leaves before `deadline`, whatever else it has to
    /// say until then.
    pub(super) fn that_it_left_by(&self, deadline: Instant) -> bool {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.0.recv_timeout(left) {
                Ok(Ok(Heard::Left)) => return true,
                // A client that goes on asking does not stretch the wait.
                Ok(Ok(_)) if Instant::now() < deadline => {}
                Ok(_) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    return false;
                }
            }
        }
    }
}

/// Runs `serve` on this thread, with what the client at the other end of
/// `receiver` says while it runs, which another thread listens for.
///
/// What the client has said by now is there when `serve` starts: what it
/// says together with its greeting holds from the first frame on.
///
/// # Errors
///
/// Returns what `serve` does, or [`SessionError::Thread`] when there is no
/// thread to listen on.
pub(super) fn while_listening_to<T>(
    receiver: &mut dyn MessageReceiver,
    serve: impl FnOnce(&Said) -> Result<T, SessionError>,
) -> Result<T, SessionError> {
    let over = StopSignal::new();
    let (saying, said) = sync_channel(MOST_WAITING);
    let mut next = Next::MayCome;
    for _ in 0..MOST_WAITING {
        if next == Next::MayCome {
            next = pass_on(receiver, &saying, Some(Instant::now()), &over);
        }
    }
    thread::scope(|threads| {
        let listening = thread::Builder::new()
            .name("cast-listen".to_owned())
            .spawn_scoped(threads, || {
                while next != Next::Never {
                    next = pass_on(receiver, &saying, None, &over);
                }
            })
            .map_err(SessionError::Thread)?;

        // However serving ends, the other thread must not be left running:
        // the scope waits for it. It stops at the signal, or, if nobody
        // served what waits, as soon as nobody can.
        let served = {
            let _over = RequestOnDrop(&over);
            let said = Said(said);
            serve(&said)
        };
        if let Err(panic) = listening.join() {
            std::panic::resume_unwind(panic);
        }
        served
    })
}

/// Whether a client has more to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// It may.
    MayCome,
    /// It said nothing in the time it was listened to.
    NotYet,
    /// It said its last word, or nobody serves it any more.
    Never,
}

/// Takes what the client says next off `receiver` and leaves it in
/// `saying`. Waits for it until `deadline`, if there is one, and no longer
/// than until the stream is `over`.
fn pass_on(
    receiver: &mut dyn MessageReceiver,
    saying: &SyncSender<Result<Heard, SessionError>>,
    deadline: Option<Instant>,
    over: &StopSignal,
) -> Next {
    let said = match messaging::recv(receiver, deadline, over) {
        Ok(Incoming::Message(message, _, arrived)) => Heard::from(&message, arrived),
        Ok(Incoming::Ended) => Ok(Heard::Left),
        Ok(Incoming::TimedOut) => return Next::NotYet,
        Ok(Incoming::Stopped) => return Next::Never,
        Err(error) => Err(error),
    };
    let last = matches!(said, Ok(Heard::Left) | Err(_));
    // Fails once nobody serves the client any more.
    if saying.send(said).is_err() || last {
        Next::Never
    } else {
        Next::MayCome
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cast_transport::{Received, TransportError};

    use super::*;
    use crate::testing::ScriptedPeer;

    /// Longer than anything here takes: a test that waits it out has failed.
    const PATIENCE: Duration = Duration::from_secs(5);

    fn message(message: &Message) -> Received {
        Received::Message(message.encode(), Instant::now())
    }

    /// Waits for what the client says next.
    fn next(said: &Said) -> Result<Heard, SessionError> {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if let Some(heard) = said.next()? {
                return Ok(heard);
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!("the client was not heard");
    }

    #[test]
    fn what_a_client_says_is_heard_in_order_up_to_its_leaving() {
        let mut client = ScriptedPeer::saying([
            message(&Message::Missing { since: 3 }),
            message(&Message::KeyframeRequest),
            Received::Ended,
        ]);

        while_listening_to(&mut client, |said| {
            assert_eq!(next(said)?, Heard::Missing { since: 3 });
            assert_eq!(next(said)?, Heard::KeyframeRequest);
            assert_eq!(next(said)?, Heard::Left);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn what_a_client_has_said_already_is_there_from_the_start() {
        let mut client = ScriptedPeer::saying([
            message(&Message::KeyframeRequest),
            message(&Message::Missing { since: 3 }),
        ]);

        while_listening_to(&mut client, |said| {
            assert_eq!(said.next()?, Some(Heard::KeyframeRequest));
            assert_eq!(said.next()?, Some(Heard::Missing { since: 3 }));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_client_that_says_more_than_is_served_is_not_listened_to_without_end() {
        let request = Message::KeyframeRequest;
        let mut client =
            ScriptedPeer::saying(std::iter::repeat_with(|| message(&request)).take(500));
        let waits = Arc::clone(&client.waits);
        let taken = || waits.lock().unwrap().len();

        while_listening_to(&mut client, |_unserved| {
            // As many as may wait, and the one there is no room for.
            let deadline = Instant::now() + PATIENCE;
            while taken() <= MOST_WAITING && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            // Time to take more, were it to.
            thread::sleep(Duration::from_millis(50));
            Ok(())
        })
        .unwrap();

        assert_eq!(taken(), MOST_WAITING + 1);
    }

    #[test]
    fn a_client_that_goes_on_asking_does_not_stretch_the_wait_for_its_leaving() {
        let request = Message::KeyframeRequest;
        let mut client =
            ScriptedPeer::saying(std::iter::repeat_with(|| message(&request)).take(10));
        let wait = Duration::from_millis(50);

        let (left, waited) = while_listening_to(&mut client, |said| {
            let started = Instant::now();
            let left = said.that_it_left_by(started + wait);
            Ok((left, started.elapsed()))
        })
        .unwrap();

        assert!(!left);
        assert!(waited >= wait, "gave up after {waited:?}");
    }

    #[test]
    fn a_thread_that_panics_while_it_listens_takes_the_stream_down() {
        struct Broken;
        impl MessageReceiver for Broken {
            fn recv(&mut self, _timeout: Duration) -> Result<Received, TransportError> {
                panic!("broken on purpose");
            }
        }

        let outcome = std::panic::catch_unwind(|| {
            while_listening_to(&mut Broken, |said| next(said).map(drop))
        });

        assert!(outcome.is_err(), "the panic went unnoticed: {outcome:?}");
    }
}

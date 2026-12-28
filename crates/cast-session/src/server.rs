//! A host that serves whoever comes: greets each client, streams to one of
//! them at a time, and tells the others why not.
//!
//! The thread that calls [`serve`] waits for clients, and each one is
//! attended to on a thread of its own, from its greeting to its goodbye. So
//! a client that says nothing, or is slow to leave, keeps nobody waiting,
//! and one that comes while another is streamed to hears of it at once. A
//! client is known by its fingerprint alone.

mod opening;
mod place;

use std::error::Error;
use std::sync::Arc;
use std::thread::{self, ScopedJoinHandle};
use std::time::Instant;

use cast_core::app;
use cast_frame::Codec;
use cast_proto::Refusal;
use cast_transport::{Accepted, Connection, Fingerprint, Listener};

use self::place::{Claim, Held, Place};
use crate::handshake::{self, Outcome};
use crate::host::{self, Ending, HostStages, Until};
use crate::stop::RequestOnDrop;
use crate::{SessionError, StopSignal, farewell};

/// How many clients are attended to at once: the one that is streamed to,
/// and those that are greeted or let go of. The rest wait with the
/// listener, which has places for a few.
///
/// Whoever reaches the host can take these, so it bounds what they can make
/// it hold.
const MOST_ATTENDED: usize = 9;

/// Why the stages of a stream could not be opened.
pub type OpenError = Box<dyn Error + Send + Sync>;

/// Makes what a host streams through, anew for each client.
pub trait StageFactory: Send + Sync {
    /// The codecs of the encoders it opens, in their order. A client is
    /// told them before anything is opened for it.
    fn codecs(&self) -> Vec<Codec>;

    /// Opens the stages of a stream to `client`, which has greeted.
    ///
    /// This may take as long as the user of the machine takes to answer
    /// their desktop: the client waits meanwhile. The stages of the stream
    /// before are gone by then.
    ///
    /// # Errors
    ///
    /// Returns an [`OpenError`] when there is nothing to stream. It is for
    /// the log of the host; the client learns only that there is no screen.
    fn open(&self, client: Fingerprint) -> Result<HostStages, OpenError>;
}

/// Serves the clients that `listener` accepts until `stop` is requested,
/// each with stages of its own that `factory` opens once it has greeted.
///
/// One client is streamed to at a time. Another one is told that the host is
/// busy, and one that speaks another version, that shares no codec, or that
/// there is no screen for, is told that. A client that connects again while
/// it is streamed to, as after a crash, takes over from its own older
/// connection, and from nobody else's.
///
/// A stream that fails ends for its client alone. What clients do that is
/// none of the host's doing is logged at `debug`: anybody who reaches the
/// host can do it as often as they like, and the log is not theirs to fill.
///
/// A stop closes the stream in an orderly way. If the factory is opening
/// stages just then, it is left behind on its thread, which ends with the
/// process if not before.
pub fn serve(listener: &mut dyn Listener, factory: &Arc<dyn StageFactory>, stop: &StopSignal) {
    let reception = Reception {
        factory,
        codecs: factory.codecs(),
        place: Place::default(),
        stop,
    };
    thread::scope(|threads| {
        // However this thread ends, the clients must not keep the scope.
        let _over = RequestOnDrop(stop);
        let mut attended: Vec<ScopedJoinHandle<'_, ()>> = Vec::new();
        while !stop.is_requested() {
            attended = still_attended(attended);
            if attended.len() >= MOST_ATTENDED {
                thread::sleep(StopSignal::CHECK_INTERVAL);
                continue;
            }
            let Some(accepted) = listener.accept(StopSignal::CHECK_INTERVAL) else {
                continue;
            };
            let attending = thread::Builder::new()
                .name("cast-attend".to_owned())
                .spawn_scoped(threads, || reception.attend(accepted));
            match attending {
                Ok(attending) => attended.push(attending),
                Err(error) => tracing::warn!(%error, "a client could not be attended to"),
            }
        }
    });
}

/// Those of `attended` whose thread still runs. A panic on one that ended
/// goes on here: it is a fault of the host, not of a client.
fn still_attended(attended: Vec<ScopedJoinHandle<'_, ()>>) -> Vec<ScopedJoinHandle<'_, ()>> {
    let (gone, there): (Vec<_>, Vec<_>) = attended
        .into_iter()
        .partition(ScopedJoinHandle::is_finished);
    for thread in gone {
        if let Err(panic) = thread.join() {
            std::panic::resume_unwind(panic);
        }
    }
    there
}

/// What it takes to attend to a client.
struct Reception<'a> {
    factory: &'a Arc<dyn StageFactory>,
    /// The codecs of its encoders.
    codecs: Vec<Codec>,
    place: Place,
    stop: &'a StopSignal,
}

/// Whether a client is streamed to.
enum Admission<'a> {
    /// It is, in the place it holds.
    Granted {
        place: Held<'a>,
        /// The codecs it shows.
        shown: Vec<Codec>,
    },
    /// It is not, for the reason given.
    Refused(Refusal),
    /// The host stops.
    Stopped,
}

impl Reception<'_> {
    /// Attends to a client until it or the host has left.
    fn attend(&self, accepted: Accepted) {
        let Accepted {
            mut connection,
            client,
        } = accepted;
        let arrived = Instant::now();
        match self.admit(client, &mut connection) {
            Ok(Admission::Granted { place, shown }) => {
                tracing::info!(fingerprint = %client, "serving a client");
                self.stream(client, connection, place, &shown, arrived);
            }
            Ok(Admission::Refused(why)) => {
                tracing::debug!(fingerprint = %client, ?why, "a client is refused");
                farewell::refuse(connection, why, self.stop);
            }
            Ok(Admission::Stopped) => close(connection),
            // Whatever went wrong before a client had greeted, the client
            // or its network made it so.
            Err(error) => {
                let described = app::chain(&error);
                tracing::debug!(fingerprint = %client, error = described, "a client did not get in");
                farewell::after(&error, connection, self.stop);
            }
        }
    }

    /// Greets `client` and settles whether it is streamed to.
    fn admit(
        &self,
        client: Fingerprint,
        connection: &mut Connection,
    ) -> Result<Admission<'_>, SessionError> {
        handshake::greet(connection, &self.codecs)?;
        // Told before it has said a word: it need not wait for anything.
        if self.place.is_taken_from(client) {
            return Ok(Admission::Refused(Refusal::Busy));
        }
        let limits = handshake::PROTOCOL_LIMITS;
        let shown = match handshake::hear_the_greeting(connection, limits, self.stop)? {
            Outcome::Greeted(shown) => shown,
            Outcome::Stopped => return Ok(Admission::Stopped),
        };
        handshake::agree(&self.codecs, &shown)?;
        Ok(match self.place.claim(client, self.stop) {
            Claim::Granted(place) => Admission::Granted { place, shown },
            Claim::TakenByAnother => Admission::Refused(Refusal::Busy),
            Claim::Replaced => Admission::Refused(Refusal::Replaced),
            Claim::Stopped => Admission::Stopped,
        })
    }

    /// Streams to `client`, which shows `shown`, arrived at `arrived` and
    /// has `place`, until the stream ends, and parts with it.
    fn stream(
        &self,
        client: Fingerprint,
        mut connection: Connection,
        place: Held<'_>,
        shown: &[Codec],
        arrived: Instant,
    ) {
        let stages = match opening::open(self.factory, client, self.stop) {
            Some(Ok(stages)) => stages,
            Some(Err(error)) => {
                let error = app::chain(error.as_ref());
                tracing::warn!(error, "there is nothing to stream to the client");
                drop(place);
                farewell::refuse(connection, Refusal::NoScreen, self.stop);
                return;
            }
            None => return close(connection),
        };
        let until = Until {
            stop: self.stop,
            replaced: place.replaced(),
        };
        let ended = host::stream(stages, &mut connection, shown, arrived, until);
        // Free from here on: the stages are gone, and parting with a client
        // takes a while that the next one need not wait.
        drop(place);
        match ended {
            Ok((ending, tally)) => {
                host::summary(ending, &tally, arrived);
                if ending == Ending::Replaced {
                    farewell::refuse(connection, Refusal::Replaced, self.stop);
                }
            }
            Err(error) => {
                let described = app::chain(&error);
                if error.is_the_peers_doing() {
                    tracing::debug!(error = described, "a client did not follow the protocol");
                } else {
                    tracing::warn!(error = described, "the stream ended with an error");
                }
                farewell::after(&error, connection, self.stop);
            }
        }
    }
}

/// Closes the connection to a client that is streamed nothing because the
/// host stops.
fn close(mut connection: Connection) {
    if let Err(error) = connection.sender.close() {
        tracing::debug!(error = app::chain(&error), "a client had left already");
    }
}

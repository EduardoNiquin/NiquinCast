//! A host that serves the clients it knows: greets whoever comes, streams to
//! one of them at a time, and tells the others why not.
//!
//! The thread that calls [`serve`] waits for clients, and each one is
//! attended to on a thread of its own, from its greeting to its goodbye. So
//! a client that says nothing, or is slow to leave, keeps nobody waiting,
//! and one that comes while another is streamed to hears of it at once. A
//! client is known by its fingerprint alone, and what it may do is for the
//! [`Guests`] to say.

mod attendance;
mod eviction;
mod left_off;
mod lost_card;
mod opened;
mod opening;
pub(crate) mod pairing;
mod place;
mod visit;

use std::error::Error;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cast_core::app;
use cast_frame::Codec;
use cast_identity::{Fingerprint, Guests, Rights};
use cast_proto::Refusal;
use cast_transport::{Accepted, Connection, Listener};

use self::attendance::Attendance;
use self::left_off::LeftOff;
use self::lost_card::LostCard;
use self::opened::Opened;
pub use self::place::Place;
use self::place::{Claim, Claimant, Held};
use self::visit::Visit;
use crate::handshake::{self, Greeting, Outcome};
use crate::host::{self, CARD_PAUSE, Ending, HostStages, Until};
use crate::stop::RequestOnDrop;
use crate::{SessionError, StopSignal, farewell};

/// How many clients are attended to at once: the one that is streamed to,
/// and those that are greeted or let go of. The rest wait with the
/// listener, which has places for a few.
///
/// Whoever reaches the host can take these, so it bounds what they can make
/// it hold.
const MOST_ATTENDED: usize = 9;

/// How many of those may be clients that the host does not know. Whoever
/// comes beyond them is let go of without a word, so that strangers leave
/// room here for those it knows. Before they get here nobody knows who they
/// are, and it is the listener that keeps some of them from taking all of
/// its places.
const MOST_STRANGERS: usize = 4;

/// How often a host looks whether the client it streams to may still come
/// in, and whether the time of a code has run out.
const LOOK_INTERVAL: Duration = Duration::from_millis(500);

/// Why the stages of a stream could not be opened.
pub type OpenError = Box<dyn Error + Send + Sync>;

/// Makes what a host streams through, anew for each client.
pub trait StageFactory: Send + Sync {
    /// The codecs of the encoders it opens, in their order. A client is
    /// told them before anything is opened for it.
    fn codecs(&self) -> Vec<Codec>;

    /// Opens the stages of a stream to `client`, which has greeted and may
    /// do what `may` says. Only one that may control the host is to be given
    /// the means to.
    ///
    /// This may take as long as the user of the machine takes to answer
    /// their desktop: the client waits meanwhile. The stages of the stream
    /// before are gone by then.
    ///
    /// # Errors
    ///
    /// Returns an [`OpenError`] when there is nothing to stream. It is for
    /// the log of the host; the client learns only that there is no screen.
    fn open(&self, client: Fingerprint, may: Rights) -> Result<HostStages, OpenError>;
}

/// Serves the clients that `listener` accepts and `guests` admit until `stop`
/// is requested, each with stages of its own that `factory` opens once it has
/// greeted. Whoever is streamed to has `place`, which is for this host alone.
///
/// A client that is not known is told so and nothing else, and nothing is
/// opened for it. While `guests` invite somebody, one that has the code is
/// paired, also while another client is streamed to. One that is forgotten
/// while it is streamed to controls the host no more and is sent nothing new
/// within a second, and so is one that is paired again to do something else.
///
/// One client is streamed to at a time. Another one is told that the host is
/// busy, and one that speaks another version, that shares no codec, or that
/// there is no screen for, is told that. A client that connects again while
/// it is streamed to, as after a crash, takes over from its own older
/// connection, and from nobody else's. Of several windows of one client the
/// one that was opened last is streamed to: an older one that had lost its
/// connection and is back does not take the stream from it.
///
/// A stream that fails ends for its client alone. What clients do that is
/// none of the host's doing is logged at `debug`: anybody who reaches the
/// host can do it as often as they like, and the log is not theirs to fill.
///
/// No client stays longer than it may by being slow: one that has to leave,
/// that is not let in or that is served by a host that stops has some
/// seconds, and then its connection is ended for it.
///
/// A stop closes the stream in an orderly way. If the factory is opening
/// stages just then, it is left behind on its thread, which ends with the
/// process if not before.
pub fn serve(
    listener: &mut dyn Listener,
    guests: &Guests,
    factory: &Arc<dyn StageFactory>,
    place: &Place,
    stop: &StopSignal,
) {
    let reception = Reception {
        guests,
        factory,
        codecs: factory.codecs(),
        place,
        card: LostCard::default(),
        left_off: LeftOff::default(),
        stop,
    };
    thread::scope(|threads| {
        // However this thread ends, the clients must not keep the scope.
        let _over = RequestOnDrop(stop);
        let mut attendance = Attendance::default();
        let mut looked = Instant::now();
        while !stop.is_requested() {
            if looked.elapsed() >= LOOK_INTERVAL {
                looked = Instant::now();
                reception.look_after_the_guests(looked);
            }
            attendance.look_after(Instant::now());
            if attendance.len() >= MOST_ATTENDED {
                thread::sleep(StopSignal::CHECK_INTERVAL);
                continue;
            }
            let Some(accepted) = listener.accept(StopSignal::CHECK_INTERVAL) else {
                continue;
            };
            let is_stranger = guests.admits(accepted.client).is_none();
            if is_stranger && attendance.strangers() >= MOST_STRANGERS {
                tracing::debug!(fingerprint = %accepted.client, "too many strangers at the door");
                continue;
            }
            let Accepted {
                connection,
                client,
                hang_up,
            } = accepted;
            let visit = Arc::new(Visit::begun(hang_up, Instant::now()));
            let attending = thread::Builder::new()
                .name("cast-attend".to_owned())
                .spawn_scoped(threads, {
                    let visit = Arc::clone(&visit);
                    let reception = &reception;
                    move || reception.attend(client, connection, &visit)
                });
            match attending {
                Ok(thread) => attendance.add(thread, visit, is_stranger),
                Err(error) => tracing::warn!(%error, "a client could not be attended to"),
            }
        }
        attendance.see_off();
    });
}

/// What it takes to attend to a client.
struct Reception<'a> {
    guests: &'a Guests,
    factory: &'a Arc<dyn StageFactory>,
    /// The codecs of its encoders.
    codecs: Vec<Codec>,
    place: &'a Place,
    /// That of the screen, if it was lost.
    card: LostCard,
    /// What the last window was shown, which may be back.
    left_off: LeftOff,
    stop: &'a StopSignal,
}

/// A client that is let in.
struct Guest<'a> {
    client: Fingerprint,
    /// What it may do.
    may: Rights,
    /// The codecs it shows.
    shown: Vec<Codec>,
    /// Which of its windows it is.
    window: Option<u64>,
    /// The place it holds.
    place: Held<'a>,
}

/// What becomes of a client that has come.
enum Admission<'a> {
    /// It is streamed to.
    Granted(Guest<'a>),
    /// It came to pair.
    Pairing,
    /// It is not streamed to, for the reason given.
    Refused(Refusal),
    /// The host stops.
    Stopped,
}

impl Reception<'_> {
    /// Attends to a client until it or the host has left.
    fn attend(&self, client: Fingerprint, mut connection: Connection, visit: &Visit) {
        let arrived = Instant::now();
        match self.admit(client, &mut connection, visit) {
            Ok(Admission::Granted(guest)) => {
                tracing::info!(fingerprint = %client, may = %guest.may, "serving a client");
                self.stream(guest, connection, arrived, visit);
            }
            Ok(Admission::Pairing) => pairing::pair(connection, client, self.guests, self.stop),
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

    /// What `client` may do, or why it is not streamed to.
    fn is_to_come_in(&self, client: Fingerprint) -> Result<Rights, Refusal> {
        let may = self.guests.admits(client).ok_or(Refusal::Unpaired)?;
        if self.place.is_taken_from(client) {
            return Err(Refusal::Busy);
        }
        Ok(may)
    }

    /// Greets `client` and settles what becomes of it.
    fn admit(
        &self,
        client: Fingerprint,
        connection: &mut Connection,
        visit: &Visit,
    ) -> Result<Admission<'_>, SessionError> {
        handshake::greet(connection, Greeting::with(&self.codecs))?;
        // Told before it has said a word, so that a stranger costs no more
        // than that, unless it may have come to pair.
        if let Err(why) = self.is_to_come_in(client)
            && !self.guests.is_inviting(Instant::now())
        {
            return Ok(Admission::Refused(why));
        }
        let limits = handshake::PROTOCOL_LIMITS;
        let Greeting {
            codecs: shown,
            window,
        } = match handshake::hear_the_greeting(connection, limits, self.stop)? {
            Outcome::Greeted(greeting) => greeting,
            Outcome::Stopped => return Ok(Admission::Stopped),
        };
        if shown.is_empty() {
            return Ok(Admission::Pairing);
        }
        let opened = Opened::said_by(window, Instant::now());
        let may = match self.is_to_come_in(client) {
            Ok(may) => may,
            Err(why) => return Ok(Admission::Refused(why)),
        };
        handshake::agree(&self.codecs, &shown)?;
        // An older connection of the client may wait for the user of this
        // machine, and this one waits for it.
        visit.may_stay();
        let claimant = Claimant {
            client,
            may,
            opened,
            eviction: visit.eviction().clone(),
            route: connection.route.clone(),
        };
        let claim = self.place.claim(claimant, self.stop);
        if !matches!(claim, Claim::Granted(_)) {
            visit.is_over(Instant::now());
        }
        Ok(match claim {
            Claim::Granted(place) => Admission::Granted(Guest {
                client,
                may,
                shown,
                window: window.map(|window| window.number),
                place,
            }),
            Claim::TakenByAnother => Admission::Refused(Refusal::Busy),
            Claim::Evicted(why) => Admission::Refused(why),
            Claim::Stopped => Admission::Stopped,
        })
    }

    /// Takes the place from a client that was forgotten or may do something
    /// else now, and says so when the time of a code has run out at `now`.
    fn look_after_the_guests(&self, now: Instant) {
        self.place.reconsider(|client, may| {
            // If it cannot be read what a client may do, nobody new comes in.
            // One that is in was let in by what could be read.
            match self.guests.rights_of(client).ok()? {
                None => Some(Refusal::Unpaired),
                // It was paired again, or the user of this machine said so.
                Some(other) if other != may => Some(Refusal::RightsChanged),
                Some(_) => None,
            }
        });
        if self.guests.expire(now) {
            tracing::warn!(
                "the time of the code has run out and nobody was paired; start again to have a \
                 new one"
            );
        }
    }

    /// Opens the stages of a stream to `client`, which may do what `may` says
    /// and has its `place`: again and again while the graphics card is not back
    /// yet, unless the client is to leave. None once the host stops.
    fn open(
        &self,
        client: Fingerprint,
        may: Rights,
        place: &Held<'_>,
    ) -> Option<Result<HostStages, OpenError>> {
        loop {
            let error = match opening::open(self.factory, client, may, self.stop)? {
                Err(error)
                    if self.card.may_come_back(Instant::now())
                        && !place.evicted().is_requested() =>
                {
                    error
                }
                opened => return Some(opened),
            };
            let error = app::chain(error.as_ref());
            tracing::info!(error, "the graphics card is not back yet");
            let next = Instant::now() + CARD_PAUSE;
            while Instant::now() < next && !self.stop.is_requested() {
                thread::sleep(StopSignal::CHECK_INTERVAL);
            }
        }
    }

    /// Streams to `guest`, at the other end of `connection`, which arrived at
    /// `arrived`, until the stream ends, and parts with it.
    fn stream(
        &self,
        guest: Guest<'_>,
        mut connection: Connection,
        arrived: Instant,
        visit: &Visit,
    ) {
        let Guest {
            client,
            may,
            shown,
            window,
            place,
        } = guest;
        let mut stages = match self.open(client, may, &place) {
            Some(Ok(stages)) => stages,
            Some(Err(error)) => {
                let error = app::chain(error.as_ref());
                tracing::warn!(error, "there is nothing to stream to the client");
                let why = place.why_evicted().unwrap_or(Refusal::NoScreen);
                drop(place);
                visit.is_over(Instant::now());
                farewell::refuse(connection, why, self.stop);
                return;
            }
            None => return close(connection),
        };
        // Opening may have taken long, and the client is to have no moment
        // with what it may no longer have.
        self.look_after_the_guests(Instant::now());
        if let Some(why) = place.why_evicted() {
            drop(stages);
            drop(place);
            farewell::refuse(connection, why, self.stop);
            return;
        }
        if let Some(display) = self.left_off.display_of(client, window, may) {
            stages.capturer.show_display(&display);
        }
        let until = Until {
            stop: self.stop,
            evicted: place.evicted(),
        };
        let mut display = None;
        let ended = host::stream(
            stages,
            &mut connection,
            &shown,
            arrived,
            until,
            &mut display,
        );
        // Before its next connection has the place.
        self.left_off.note(client, window, display);
        let evicted = place.why_evicted();
        // Free from here on: the stages are gone, and parting with a client
        // takes a while that the next one need not wait.
        drop(place);
        visit.is_over(Instant::now());
        if let Some(why) = evicted {
            tracing::info!(fingerprint = %client, ?why, "the client had to leave");
        }
        match ended {
            Ok((ending, tally)) => {
                host::summary(ending, &tally, arrived);
                if let Some(why) = evicted.filter(|_| ending == Ending::Evicted) {
                    farewell::refuse(connection, why, self.stop);
                }
            }
            // It did not leave by itself, and its connection was ended.
            Err(SessionError::Transport(_)) if evicted.is_some() => {}
            Err(error) => {
                self.card.note(&error, Instant::now());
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

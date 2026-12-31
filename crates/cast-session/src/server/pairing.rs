//! The host's side of pairing: lets a client in for good that has the code.

use std::time::Instant;

use cast_core::app;
use cast_identity::{Fingerprint, Guests, Paired, TurnedAway};
use cast_proto::{Pairing, Refusal};
use cast_transport::Connection;

use crate::handshake::{self, Greeting, Outcome};
use crate::pairing::{proof_of_the_peer, say, share_of_the_peer};
use crate::{SessionError, StopSignal, farewell};

/// Attends to `client`, at the other end of `connection`, which came by the
/// name that the host has while it shows a code, and so for nothing but to pair
/// with one of the `guests`. Blocks for some seconds.
pub(crate) fn attend(mut connection: Connection, client: Fingerprint, guests: &Guests) {
    // Every wait here is a short one.
    let stop = StopSignal::new();
    // The host shows nobody anything here.
    let greeting = Greeting::default();
    let limits = handshake::PROTOCOL_LIMITS;
    match handshake::perform(&mut connection, greeting, limits, &stop) {
        Ok(Outcome::Greeted(said)) if said.codecs.is_empty() => {
            pair(connection, client, guests, &stop);
        }
        Ok(Outcome::Greeted(_)) => farewell::refuse(connection, Refusal::Unpaired, &stop),
        Ok(Outcome::Stopped) => {}
        Err(error) => {
            let described = app::chain(&error);
            tracing::debug!(fingerprint = %client, error = described, "a client did not greet");
            farewell::after(&error, connection, &stop);
        }
    }
}

/// Pairs with `client`, at the other end of `connection`, which has greeted
/// and came for that, if it has the code that `guests` were invited with.
///
/// What it guesses wrong is logged for the user of the host to see: it is
/// about the code they are looking at, and there are few guesses.
pub(super) fn pair(
    mut connection: Connection,
    client: Fingerprint,
    guests: &Guests,
    stop: &StopSignal,
) {
    let refusal = match exchange(&mut connection, client, guests, stop) {
        Ok(()) => return farewell::let_hang_up(connection, stop),
        Err(Failed::Client(error)) => {
            let error = app::chain(&error);
            tracing::debug!(fingerprint = %client, error, "a client did not go on with the pairing");
            return;
        }
        Err(Failed::Guest(turned_away)) => match turned_away {
            TurnedAway::NotInvited => {
                tracing::debug!(fingerprint = %client, "a client came to pair without being invited");
                Refusal::NotInviting
            }
            TurnedAway::WrongCode { tries_left: 0 } => {
                tracing::warn!(
                    fingerprint = %client,
                    "a client had a wrong code, and it was one too many: the code is dead; \
                     start again to have a new one"
                );
                Refusal::WrongCode
            }
            TurnedAway::WrongCode { tries_left } => {
                tracing::warn!(
                    fingerprint = %client,
                    tries_left,
                    "a client had a wrong code"
                );
                Refusal::WrongCode
            }
            TurnedAway::Invalid(error) => {
                tracing::debug!(fingerprint = %client, %error, "a client broke the exchange");
                return;
            }
            TurnedAway::NotKept(error) => {
                let error = app::chain(&error);
                tracing::error!(error, "a client had the code and could not be remembered");
                Refusal::NotInviting
            }
        },
    };
    farewell::refuse(connection, refusal, stop);
}

/// Why nothing came of it.
enum Failed {
    /// The client left, fell silent or broke the protocol.
    Client(SessionError),
    /// The host does not take the client.
    Guest(TurnedAway),
}

impl From<SessionError> for Failed {
    fn from(error: SessionError) -> Self {
        Self::Client(error)
    }
}

impl From<TurnedAway> for Failed {
    fn from(turned_away: TurnedAway) -> Self {
        Self::Guest(turned_away)
    }
}

fn exchange(
    connection: &mut Connection,
    client: Fingerprint,
    guests: &Guests,
    stop: &StopSignal,
) -> Result<(), Failed> {
    let share = share_of_the_peer(connection, stop)?;
    let (own, answered) = guests.answer(client, &share, Instant::now())?;
    say(connection, Pairing::Share(own))?;
    let proof = proof_of_the_peer(connection, stop)?;
    let Paired { client, proof } = guests.settle(&answered, &proof, Instant::now())?;
    tracing::info!(
        fingerprint = %client.fingerprint,
        name = client.name,
        may = %client.may,
        "paired with a client: from now on it comes in without a code"
    );
    say(connection, Pairing::Proof(proof))?;
    let server = guests.server().map(str::to_owned);
    say(connection, Pairing::FoundThrough(server))?;
    Ok(())
}

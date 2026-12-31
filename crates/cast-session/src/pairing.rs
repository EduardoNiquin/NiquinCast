//! How a client and a host that do not know each other pair, over a
//! connection on which each has proved an identity the other never heard of.
//!
//! What is said here is in `docs/protocol.md`, and why in ADR 0064.

use std::time::{Duration, Instant};

use cast_identity::{
    ClientExchange, Code, Fingerprint, Identity, KnownHost, KnownHosts, Parties, Proof, Share,
    StoreError,
};
use cast_proto::{Message, Pairing, Refusal};
use cast_rendezvous::{FindError, Introduction, ServerAddress, ShortName};
use cast_transport::{Connection, TransportError};

use crate::handshake::{self, Greeting, Outcome};
use crate::messaging::{self, Incoming};
use crate::{SessionError, StopSignal};

/// How long either side may take for its next step.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

/// Reasons why this machine is not paired with a host.
#[derive(Debug, thiserror::Error)]
pub enum PairError {
    /// Nobody answers at the address.
    #[error("could not reach the host")]
    Reach(#[source] TransportError),
    /// The server does not find the host by the name that it shows.
    #[error("the host was not found")]
    Find(#[from] FindError),
    /// The server found somebody, and the two could not begin to talk.
    #[error("the host was found and did not go on")]
    Meet(#[source] TransportError),
    /// The two did not come to know each other.
    #[error("could not pair with the host")]
    Pair(#[source] SessionError),
    /// The host cannot be remembered.
    #[error("the host cannot be remembered")]
    Keep(#[from] StoreError),
}

/// Pairs the machine that proves `own` with the host that its user calls
/// `address`, over the `code` they read there, and remembers it among those
/// in `known`, with the server through which it says that it is found from
/// other networks, if there is one. Returns what that host proves.
///
/// `meet` connects to whoever answers there, and says what they proved.
///
/// # Errors
///
/// Returns a [`PairError`] when nobody was remembered.
pub fn pair_with(
    address: &str,
    code: &Code,
    own: &Identity,
    known: &KnownHosts,
    meet: impl FnOnce() -> Result<(Connection, Fingerprint), TransportError>,
) -> Result<Fingerprint, PairError> {
    // Better said before the host has spent its code on this machine.
    known.all()?;
    let (connection, host) = meet().map_err(PairError::Reach)?;
    let parties = Parties {
        client: own.fingerprint(),
        host,
    };
    let server = pair(connection, &parties, code).map_err(PairError::Pair)?;
    let server = server.map(|server| server.to_string());
    known.remember(address, host, server.clone())?;
    tracing::info!(
        fingerprint = %host,
        server,
        "paired with the host: from now on its address is enough, and where it does not answer \
         there it is looked for through its server, if it named one"
    );
    Ok(host)
}

/// Pairs the machine that proves `own` with a host on any network, which shows
/// `name` and the `code` to its user and is found through `server`, and
/// remembers it among those in `known`. Returns what is known of it from now on.
///
/// The server carries what the two say and can read none of it. If it put
/// itself between them, or somebody else in the place of the host, the pairing
/// fails as with a wrong code (ADR 0085). `meet` speaks with whoever is at the
/// other end of the pipe, and says what they proved.
///
/// # Errors
///
/// Returns a [`PairError`] when nobody was remembered.
pub fn pair_through(
    server: &ServerAddress,
    name: ShortName,
    code: &Code,
    own: &Identity,
    known: &KnownHosts,
    meet: impl FnOnce(Introduction) -> Result<(Connection, Fingerprint), TransportError>,
) -> Result<KnownHost, PairError> {
    known.all()?;
    let pipe = cast_rendezvous::find_by_name(server, name, own)?;
    let (connection, host) = meet(pipe).map_err(PairError::Meet)?;
    let parties = Parties {
        client: own.fingerprint(),
        host,
    };
    let named = pair(connection, &parties, code).map_err(PairError::Pair)?;
    // It is found through this one for sure, whatever it says itself.
    let server = named.as_ref().unwrap_or(server).to_string();
    let host = known.remember_without_address(host, server)?;
    tracing::info!(
        fingerprint = %host.fingerprint,
        host = host.address,
        server = host.server,
        "paired with the host: from now on it is found through its server, by what it is called \
         here"
    );
    Ok(host)
}

/// Pairs this client with the host at the other end of `connection` over
/// `code`, which the user read there. `parties` are what each of the two
/// proved on this very connection.
///
/// Once it returns without an error, whoever proved to be `parties.host` has
/// the code too, and is the host: it is worth remembering, and it remembers
/// this client. The connection is over then. Blocks for some seconds at the
/// most.
///
/// Returns the server through which the host says that it is found, if there
/// is one.
///
/// # Errors
///
/// Returns [`SessionError::Refused`] with [`Refusal::NotInviting`] or
/// [`Refusal::WrongCode`] when the host does not take the code, and
/// [`SessionError::Unproven`] when the other side takes it and cannot show
/// that it has it. Any other says that the two could not speak to the end.
pub fn pair(
    mut connection: Connection,
    parties: &Parties,
    code: &Code,
) -> Result<Option<ServerAddress>, SessionError> {
    // Every wait here is a short one.
    let stop = StopSignal::new();
    // Without a codec: this client is not to be shown anything.
    let limits = handshake::PROTOCOL_LIMITS;
    if let Outcome::Stopped =
        handshake::perform(&mut connection, Greeting::default(), limits, &stop)?
    {
        return Err(SessionError::ClosedWhilePairing);
    }

    let (exchange, share) = ClientExchange::begin(code, parties);
    say(&mut connection, Pairing::Share(share))?;
    let theirs = share_of_the_peer(&mut connection, &stop).map_err(as_told_when_pairing)?;
    let (proof, awaited) = exchange.answer(&theirs).map_err(SessionError::Pairing)?;
    say(&mut connection, Pairing::Proof(proof))?;
    let theirs = proof_of_the_peer(&mut connection, &stop).map_err(as_told_when_pairing)?;
    if !awaited.is(&theirs) {
        return Err(SessionError::Unproven);
    }
    let server = server_of_the_peer(&mut connection, &stop);
    // The host waits for this side to hang up, and all is said.
    if let Err(error) = connection.sender.close() {
        tracing::debug!(%error, "the host was gone first");
    }
    Ok(server)
}

/// Sends `step` of the exchange.
pub(crate) fn say(connection: &mut Connection, step: Pairing) -> Result<(), SessionError> {
    messaging::send(connection.sender.as_mut(), &Message::Pairing(step))?;
    Ok(())
}

/// Waits for the share of the peer.
pub(crate) fn share_of_the_peer(
    connection: &mut Connection,
    stop: &StopSignal,
) -> Result<Share, SessionError> {
    match next_step(connection, stop)? {
        Pairing::Share(share) => Ok(share),
        other => Err(unexpected(&Message::Pairing(other))),
    }
}

/// Waits for the proof of the peer.
pub(crate) fn proof_of_the_peer(
    connection: &mut Connection,
    stop: &StopSignal,
) -> Result<Proof, SessionError> {
    match next_step(connection, stop)? {
        Pairing::Proof(proof) => Ok(proof),
        other => Err(unexpected(&Message::Pairing(other))),
    }
}

/// Waits for the host to say through which server it is found. The two are
/// paired by then: that it says nothing, or nonsense, changes nothing of it.
fn server_of_the_peer(connection: &mut Connection, stop: &StopSignal) -> Option<ServerAddress> {
    let said = match next_step(connection, stop) {
        Ok(Pairing::FoundThrough(server)) => server?,
        other => {
            tracing::debug!(?other, "the host did not say how it is found");
            return None;
        }
    };
    said.parse()
        .inspect_err(|error| tracing::warn!(%error, "the host named a server that is none"))
        .ok()
}

fn next_step(connection: &mut Connection, stop: &StopSignal) -> Result<Pairing, SessionError> {
    let deadline = Some(Instant::now() + PATIENCE);
    match messaging::recv(connection.receiver.as_mut(), deadline, stop)? {
        Incoming::Message(Message::Pairing(next), ..) => Ok(next),
        Incoming::Message(Message::Refused(why), ..) => Err(SessionError::Refused(why)),
        Incoming::Message(other, ..) => Err(unexpected(&other)),
        // A host that stops has no time for the rest of it.
        Incoming::Ended | Incoming::Stopped => Err(SessionError::ClosedWhilePairing),
        Incoming::TimedOut => Err(SessionError::PairingTimedOut(PATIENCE)),
    }
}

fn unexpected(message: &Message) -> SessionError {
    SessionError::UnexpectedMessage(message.kind())
}

/// What `error` is to a client that came to pair. A host that invites nobody
/// refuses whoever it does not know, or has no place for, before it has
/// heard what they came for.
fn as_told_when_pairing(error: SessionError) -> SessionError {
    match error {
        SessionError::Refused(Refusal::WrongCode) => error,
        SessionError::Refused(_) => SessionError::Refused(Refusal::NotInviting),
        other => other,
    }
}

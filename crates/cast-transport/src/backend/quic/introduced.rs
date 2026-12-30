//! Connections between two machines that share no address.
//!
//! Somebody that both can reach passes bytes on between them. Over that pipe
//! the two speak TLS with each other, in which each proves its identity, and
//! in there they say what a client and its host otherwise say over a first
//! connection ([`direct`]). So whoever passes the bytes on reads nothing of
//! them, and cannot make up an address that either would send packets to.
//! They can stop passing them on, and that is all (ADR 0070).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use cast_core::going::By;
use cast_identity::{Fingerprint, Identity, tls as proofs};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, split};
use tokio::sync::Semaphore;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::config::{INTRODUCED_CLIENTS, STALL_TIMEOUT};
use super::direct::{self, Direct, NoPath, Offer, Talk, WORD_TIMEOUT};
use super::link::{self, Aside, Endpoint, setup_error};
use super::tls::{self, INTRODUCED_ALPN};
use super::waiting_room::{Client, WaitingRoom};
use super::{SERVER_NAME, refusal_of, relayed};
use crate::{Connection, Introduced, ReceiveLimits, Route, TransportError};

/// Connects to a host that is given the other end of what this side was
/// `introduced` with, and has an [`Introducer`] take it, to accept from it
/// messages within `limits`.
///
/// Through a pipe the two open a `direct` path, and the pipe is not needed any
/// more once this returns. Through a relay they are connected at once, look
/// for a direct path meanwhile, and go on through the relay whenever there is
/// none.
///
/// Without `direct` this side looks for no path: it asks nobody for its
/// address, and does not tell it to the host. It stays with a relay then, and
/// a pipe leads nowhere.
///
/// Whoever carries the pipe or the relay need not be trusted: the connection
/// is refused unless the host proves the identity whose fingerprint is `host`,
/// in the pipe, through the relay and on every path. To the host this side
/// proves `identity`.
///
/// # Errors
///
/// Returns [`TransportError::AnotherHost`] when it is not the host that is
/// there, [`TransportError::PathOff`] when it takes a direct path and either
/// side looks for none, [`TransportError::Connect`] when no path to it opens,
/// and [`TransportError::Setup`] when this side cannot begin.
pub fn connect_introduced(
    introduced: Introduced<impl AsyncRead + AsyncWrite + Send + Unpin + 'static>,
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
    direct: Option<&Direct>,
) -> Result<Connection, TransportError> {
    let pipe = match introduced {
        Introduced::Pipe(pipe) => pipe,
        Introduced::Relay(relay) => {
            return relayed::connect(relay, host, identity, limits, direct);
        }
    };
    let direct = direct.ok_or(TransportError::PathOff { by_the_host: false })?;
    let (over_it, _) = tls::client(Some(host), identity, limits, false)?;
    let (inside, refused) =
        proofs::client(Some(host), identity, &[INTRODUCED_ALPN]).map_err(setup_error)?;
    let runtime = Endpoint::runtime()?;

    let name = ServerName::try_from(SERVER_NAME).map_err(setup_error)?;
    let met = runtime.block_on(async {
        let connecting = TlsConnector::from(Arc::new(inside)).connect(name, pipe);
        timeout(WORD_TIMEOUT, connecting).await
    });
    let met = match met {
        Ok(Ok(met)) => met,
        failed => {
            direct::give_back(runtime);
            let failed = match failed {
                Ok(Err(error)) => error.to_string(),
                _ => "the host did not go on".to_owned(),
            };
            return Err(refusal_of(&refused, host).unwrap_or(TransportError::Connect(failed)));
        }
    };

    let (receive, send) = split(met);
    let mut talk = Talk::over(send, receive);
    let (endpoint, connection) = direct::connect(runtime, &mut talk, direct, || None, over_it)
        .map_err(|why| match why {
            NoPath::Off => TransportError::PathOff { by_the_host: true },
            why => TransportError::Connect(format!(
                "no way between the two machines opened: {why}. An address that both can use, \
                 as one of a VPN, needs none"
            )),
        })?;
    Ok(link::establish(
        &endpoint,
        connection,
        limits,
        STALL_TIMEOUT,
        Route::by(By::DirectPath),
    ))
}

/// Lets clients in to a [`QuicListener`](super::QuicListener) that reach it
/// by nothing but a pipe or a relay that somebody else carries.
#[derive(Debug)]
pub struct Introducer {
    room: Arc<WaitingRoom>,
    offer: Arc<Offer>,
    /// What this side proves in the pipe.
    inside: Arc<rustls::ServerConfig>,
    /// For the connections through a relay.
    relayed: quinn::ServerConfig,
    limits: ReceiveLimits,
    /// Places for clients that are being met.
    places: Arc<Semaphore>,
    met: BeingMet,
}

/// The clients that are being met. Each is met once at a time, so that one of
/// them cannot take the places of the others.
#[derive(Debug, Clone, Default)]
struct BeingMet(Arc<Mutex<Vec<Fingerprint>>>);

impl BeingMet {
    /// Enters `client` until what is returned is dropped, unless it is being
    /// met already.
    fn enter(&self, client: Fingerprint) -> Option<Meeting> {
        let mut met = self.lock();
        if met.contains(&client) {
            return None;
        }
        met.push(client);
        Some(Meeting {
            among: self.clone(),
            client,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Fingerprint>> {
        // Every change leaves it consistent, so it is usable even if a
        // thread panicked while holding it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The one meeting with a client.
#[derive(Debug)]
struct Meeting {
    among: BeingMet,
    client: Fingerprint,
}

impl Drop for Meeting {
    fn drop(&mut self) {
        self.among.lock().retain(|client| *client != self.client);
    }
}

impl Introducer {
    pub(super) fn into_the(
        room: &Arc<WaitingRoom>,
        offer: Offer,
        identity: &Identity,
        limits: ReceiveLimits,
    ) -> Result<Self, TransportError> {
        let inside = proofs::server(identity, &[INTRODUCED_ALPN]).map_err(setup_error)?;
        Ok(Self {
            room: Arc::clone(room),
            relayed: tls::server(identity, limits, offer.is_made())?,
            offer: Arc::new(offer),
            inside: Arc::new(inside),
            limits,
            places: Arc::new(Semaphore::new(INTRODUCED_CLIENTS)),
            met: BeingMet::default(),
        })
    }

    /// Meets `client`, which was `introduced` with the other end of this and
    /// calls [`connect_introduced`]. If it proves that it is that client, and
    /// one the host knows, it then waits with the listener like any other.
    ///
    /// Returns at once. Few are met at the same time, and each client once;
    /// one beyond them is let go of.
    pub fn introduce(
        &self,
        client: Fingerprint,
        introduced: Introduced<impl AsyncRead + AsyncWrite + Send + Unpin + 'static>,
    ) {
        // Before it has proved anything: one that never does holds its own place
        // and no other.
        let Some(meeting) = self.met.enter(client) else {
            tracing::debug!(fingerprint = %client, "a client that is being met was introduced again");
            return;
        };
        let Ok(place) = Arc::clone(&self.places).try_acquire_owned() else {
            tracing::debug!("too many clients are being met already");
            return;
        };
        let room = Arc::clone(&self.room);
        let offer = Arc::clone(&self.offer);
        let inside = Arc::clone(&self.inside);
        let (relayed, limits) = (self.relayed.clone(), self.limits);
        // It blocks, and it takes some seconds.
        thread::spawn(move || {
            let met = match introduced {
                Introduced::Pipe(pipe) => meet(client, pipe, &offer, inside),
                Introduced::Relay(relay) => relayed::accept(client, relay, relayed, limits, &offer),
            };
            drop((place, meeting));
            let Some(met) = met else { return };
            let from = met.connection.remote_address().ip();
            if let Some(place) = room.hold_a_place(from) {
                place.seat(met);
            } else {
                tracing::debug!("a client that was met has no place to wait");
            }
        });
    }
}

/// The `client` at the other end of `pipe`, over a direct path, if it proves
/// `inside` that it is there and the `offer` is for it.
fn meet(
    client: Fingerprint,
    pipe: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    offer: &Offer,
    inside: Arc<rustls::ServerConfig>,
) -> Option<Client> {
    let runtime = Endpoint::runtime().ok()?;
    let accepting = async { timeout(WORD_TIMEOUT, TlsAcceptor::from(inside).accept(pipe)).await };
    let Ok(Ok(met)) = runtime.block_on(accepting) else {
        tracing::debug!("whoever was introduced proved no identity");
        direct::give_back(runtime);
        return None;
    };
    let end = met.get_ref().1;
    // Over a stream of bytes, rustls lets in whoever names no protocol at all.
    let speaks_this = end.alpn_protocol() == Some(INTRODUCED_ALPN);
    let shown = end.peer_certificates().unwrap_or_default();
    let is_there = proofs::proved_by(shown) == Some(client);
    if !(speaks_this && is_there && offer.is_for_client(client)) {
        tracing::debug!("whoever was introduced is not known, or another one");
        direct::give_back(runtime);
        return None;
    }

    let (receive, send) = split(met);
    let mut talk = Talk::over(send, receive);
    let (endpoint, connection) = direct::accept(runtime, &mut talk, offer, client)?;
    tracing::info!(fingerprint = %client, "a client was introduced and came by a direct path");
    Some(Client {
        connection,
        endpoint: Some(Aside::keeping(endpoint)),
        moves: None,
        route: Route::by(By::DirectPath),
    })
}

#[cfg(test)]
mod tests;

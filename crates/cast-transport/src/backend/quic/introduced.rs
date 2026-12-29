//! Connections between two machines that share no address.
//!
//! Somebody that both can reach passes bytes on between them. Over that pipe
//! the two speak TLS with each other, in which each proves its identity, and
//! in there they say what a client and its host otherwise say over a first
//! connection ([`direct`]). So whoever passes the bytes on reads nothing of
//! them, and cannot make up an address that either would send packets to.
//! They can stop passing them on, and that is all (ADR 0070).

use std::sync::Arc;
use std::thread;

use cast_identity::{Fingerprint, Identity, tls as proofs};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, split};
use tokio::sync::Semaphore;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::config::{INTRODUCED_CLIENTS, STALL_TIMEOUT};
use super::direct::{self, Direct, Offer, Talk, WORD_TIMEOUT};
use super::link::{self, Aside, Endpoint, setup_error};
use super::tls::{self, INTRODUCED_ALPN};
use super::waiting_room::{Client, WaitingRoom};
use super::{SERVER_NAME, refusal_of};
use crate::{Connection, ReceiveLimits, TransportError};

/// Connects to a host at whose other end of `pipe` an [`Introducer`] is, by a
/// direct path that the two open with what they say through the pipe, to
/// accept from it messages within `limits`.
///
/// Whoever carries the pipe need not be trusted: the connection is refused
/// unless the host proves the identity whose fingerprint is `host`, in the
/// pipe and on the path. To the host this side proves `identity`. The pipe is
/// not needed any more once this returns.
///
/// # Errors
///
/// Returns [`TransportError::Connect`] when it is not the host that is there,
/// or no path to it opens, and [`TransportError::Setup`] when this side cannot
/// begin.
pub fn connect_introduced(
    pipe: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
    direct: &Direct,
) -> Result<Connection, TransportError> {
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
            let failed = refusal_of(&refused, host).unwrap_or(failed);
            return Err(TransportError::Connect(failed));
        }
    };

    let (receive, send) = split(met);
    let mut talk = Talk::over(send, receive);
    let (endpoint, connection) = direct::connect(runtime, &mut talk, direct, || None, over_it)
        .map_err(|why| {
            TransportError::Connect(format!(
                "no way between the two machines opened: {why}. An address that both can use, \
                 as one of a VPN, needs none"
            ))
        })?;
    Ok(link::establish(
        &endpoint,
        connection,
        limits,
        STALL_TIMEOUT,
    ))
}

/// Lets clients in to a [`QuicListener`](super::QuicListener) that reach it
/// by nothing but a pipe that somebody else carries.
#[derive(Debug)]
pub struct Introducer {
    room: Arc<WaitingRoom>,
    offer: Arc<Offer>,
    /// What this side proves in the pipe.
    inside: Arc<rustls::ServerConfig>,
    /// Places for clients that are being met.
    places: Arc<Semaphore>,
}

impl Introducer {
    pub(super) fn into_the(
        room: &Arc<WaitingRoom>,
        offer: Offer,
        identity: &Identity,
    ) -> Result<Self, TransportError> {
        let inside = proofs::server(identity, &[INTRODUCED_ALPN]).map_err(setup_error)?;
        Ok(Self {
            room: Arc::clone(room),
            offer: Arc::new(offer),
            inside: Arc::new(inside),
            places: Arc::new(Semaphore::new(INTRODUCED_CLIENTS)),
        })
    }

    /// Meets the client at the other end of `pipe`, which calls
    /// [`connect_introduced`], and opens a direct path to it if it proves
    /// that it is one the host knows. It then waits with the listener like
    /// any other.
    ///
    /// Returns at once. Few are met at the same time; one beyond them is let
    /// go of.
    pub fn introduce(&self, pipe: impl AsyncRead + AsyncWrite + Send + Unpin + 'static) {
        let Ok(place) = Arc::clone(&self.places).try_acquire_owned() else {
            tracing::debug!("too many clients are being met already");
            return;
        };
        let room = Arc::clone(&self.room);
        let offer = Arc::clone(&self.offer);
        let inside = Arc::clone(&self.inside);
        // It blocks, and it takes some seconds.
        thread::spawn(move || {
            let met = meet(pipe, &offer, inside);
            drop(place);
            let Some(client) = met else { return };
            let from = client.connection.remote_address().ip();
            if let Some(place) = room.hold_a_place(from) {
                place.seat(client);
            } else {
                tracing::debug!("a client that was met has no place to wait");
            }
        });
    }
}

/// The client at the other end of `pipe`, over a direct path, if it proves
/// `inside` that the `offer` is for it.
fn meet(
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
    let shown = met.get_ref().1.peer_certificates().unwrap_or_default();
    let known = proofs::proved_by(shown).filter(|client| offer.is_for_client(*client));
    let Some(client) = known else {
        tracing::debug!("whoever was introduced is not known");
        direct::give_back(runtime);
        return None;
    };

    let (receive, send) = split(met);
    let mut talk = Talk::over(send, receive);
    let (endpoint, connection) = direct::accept(runtime, &mut talk, offer, client)?;
    tracing::info!(fingerprint = %client, "a client was introduced and came by a direct path");
    Some(Client {
        connection,
        endpoint: Some(Aside::keeping(endpoint)),
        moves: None,
    })
}

#[cfg(test)]
mod tests;

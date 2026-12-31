//! Who may come in to a host, and how somebody new gets to be one of them.

mod invitation;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use self::invitation::Invitation;
use crate::exchange::HostExchange;
use crate::{
    Code, Fingerprint, InvalidShare, KnownClient, KnownClients, NoRandomness, Parties, Proof,
    Rights, Share, StoreError,
};

/// What a host asks who may come in.
///
/// Those that come in are the clients it was paired with and those its user
/// named by their fingerprints. What it knows of them is read from the file
/// each time somebody asks, so a client that is forgotten, by whichever
/// program, is one no more at once. If the file cannot be read, nobody in it
/// comes in.
///
/// Somebody new comes in by an [invitation](Self::invite), of which there is
/// one at the most.
#[derive(Debug)]
pub struct Guests {
    /// What this host proves.
    host: Fingerprint,
    known: KnownClients,
    /// Those that may control the host although they are not in the file.
    named: Vec<Fingerprint>,
    /// The server through which the host is found from other networks.
    server: Option<String>,
    invitation: Mutex<Option<Invitation>>,
    /// How many invitations there were, by which each is told from others.
    invitations: AtomicU64,
    /// Whether it was said that the file cannot be read.
    is_unreadable: AtomicBool,
}

/// An invitation that is open, for the user of the host to see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invited {
    /// By which it is told from any other of this host.
    pub number: u64,
    /// What the client has to have.
    pub code: Code,
    /// What it may do from then on.
    pub may: Rights,
    /// When the time of the code runs out.
    pub until: Instant,
}

/// An exchange with a client that has yet to prove that it has the code.
#[derive(Debug)]
pub struct Answered {
    client: Fingerprint,
    exchange: HostExchange,
    /// The invitation it goes by.
    invitation: u64,
}

/// A client that was paired with the host just now.
#[derive(Debug)]
pub struct Paired {
    /// What is known of it from now on.
    pub client: KnownClient,
    /// What proves to the client that the host has the code too.
    pub proof: Proof,
}

/// Reasons why a host does not pair with a client.
#[derive(Debug, thiserror::Error)]
pub enum TurnedAway {
    /// Nobody is invited: nobody was, or the code was used, ran out, or was
    /// guessed wrong too often.
    #[error("there is no code to pair with")]
    NotInvited,
    /// The client has another code, or somebody is between it and the host.
    #[error("the code is not the one of this host")]
    WrongCode {
        /// How many more times one may be tried. At none the code is dead.
        tries_left: u32,
    },
    /// The client does not follow the exchange.
    #[error(transparent)]
    Invalid(#[from] InvalidShare),
    /// The client had the code, and could not be remembered. The code is
    /// used all the same.
    #[error("the client could not be remembered")]
    NotKept(#[from] StoreError),
}

impl Guests {
    /// How long a code is good for: the time to walk to the other machine
    /// and type it there.
    pub const CODE_LIFETIME: Duration = Duration::from_mins(5);

    /// The guests of the host that proves the identity `host`: the clients
    /// it has in `known`, and those `named`, which may control it.
    #[must_use]
    pub fn new(host: Fingerprint, known: KnownClients, named: Vec<Fingerprint>) -> Self {
        Self {
            host,
            known,
            named,
            server: None,
            invitation: Mutex::default(),
            invitations: AtomicU64::new(0),
            is_unreadable: AtomicBool::new(false),
        }
    }

    /// The same guests of a host that is found from other networks through
    /// `server`, if through any: whoever is paired with it is told.
    #[must_use]
    pub fn told_of(mut self, server: Option<String>) -> Self {
        self.server = server;
        self
    }

    /// The server that whoever is paired is told of.
    #[must_use]
    pub fn server(&self) -> Option<&str> {
        self.server.as_deref()
    }

    /// What `client` may do, or none if it may not come in.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when it is not known, because the file of
    /// the clients cannot be read.
    pub fn rights_of(&self, client: Fingerprint) -> Result<Option<Rights>, StoreError> {
        if self.named.contains(&client) {
            return Ok(Some(Rights::Control));
        }
        let known = self.known.all()?.into_iter();
        let mut same = known.filter(|known| known.fingerprint == client);
        Ok(same.next().map(|known| known.may))
    }

    /// Like [`rights_of`](Self::rights_of), for somebody at the door: when it
    /// is not known what they may do, they may not come in. That the file
    /// cannot be read is logged once, and not for everybody who comes.
    pub fn admits(&self, client: Fingerprint) -> Option<Rights> {
        match self.rights_of(client) {
            Ok(rights) => {
                self.is_unreadable.store(false, Ordering::Relaxed);
                rights
            }
            Err(error) => {
                if !self.is_unreadable.swap(true, Ordering::Relaxed) {
                    let why = std::error::Error::source(&error).map(ToString::to_string);
                    tracing::error!(%error, why, "no client that was paired gets in");
                }
                None
            }
        }
    }

    /// What the user of the host knows `client` by: its name, or else the
    /// first digits of its fingerprint.
    pub fn name_of(&self, client: Fingerprint) -> String {
        let known = self.known.all().unwrap_or_default().into_iter();
        let mut same = known.filter(|known| known.fingerprint == client);
        let name = same.next().and_then(|known| known.name);
        name.unwrap_or_else(|| client.first_digits())
    }

    /// Whether any client that may come in may control the host.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the file of the clients cannot be read.
    pub fn may_be_controlled(&self) -> Result<bool, StoreError> {
        let known = self.known.all()?;
        Ok(!self.named.is_empty() || known.iter().any(|client| client.may == Rights::Control))
    }

    /// Whether nobody at all may come in, and nobody is invited.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the file of the clients cannot be read.
    pub fn is_nobody(&self) -> Result<bool, StoreError> {
        Ok(self.named.is_empty() && self.invitation().is_none() && self.known.all()?.is_empty())
    }

    /// Invites one client, which has the code that is returned, to do what
    /// `may` says from then on. The host calls it `name`, if anything.
    ///
    /// The code is good for one client, for the time of `lasting`, and until
    /// it was guessed wrong three times. An invitation before this one is
    /// taken back.
    ///
    /// # Errors
    ///
    /// Returns [`NoRandomness`] when no code can be made up.
    pub fn invite(
        &self,
        may: Rights,
        name: Option<String>,
        lasting: Duration,
    ) -> Result<Code, NoRandomness> {
        let code = Code::generate()?;
        let until = Instant::now() + lasting;
        let number = self.invitations.fetch_add(1, Ordering::Relaxed);
        *self.invitation() = Some(Invitation::new(number, code.clone(), may, name, until));
        Ok(code)
    }

    /// Whether somebody new may come in at `now`, if they have the code.
    pub fn is_inviting(&self, now: Instant) -> bool {
        self.invited(now).is_some()
    }

    /// The invitation that is open at `now`, if there is one.
    pub fn invited(&self, now: Instant) -> Option<Invited> {
        let invitation = self.invitation();
        let open = invitation.as_ref().filter(|open| !open.is_over(now));
        open.map(Invitation::to_be_seen)
    }

    /// Takes the invitation back, if there is one.
    pub fn uninvite(&self) {
        *self.invitation() = None;
    }

    /// Takes the invitation back if its time has run out by `now`, and says
    /// whether it did.
    pub fn expire(&self, now: Instant) -> bool {
        self.invitation()
            .take_if(|open| open.is_over(now))
            .is_some()
    }

    /// Answers the `share` of `client`, which says that it has the code.
    /// Nothing that is returned says whether it does.
    ///
    /// # Errors
    ///
    /// Returns [`TurnedAway`] when nobody is invited at `now`, or `share` is
    /// none.
    pub fn answer(
        &self,
        client: Fingerprint,
        share: &Share,
        now: Instant,
    ) -> Result<(Share, Answered), TurnedAway> {
        let open = self.invitation();
        let open = open.as_ref().filter(|open| !open.is_over(now));
        let open = open.ok_or(TurnedAway::NotInvited)?;
        let parties = Parties {
            client,
            host: self.host,
        };
        let (exchange, own) = HostExchange::answer(open.code(), &parties, share)?;
        let answered = Answered {
            client,
            exchange,
            invitation: open.number(),
        };
        Ok((own, answered))
    }

    /// Lets the client of `answered` in for good if `proof` says that it has
    /// the code, at `now`. The invitation is over then.
    ///
    /// However many clients try at once, their guesses are counted one after
    /// another.
    ///
    /// # Errors
    ///
    /// Returns [`TurnedAway`] when the proof is wrong, the invitation it goes
    /// by is over, or the client cannot be remembered.
    pub fn settle(
        &self,
        answered: &Answered,
        proof: &Proof,
        now: Instant,
    ) -> Result<Paired, TurnedAway> {
        let mut invitation = self.invitation();
        let open = invitation
            .as_mut()
            .filter(|open| open.number() == answered.invitation && !open.is_over(now))
            .ok_or(TurnedAway::NotInvited)?;
        let Some(own) = answered.exchange.check(proof) else {
            let tries_left = open.was_guessed_wrong();
            if tries_left == 0 {
                *invitation = None;
            }
            return Err(TurnedAway::WrongCode { tries_left });
        };
        let client = open.guest(answered.client);
        // Before anything can fail: a code is good for one client.
        *invitation = None;
        drop(invitation);
        self.known.add(client.clone())?;
        Ok(Paired { client, proof: own })
    }

    fn invitation(&self) -> MutexGuard<'_, Option<Invitation>> {
        // Every change leaves it whole, so it is usable even if a thread
        // panicked while holding it.
        self.invitation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;

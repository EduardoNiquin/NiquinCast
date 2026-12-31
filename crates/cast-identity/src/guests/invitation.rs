//! The invitation of one client that the host does not know yet.

use std::time::Instant;

use super::Invited;
use crate::{Code, Fingerprint, KnownClient, Rights};

/// How often a code may be guessed wrong: once is a slip of the finger, and
/// twice happens.
const TRIES: u32 = 3;

/// An invitation that is open.
#[derive(Debug)]
pub(super) struct Invitation {
    /// Which of the invitations of the host this is.
    number: u64,
    code: Code,
    may: Rights,
    name: Option<String>,
    until: Instant,
    tries_left: u32,
}

impl Invitation {
    pub(super) fn new(
        number: u64,
        code: Code,
        may: Rights,
        name: Option<String>,
        until: Instant,
    ) -> Self {
        Self {
            number,
            code,
            may,
            name,
            until,
            tries_left: TRIES,
        }
    }

    pub(super) fn number(&self) -> u64 {
        self.number
    }

    pub(super) fn code(&self) -> &Code {
        &self.code
    }

    /// What the user of the host sees of it.
    pub(super) fn to_be_seen(&self) -> Invited {
        Invited {
            number: self.number,
            code: self.code.clone(),
            may: self.may,
            until: self.until,
        }
    }

    /// Whether its time has run out by `now`.
    pub(super) fn is_over(&self, now: Instant) -> bool {
        now >= self.until
    }

    /// Counts a wrong guess, and returns how many more there may be.
    pub(super) fn was_guessed_wrong(&mut self) -> u32 {
        self.tries_left = self.tries_left.saturating_sub(1);
        self.tries_left
    }

    /// What is known of `client` once it has come by this invitation.
    pub(super) fn guest(&self, client: Fingerprint) -> KnownClient {
        KnownClient {
            fingerprint: client,
            may: self.may,
            name: self.name.clone(),
        }
    }
}

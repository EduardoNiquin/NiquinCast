//! The clients a host knows, and what each may do.

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::{Fingerprint, ForgetError, StoreError};

/// File of the list, in the directory it is kept in.
const FILE: &str = "clients.json";

/// What a client may do with a host that knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rights {
    /// Its user sees and hears the host.
    Watch,
    /// Its user also has the pointer, the keyboard and the gamepads of the
    /// host, and with them all that the user of the host can do.
    Control,
}

impl fmt::Display for Rights {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Watch => "watch",
            Self::Control => "watch and control",
        })
    }
}

/// A client that a host was paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownClient {
    /// What it is known by.
    pub fingerprint: Fingerprint,
    /// What it may do.
    pub may: Rights,
    /// What the user of the host calls it, if they gave it a name.
    pub name: Option<String>,
}

/// The clients a host was paired with, kept in a file.
#[derive(Debug)]
pub struct KnownClients(Store<KnownClient>);

impl KnownClients {
    /// Those kept in `directory`.
    #[must_use]
    pub fn in_directory(directory: &Path) -> Self {
        Self(Store::at(directory.join(FILE)))
    }

    /// All of them, in the order they were paired.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the file cannot be read. Nobody is
    /// known then.
    pub fn all(&self) -> Result<Vec<KnownClient>, StoreError> {
        self.0.read()
    }

    /// Adds `client`, in place of what was known of the same one.
    ///
    /// Whoever calls this knows that it is the one its user means, as after a
    /// pairing in either direction.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the list cannot be read or kept.
    pub fn add(&self, client: KnownClient) -> Result<(), StoreError> {
        self.0.change(|known| {
            known.retain(|other| other.fingerprint != client.fingerprint);
            known.push(client);
            Ok(())
        })
    }

    /// Forgets the client called `whom`, by its name or by the first digits
    /// of its fingerprint, eight at least, and returns what was known of it.
    ///
    /// # Errors
    ///
    /// Returns a [`ForgetError`] when no client or more than one is called
    /// so, or the list cannot be read or kept.
    pub fn forget(&self, whom: &str) -> Result<KnownClient, ForgetError> {
        let digits = whom.to_ascii_lowercase();
        let is_named = |client: &KnownClient| client.name.as_deref() == Some(whom);
        let begins_so = |client: &KnownClient| {
            digits.len() >= Fingerprint::LEAST_DIGITS
                && client.fingerprint.to_string().starts_with(&digits)
        };
        self.0.change(|known| {
            let mut found =
                (0..known.len()).filter(|&at| is_named(&known[at]) || begins_so(&known[at]));
            match (found.next(), found.next()) {
                (Some(at), None) => Ok(known.remove(at)),
                (None, _) => Err(ForgetError::Nobody(whom.to_owned())),
                (Some(_), Some(_)) => Err(ForgetError::Several(whom.to_owned())),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(number: u8, name: Option<&str>) -> KnownClient {
        KnownClient {
            fingerprint: Fingerprint::from([number; 32]),
            may: Rights::Watch,
            name: name.map(str::to_owned),
        }
    }

    fn known(clients: &[KnownClient]) -> (tempfile::TempDir, KnownClients) {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownClients::in_directory(directory.path());
        for client in clients {
            known.add(client.clone()).unwrap();
        }
        (directory, known)
    }

    #[test]
    fn a_client_that_is_paired_again_is_known_once_as_the_last_time() {
        let (_directory, known) = known(&[client(1, None), client(2, None)]);
        let again = KnownClient {
            may: Rights::Control,
            ..client(1, Some("laptop"))
        };

        known.add(again.clone()).unwrap();

        assert_eq!(known.all().unwrap(), [client(2, None), again]);
    }

    #[test]
    fn a_client_is_forgotten_by_its_name_or_the_first_digits_of_its_fingerprint() {
        let laptop = client(0xAB, Some("laptop"));
        for whom in ["laptop", "abababab", "ABABABABAB", &"ab".repeat(32)] {
            let (_directory, known) = known(&[client(1, None), laptop.clone()]);

            assert_eq!(known.forget(whom).unwrap(), laptop, "{whom:?}");
            assert_eq!(known.all().unwrap(), [client(1, None)]);
        }
    }

    #[test]
    fn nobody_is_forgotten_who_was_not_clearly_named() {
        let clients = [client(1, Some("same")), client(2, Some("same"))];
        let (_directory, known) = known(&clients);

        // Too few digits, a beginning of a name, and nothing at all.
        for whom in ["0101010", "sam", "", "03030303"] {
            let forgotten = known.forget(whom);
            assert!(
                matches!(forgotten, Err(ForgetError::Nobody(_))),
                "{whom:?} gave {forgotten:?}"
            );
        }
        let forgotten = known.forget("same");
        assert!(matches!(forgotten, Err(ForgetError::Several(_))));
        assert_eq!(known.all().unwrap(), clients);
    }

    #[test]
    fn what_a_client_may_do_is_kept_in_words() {
        let controls = KnownClient {
            may: Rights::Control,
            ..client(1, None)
        };
        let (_directory, known) = known(&[client(2, None), controls]);

        let text = std::fs::read_to_string(known.0.path()).unwrap();

        // Read by whoever opens the file, and by later versions.
        assert!(text.contains(r#""may": "watch""#), "{text}");
        assert!(text.contains(r#""may": "control""#), "{text}");
        assert!(text.contains(&"02".repeat(32)), "{text}");
    }
}

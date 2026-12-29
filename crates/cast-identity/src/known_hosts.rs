//! The hosts a client knows, each by the address its user gives.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::{Fingerprint, ForgetError, StoreError};

/// File of the list, in the directory it is kept in.
const FILE: &str = "hosts.json";

/// A host that a client was paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownHost {
    /// The address it was reached at, as the user gave it.
    pub address: String,
    /// What it has to prove there.
    pub fingerprint: Fingerprint,
    /// What the user calls it, if they gave it a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The hosts a client was paired with, kept in a file.
#[derive(Debug)]
pub struct KnownHosts(Store<KnownHost>);

impl KnownHosts {
    /// Those kept in `directory`.
    #[must_use]
    pub fn in_directory(directory: &Path) -> Self {
        Self(Store::at(directory.join(FILE)))
    }

    /// All of them, in the order they were paired.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the file cannot be read.
    pub fn all(&self) -> Result<Vec<KnownHost>, StoreError> {
        self.0.read()
    }

    /// The identity that the host at `address` has to prove, if one is known
    /// there. Capitals make no difference, as they make none to a name.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the file cannot be read.
    pub fn at(&self, address: &str) -> Result<Option<Fingerprint>, StoreError> {
        let known = self.all()?.into_iter();
        let mut there = known.filter(|host| is_same(&host.address, address));
        Ok(there.next().map(|host| host.fingerprint))
    }

    /// Remembers that the host at `address` proves the identity
    /// `fingerprint`, in place of any that was known there. It keeps the name
    /// that the user gave to what is at that address.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the list cannot be read or kept.
    pub fn remember(&self, address: &str, fingerprint: Fingerprint) -> Result<(), StoreError> {
        self.0.change(|known| {
            let before = known.extract_if(.., |host| is_same(&host.address, address));
            let name = before.filter_map(|host| host.name).last();
            known.push(KnownHost {
                address: address.to_owned(),
                fingerprint,
                name,
            });
            Ok(())
        })
    }

    /// Calls the host at `address` by `name` from now on, or by its address
    /// alone if that is none.
    ///
    /// # Errors
    ///
    /// Returns a [`ForgetError`] when none is known there, or the list
    /// cannot be read or kept.
    pub fn rename(&self, address: &str, name: Option<String>) -> Result<(), ForgetError> {
        self.0.change(|known| {
            let mut there = known
                .iter_mut()
                .filter(|host| is_same(&host.address, address));
            let host = there
                .next()
                .ok_or_else(|| ForgetError::Nobody(address.to_owned()))?;
            host.name = name;
            Ok(())
        })
    }

    /// Forgets the host at `address`, and returns what was known of it.
    ///
    /// # Errors
    ///
    /// Returns a [`ForgetError`] when none is known there, or the list
    /// cannot be read or kept.
    pub fn forget(&self, address: &str) -> Result<KnownHost, ForgetError> {
        self.0.change(|known| {
            let at = known
                .iter()
                .position(|host| is_same(&host.address, address));
            at.map(|at| known.remove(at))
                .ok_or_else(|| ForgetError::Nobody(address.to_owned()))
        })
    }
}

/// Whether two addresses are written the same.
fn is_same(one: &str, other: &str) -> bool {
    one.trim().eq_ignore_ascii_case(other.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the host numbered `number` proves.
    fn host(number: u8) -> Fingerprint {
        Fingerprint::from([number; 32])
    }

    fn hosts() -> (tempfile::TempDir, KnownHosts) {
        let directory = tempfile::tempdir().unwrap();
        let hosts = KnownHosts::in_directory(directory.path());
        (directory, hosts)
    }

    #[test]
    fn a_host_is_known_at_its_address_and_nowhere_else() {
        let (_directory, hosts) = hosts();
        hosts.remember("desk.example:47800", host(1)).unwrap();

        assert_eq!(hosts.at("Desk.example:47800").unwrap(), Some(host(1)));
        assert_eq!(hosts.at("desk.example:47801").unwrap(), None);
        assert_eq!(hosts.at("desk.example").unwrap(), None);
    }

    #[test]
    fn a_host_that_is_paired_again_at_its_address_takes_the_place_of_the_one_before() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1)).unwrap();

        hosts.remember("192.0.2.1:47800", host(2)).unwrap();

        assert_eq!(hosts.at("192.0.2.1:47800").unwrap(), Some(host(2)));
        assert_eq!(hosts.all().unwrap().len(), 1);
    }

    #[test]
    fn a_host_is_called_as_its_user_likes_also_after_it_is_paired_again() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1)).unwrap();
        hosts.remember("192.0.2.2:47800", host(2)).unwrap();
        let names = || -> Vec<_> {
            let known = hosts.all().unwrap().into_iter();
            known.map(|host| host.name).collect()
        };
        assert_eq!(names(), [None, None]);

        let desk = || Some("Desk".to_owned());
        hosts.rename("192.0.2.1:47800", desk()).unwrap();
        assert_eq!(names(), [desk(), None]);
        hosts.remember("192.0.2.1:47800", host(3)).unwrap();
        assert_eq!(names(), [None, desk()]);

        hosts.rename("192.0.2.1:47800", None).unwrap();
        assert_eq!(names(), [None, None]);
        let nowhere = hosts.rename("192.0.2.3:47800", desk());
        assert!(matches!(nowhere, Err(ForgetError::Nobody(_))));
    }

    #[test]
    fn a_list_from_before_hosts_had_names_is_read() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1)).unwrap();

        let text = std::fs::read_to_string(hosts.0.path()).unwrap();

        // As it was written then, so that such a program reads it too.
        assert!(!text.contains("name"), "{text}");
        assert_eq!(hosts.all().unwrap()[0].name, None);
    }

    #[test]
    fn a_host_that_is_forgotten_is_not_known_any_more() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1)).unwrap();
        hosts.remember("192.0.2.2:47800", host(2)).unwrap();

        let forgotten = hosts.forget("192.0.2.1:47800").unwrap();

        assert_eq!(forgotten.fingerprint, host(1));
        assert_eq!(hosts.at("192.0.2.1:47800").unwrap(), None);
        assert_eq!(hosts.at("192.0.2.2:47800").unwrap(), Some(host(2)));
        let again = hosts.forget("192.0.2.1:47800");
        assert!(matches!(again, Err(ForgetError::Nobody(_))));
    }

    #[test]
    fn a_damaged_list_knows_no_host_and_says_so() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1)).unwrap();
        std::fs::write(hosts.0.path(), "{").unwrap();

        let known = hosts.at("192.0.2.1:47800");

        assert!(matches!(known, Err(StoreError::Damaged { .. })));
    }
}

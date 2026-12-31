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
    /// The address it was reached at, as the user gave it. For one that was
    /// paired with through a server it is how its fingerprint begins, which
    /// leads nowhere: it has no port.
    pub address: String,
    /// What it has to prove there.
    pub fingerprint: Fingerprint,
    /// What the user calls it, if they gave it a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The server through which it is found from other networks, as it said
    /// when it was paired. It is for this host and for nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

impl KnownHost {
    /// Whether it is the one at `address`. Capitals make no difference, as they
    /// make none to a name.
    #[must_use]
    pub fn is_at(&self, address: &str) -> bool {
        self.address.trim().eq_ignore_ascii_case(address.trim())
    }

    /// Whether an address is known at which it may answer. If not, its server
    /// alone finds it.
    #[must_use]
    pub fn has_address(&self) -> bool {
        self.address != self.fingerprint.first_digits()
    }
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

    /// The host at `address`, if one is known there.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the file cannot be read.
    pub fn at(&self, address: &str) -> Result<Option<KnownHost>, StoreError> {
        let mut known = self.all()?.into_iter();
        Ok(known.find(|host| host.is_at(address)))
    }

    /// Remembers that the host at `address` proves the identity
    /// `fingerprint`, in place of any that was known there, and is found through
    /// `server` from other networks, if it said so. It keeps the name that the
    /// user gave to what is at that address, or to this host while it had none.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the list cannot be read or kept.
    pub fn remember(
        &self,
        address: &str,
        fingerprint: Fingerprint,
        server: Option<String>,
    ) -> Result<(), StoreError> {
        self.0.change(|known| {
            let is_nowhere =
                |host: &KnownHost| host.fingerprint == fingerprint && !host.has_address();
            let nowhere = known.extract_if(.., |host| is_nowhere(host)).last();
            let before = known.extract_if(.., |host| host.is_at(address));
            let name = before.filter_map(|host| host.name).last();
            let name = name.or_else(|| nowhere?.name);
            known.push(KnownHost {
                address: address.to_owned(),
                fingerprint,
                name,
                server,
            });
            Ok(())
        })
    }

    /// Remembers the host that proves `fingerprint`, whose address is not known,
    /// and that it is found through `server`. One that is known already keeps
    /// the address and the name it has. Any other is at the first digits of its
    /// fingerprint, by which its user can ask for it. Returns what is known of
    /// it from now on.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the list cannot be read or kept.
    pub fn remember_without_address(
        &self,
        fingerprint: Fingerprint,
        server: String,
    ) -> Result<KnownHost, StoreError> {
        self.0.change(|known| {
            let is_same = |host: &KnownHost| host.fingerprint == fingerprint;
            let before = known.extract_if(.., |host| is_same(host)).last();
            let (address, name) = before.map_or_else(
                || (fingerprint.first_digits(), None),
                |host| (host.address, host.name),
            );
            // Another one may begin alike, by some chance or by design.
            known.retain(|host| !host.is_at(&address));
            let host = KnownHost {
                address,
                fingerprint,
                name,
                server: Some(server),
            };
            known.push(host.clone());
            Ok(host)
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
            let host = known
                .iter_mut()
                .find(|host| host.is_at(address))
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
            let at = known.iter().position(|host| host.is_at(address));
            at.map(|at| known.remove(at))
                .ok_or_else(|| ForgetError::Nobody(address.to_owned()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the host numbered `number` proves.
    fn host(number: u8) -> Fingerprint {
        Fingerprint::from([number; 32])
    }

    /// What the host at `address` has to prove, of `hosts`.
    fn proved_at(hosts: &KnownHosts, address: &str) -> Option<Fingerprint> {
        hosts.at(address).unwrap().map(|host| host.fingerprint)
    }

    fn hosts() -> (tempfile::TempDir, KnownHosts) {
        let directory = tempfile::tempdir().unwrap();
        let hosts = KnownHosts::in_directory(directory.path());
        (directory, hosts)
    }

    #[test]
    fn a_host_is_known_at_its_address_and_nowhere_else() {
        let (_directory, hosts) = hosts();
        hosts.remember("desk.example:47800", host(1), None).unwrap();

        assert_eq!(proved_at(&hosts, "Desk.example:47800"), Some(host(1)));
        assert_eq!(proved_at(&hosts, "desk.example:47801"), None);
        assert_eq!(proved_at(&hosts, "desk.example"), None);
    }

    #[test]
    fn a_host_that_is_paired_again_at_its_address_takes_the_place_of_the_one_before() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1), None).unwrap();

        hosts.remember("192.0.2.1:47800", host(2), None).unwrap();

        assert_eq!(proved_at(&hosts, "192.0.2.1:47800"), Some(host(2)));
        assert_eq!(hosts.all().unwrap().len(), 1);
    }

    #[test]
    fn a_host_is_called_as_its_user_likes_also_after_it_is_paired_again() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1), None).unwrap();
        hosts.remember("192.0.2.2:47800", host(2), None).unwrap();
        let names = || -> Vec<_> {
            let known = hosts.all().unwrap().into_iter();
            known.map(|host| host.name).collect()
        };
        assert_eq!(names(), [None, None]);

        let desk = || Some("Desk".to_owned());
        hosts.rename("192.0.2.1:47800", desk()).unwrap();
        assert_eq!(names(), [desk(), None]);
        hosts.remember("192.0.2.1:47800", host(3), None).unwrap();
        assert_eq!(names(), [None, desk()]);

        hosts.rename("192.0.2.1:47800", None).unwrap();
        assert_eq!(names(), [None, None]);
        let nowhere = hosts.rename("192.0.2.3:47800", desk());
        assert!(matches!(nowhere, Err(ForgetError::Nobody(_))));
    }

    #[test]
    fn a_host_without_an_address_is_known_by_its_first_digits_and_one_that_has_it_keeps_it() {
        let (_directory, hosts) = hosts();
        let server = || "find.example:443/5d0c".to_owned();
        hosts.remember("192.0.2.1:47800", host(1), None).unwrap();
        hosts
            .rename("192.0.2.1:47800", Some("Desk".to_owned()))
            .unwrap();

        hosts.remember_without_address(host(1), server()).unwrap();
        hosts.remember_without_address(host(2), server()).unwrap();
        hosts.remember_without_address(host(2), server()).unwrap();

        let known = hosts.all().unwrap();
        let told: Vec<_> = known
            .iter()
            .map(|host| (host.address.as_str(), host.name.as_deref()))
            .collect();
        assert_eq!(
            told,
            [("192.0.2.1:47800", Some("Desk")), ("02020202", None)]
        );
        assert!(known.iter().all(|host| host.server == Some(server())));
        assert_eq!(proved_at(&hosts, "02020202"), Some(host(2)));
    }

    #[test]
    fn a_host_that_is_paired_again_at_an_address_is_not_known_twice() {
        let (_directory, hosts) = hosts();
        let server = || "find.example:443/5d0c".to_owned();
        for number in [1, 2] {
            hosts
                .remember_without_address(host(number), server())
                .unwrap();
        }
        hosts.rename("01010101", Some("Desk".to_owned())).unwrap();
        assert!(hosts.all().unwrap().iter().all(|host| !host.has_address()));

        hosts
            .remember("192.0.2.1:47800", host(1), Some(server()))
            .unwrap();

        let known = hosts.all().unwrap();
        let told: Vec<_> = known
            .iter()
            .map(|host| (host.address.as_str(), host.name.as_deref()))
            .collect();
        assert_eq!(
            told,
            [("02020202", None), ("192.0.2.1:47800", Some("Desk"))]
        );
        assert!(known[1].has_address());
    }

    #[test]
    fn the_server_of_a_host_is_the_one_it_said_last_and_no_other_hosts() {
        let (_directory, hosts) = hosts();
        let server = || Some("find.example:443/5d0c".to_owned());
        hosts
            .remember("192.0.2.1:47800", host(1), server())
            .unwrap();
        hosts.remember("192.0.2.2:47800", host(2), None).unwrap();
        hosts
            .rename("192.0.2.1:47800", Some("Desk".to_owned()))
            .unwrap();
        let server_at = |address| hosts.at(address).unwrap().unwrap().server;

        assert_eq!(server_at("192.0.2.1:47800"), server());
        assert_eq!(server_at("192.0.2.2:47800"), None);
        hosts.remember("192.0.2.1:47800", host(1), None).unwrap();
        assert_eq!(server_at("192.0.2.1:47800"), None);
    }

    #[test]
    fn a_list_from_before_hosts_had_names_or_servers_is_read() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1), None).unwrap();

        let text = std::fs::read_to_string(hosts.0.path()).unwrap();

        // As it was written then, so that such a program reads it too.
        assert!(!text.contains("name") && !text.contains("server"), "{text}");
        assert_eq!(hosts.all().unwrap()[0].name, None);
    }

    #[test]
    fn a_host_that_is_forgotten_is_not_known_any_more() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1), None).unwrap();
        hosts.remember("192.0.2.2:47800", host(2), None).unwrap();

        let forgotten = hosts.forget("192.0.2.1:47800").unwrap();

        assert_eq!(forgotten.fingerprint, host(1));
        assert_eq!(proved_at(&hosts, "192.0.2.1:47800"), None);
        assert_eq!(proved_at(&hosts, "192.0.2.2:47800"), Some(host(2)));
        let again = hosts.forget("192.0.2.1:47800");
        assert!(matches!(again, Err(ForgetError::Nobody(_))));
    }

    #[test]
    fn a_damaged_list_knows_no_host_and_says_so() {
        let (_directory, hosts) = hosts();
        hosts.remember("192.0.2.1:47800", host(1), None).unwrap();
        std::fs::write(hosts.0.path(), "{").unwrap();

        let known = hosts.at("192.0.2.1:47800");

        assert!(matches!(known, Err(StoreError::Damaged { .. })));
    }
}

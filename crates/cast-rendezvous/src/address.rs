//! What a user carries from the server to the machines that are to find each
//! other through it.

use std::fmt;
use std::net::Ipv6Addr;
use std::str::FromStr;

use cast_identity::Fingerprint;

/// Between the address and the fingerprint. Neither has one, and no shell
/// makes anything of it.
const SEPARATOR: char = '/';

/// Where a server is, and what it has to prove there. It is written as
/// `name:port/fingerprint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddress {
    /// Its name or address, without the port.
    pub(crate) name: String,
    pub(crate) port: u16,
    pub(crate) fingerprint: Fingerprint,
}

/// The text is not the address of a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not an address as the server prints it: `name:port/fingerprint`")]
pub struct InvalidServerAddress;

impl FromStr for ServerAddress {
    type Err = InvalidServerAddress;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (at, fingerprint) = text.split_once(SEPARATOR).ok_or(InvalidServerAddress)?;
        let (name, port) = at.rsplit_once(':').ok_or(InvalidServerAddress)?;
        // An address of IPv6 has colons of its own, and brackets for that.
        // Nothing else has either.
        let bracketed = name
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'));
        let is_name = match bracketed {
            Some(address) => address.parse::<Ipv6Addr>().is_ok(),
            None => is_name(name),
        };
        if !is_name {
            return Err(InvalidServerAddress);
        }
        let name = bracketed.unwrap_or(name);
        Ok(Self {
            name: name.to_owned(),
            port: port.parse().map_err(|_| InvalidServerAddress)?,
            fingerprint: fingerprint.parse().map_err(|_| InvalidServerAddress)?,
        })
    }
}

/// Whether `text` can be the name of a machine or an address of IPv4. A peer may
/// say it and a person reads it, so nothing else gets through: no control
/// character, and none that has a line read otherwise than it is.
fn is_name(text: &str) -> bool {
    /// Of a name in DNS.
    const LONGEST: usize = 253;
    let is_of_a_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_');
    (1..=LONGEST).contains(&text.len()) && text.chars().all(is_of_a_name)
}

impl fmt::Display for ServerAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            name,
            port,
            fingerprint,
        } = self;
        if name.contains(':') {
            write!(f, "[{name}]:{port}{SEPARATOR}{fingerprint}")
        } else {
            write!(f, "{name}:{port}{SEPARATOR}{fingerprint}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_as_it_is_written() {
        let fingerprint = "ab".repeat(32);
        for at in ["find.example:443", "192.0.2.1:8443", "[2001:db8::1]:443"] {
            let text = format!("{at}/{fingerprint}");

            let address: ServerAddress = text.parse().unwrap();

            assert_eq!(address.to_string(), text);
        }
    }

    #[test]
    fn a_name_that_no_machine_can_have_is_none() {
        let fingerprint = "ab".repeat(32);
        let parsed = |name: &str| format!("{name}:443/{fingerprint}").parse::<ServerAddress>();
        for name in [
            "find.example",
            "192.0.2.1",
            "my_server-2",
            "xn--bcher-kva.example",
        ] {
            assert!(parsed(name).is_ok(), "{name:?}");
        }
        for hidden in [
            "\0", "\x1b[2J", "\u{9b}2J", "\n", "\r", "\t", " ", "\u{202e}", "\u{200b}", "é", "'",
            "%", "$(x)",
        ] {
            for name in [format!("find{hidden}.example"), hidden.to_owned()] {
                assert_eq!(parsed(&name), Err(InvalidServerAddress), "{name:?}");
            }
        }
        assert!(parsed(&"a".repeat(253)).is_ok());
        assert!(parsed(&"a".repeat(254)).is_err());
    }

    #[test]
    fn an_address_that_lacks_something_is_none() {
        let fingerprint = "ab".repeat(32);
        for text in [
            "",
            "find.example:443",
            &format!("find.example/{fingerprint}"),
            &format!(":443/{fingerprint}"),
            &format!("find.example:https/{fingerprint}"),
            &format!("[find.example]:443/{fingerprint}"),
            &format!("[[2001:db8::1]:443/{fingerprint}"),
            &format!("find].example:443/{fingerprint}"),
            &format!("2001:db8::1:443/{fingerprint}"),
            &format!("[2001:db8::1:443/{fingerprint}"),
            "find.example:443/abcd",
        ] {
            assert_eq!(
                text.parse::<ServerAddress>(),
                Err(InvalidServerAddress),
                "accepted {text:?}"
            );
        }
    }
}

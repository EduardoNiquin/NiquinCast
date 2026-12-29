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
            None => !name.is_empty() && !name.contains([':', '[', ']']),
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

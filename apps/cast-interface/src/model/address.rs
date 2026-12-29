//! Addresses as people type them.

use std::net::{IpAddr, SocketAddr};

use cast_local::PORT;

/// The address of a host that `text` means, with the usual port if it names
/// none, or nothing if it means no address.
pub(crate) fn of_a_host(text: &str) -> Option<String> {
    if let Some(address) = to_listen_on(text) {
        return Some(address.to_string());
    }
    let text = text.trim();
    let (name, port) = match text.split_once(':') {
        Some((name, port)) => (name, port.parse().ok().filter(|&port| port != 0)?),
        None => (text, PORT),
    };
    let is_of_a_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '.' | '_');
    (!name.is_empty() && name.chars().all(is_of_a_name)).then(|| format!("{name}:{port}"))
}

/// The address of this computer that `text` means, with the usual port if it
/// names none, or nothing if it means none.
pub(crate) fn to_listen_on(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    let with_port = text.parse().ok();
    with_port.or_else(|| Some(SocketAddr::new(text.parse::<IpAddr>().ok()?, PORT)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_without_a_port_gets_the_usual_one() {
        for (typed, meant) in [
            (" 192.0.2.1 ", "192.0.2.1:47800"),
            ("192.0.2.1:5000", "192.0.2.1:5000"),
            ("desk", "desk:47800"),
            ("desk.example:5000", "desk.example:5000"),
            ("2001:db8::1", "[2001:db8::1]:47800"),
            ("[2001:db8::1]:5000", "[2001:db8::1]:5000"),
        ] {
            assert_eq!(of_a_host(typed).as_deref(), Some(meant), "{typed:?}");
        }
    }

    #[test]
    fn what_is_no_address_is_not_taken_for_one() {
        for typed in [
            "", "  ", ":5000", "desk:", "desk:x", "desk:0", "my desk", "a:1:2",
        ] {
            assert_eq!(of_a_host(typed), None, "{typed:?}");
        }
        for typed in ["", "desk", "192.0.2.1:x", "192.0.2"] {
            assert_eq!(to_listen_on(typed), None, "{typed:?}");
        }
    }
}

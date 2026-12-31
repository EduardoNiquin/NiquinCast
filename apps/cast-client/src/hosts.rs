//! The part of the command line about which host this is.

use anyhow::Context;
use cast_core::console;
use cast_identity::{Code, Fingerprint, Identity, KnownHost, KnownHosts};
use cast_rendezvous::{ServerAddress, ShortName};
use cast_session::ClientPipeline;
use cast_transport::backend::{pipe, quic};
use clap::Args;

use crate::reach::found_at;

/// Which host this client takes for the right one.
#[derive(Debug, Args)]
pub(crate) struct HostOptions {
    /// Pair with the host first, over the code that `cast-host --pair` shows
    /// there. From then on the address is enough. A host on another network
    /// shows a number of nine digits beside it, which stands for the address
    /// together with `--signal`; `--paired` says what it is called from then
    /// on.
    #[arg(long, value_name = "CODE", conflicts_with = "fingerprint")]
    pair: Option<Code>,

    /// Fingerprint of the host, which it prints when it starts, for a host
    /// that this machine was not paired with, or at another address. The
    /// connection is refused if the host proves any other identity.
    #[arg(long)]
    fingerprint: Option<Fingerprint>,

    /// List the hosts that this machine was paired with, and stop.
    #[arg(long, exclusive = true)]
    paired: bool,

    /// Forget the host at this address, and stop. The host still knows this
    /// machine until it is told to forget it too.
    #[arg(long, value_name = "ADDRESS", exclusive = true)]
    forget: Option<String>,
}

impl HostOptions {
    /// Does what the user wants with `known`, if it is that and not a stream
    /// that they want. Says whether it was.
    pub(crate) fn manage(&self, known: &KnownHosts) -> anyhow::Result<bool> {
        if self.paired {
            console::say(list(&known.all()?));
        } else if let Some(address) = &self.forget {
            let host = known.forget(address)?;
            console::say(format_args!("forgotten: {}", described(&host)));
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// Whether the host is to be paired with first.
    pub(crate) const fn is_to_pair(&self) -> bool {
        self.pair.is_some()
    }

    /// The identity that the host has to prove which the user calls `name`,
    /// if one is known there. It is paired with first if the user has a code for
    /// it: at its address, or through `server` if `name` is one that it shows
    /// for that.
    pub(crate) fn expected_of(
        &self,
        name: &str,
        server: Option<&ServerAddress>,
        own: &Identity,
        known: &KnownHosts,
    ) -> anyhow::Result<Option<Fingerprint>> {
        if let Some(fingerprint) = self.fingerprint {
            return Ok(Some(fingerprint));
        }
        let Some(code) = &self.pair else {
            return Ok(known.at(name)?.map(|host| host.fingerprint));
        };
        let paired = if let Ok(short) = name.parse::<ShortName>() {
            let server = server.ok_or(NoServer(short))?;
            let speak = |found| pipe::connect(found, own);
            cast_session::pair_through(server, short, code, own, known, speak)
                .map(|host| host.fingerprint)
        } else {
            let addresses = found_at(name).with_context(|| no_address(name))?;
            cast_session::pair_with(name, code, own, known, || {
                quic::meet(addresses, own, ClientPipeline::RECEIVE_LIMITS)
            })
        };
        let host = paired.with_context(|| format!("no pairing with `{name}`"))?;
        Ok(Some(host))
    }

    /// The server through which the host is found that the user calls `name`,
    /// as that host said when it was paired. One that is named by its
    /// fingerprint, or is yet to be paired, has said nothing.
    pub(crate) fn server_of(
        &self,
        name: &str,
        known: &KnownHosts,
    ) -> anyhow::Result<Option<ServerAddress>> {
        if self.fingerprint.is_some() || self.pair.is_some() {
            return Ok(None);
        }
        let server = known.at(name)?.and_then(|host| host.server);
        let server = server.map(|server| server.parse());
        Ok(server.transpose()?)
    }
}

/// What the user is told whose `name` for a host leads nowhere.
pub(crate) fn no_address(name: &str) -> String {
    format!("`{name}` is not a valid host address")
}

/// The user wants to pair with a host by the name that it shows, and names no
/// server that would know it.
#[derive(Debug, thiserror::Error)]
#[error(
    "a host is found by a number like {0} through the server that gave it that; name the server \
     with `--signal`, as the host does"
)]
struct NoServer(ShortName);

/// The user wants to see a host by this name that this machine was not
/// paired with.
#[derive(Debug, thiserror::Error)]
#[error(
    "this machine is not paired with `{0}`; start the host with `--pair`, and then this client \
     with `--pair` and the code that the host shows"
)]
pub(crate) struct NotPaired(pub(crate) String);

fn list(known: &[KnownHost]) -> String {
    if known.is_empty() {
        return "this machine is paired with no host".to_owned();
    }
    let lines = known.iter().map(described);
    lines.fold("paired with these hosts:".to_owned(), |list, host| {
        format!("{list}\n  {host}")
    })
}

fn described(host: &KnownHost) -> String {
    let KnownHost {
        address,
        fingerprint,
        name,
        server,
    } = host;
    let name = name.as_ref().map(|name| format!("  {name}"));
    let server = server.as_ref().map(|at| format!("  through {at}"));
    let [name, server] = [name, server].map(Option::unwrap_or_default);
    format!("{fingerprint}  {address}{name}{server}")
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::Cli;

    const HOST: &str = "192.0.2.1:47800";
    const SERVER: &str =
        "find.example:443/5d0c1f7a9be24c638f1072ab4cd935e60f8b7a214ce35d9618a2f07be46c93d1";

    fn parsed(arguments: &[&str]) -> Result<HostOptions, clap::Error> {
        Cli::try_parse_from([&["cast-client"], arguments].concat()).map(|cli| cli.which)
    }

    fn fingerprint(digit: u8) -> Fingerprint {
        Fingerprint::from([digit; 32])
    }

    #[test]
    fn an_address_is_needed_unless_there_is_nothing_to_connect_to() {
        assert!(parsed(&[]).is_err());
        assert!(parsed(&["--pair", "1234-5678"]).is_err());
        assert!(parsed(&[HOST]).is_ok());
        assert!(parsed(&["--paired"]).is_ok());
        assert!(parsed(&["--forget", HOST]).is_ok());
    }

    #[test]
    fn a_code_is_taken_as_the_host_shows_it_and_is_no_match_for_a_fingerprint() {
        assert!(
            parsed(&["--pair", "1234-5678", HOST])
                .unwrap()
                .pair
                .is_some()
        );
        assert!(parsed(&["--pair", "1234", HOST]).is_err());
        let named = fingerprint(1).to_string();
        assert!(parsed(&["--pair", "1234-5678", "--fingerprint", &named, HOST]).is_err());
    }

    #[test]
    fn a_host_is_the_one_the_user_names_or_the_one_paired_at_its_address_or_none() {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownHosts::in_directory(directory.path());
        let own = Identity::generate().unwrap();
        let expected = |arguments: &[&str]| {
            let options = parsed(arguments).unwrap();
            options.expected_of(HOST, None, &own, &known).unwrap()
        };

        assert_eq!(expected(&[HOST]), None);
        known.remember(HOST, fingerprint(1), None).unwrap();
        assert_eq!(expected(&[HOST]), Some(fingerprint(1)));
        let other = fingerprint(2).to_string();
        let by_hand = expected(&["--fingerprint", &other, HOST]);
        assert_eq!(by_hand, Some(fingerprint(2)));
    }

    #[test]
    fn who_types_the_number_of_a_host_and_no_server_is_told_that_it_takes_one() {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownHosts::in_directory(directory.path());
        let own = Identity::generate().unwrap();
        let number = "012-345-678";
        let options = parsed(&["--pair", "1234-5678", number]).unwrap();

        let paired = options.expected_of(number, None, &own, &known);

        assert!(paired.unwrap_err().is::<NoServer>());
    }

    #[test]
    fn a_host_is_looked_for_through_the_server_that_it_named_and_no_other_host_is() {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownHosts::in_directory(directory.path());
        let other = "192.0.2.2:47800";
        let server = Some(SERVER.to_owned());
        known.remember(HOST, fingerprint(1), server).unwrap();
        known.remember(other, fingerprint(2), None).unwrap();
        let server_of = |arguments: &[&str], name| {
            let options = parsed(arguments).unwrap();
            let server = options.server_of(name, &known).unwrap();
            server.map(|server| server.to_string())
        };

        assert_eq!(server_of(&[HOST], HOST).as_deref(), Some(SERVER));
        assert_eq!(server_of(&[other], other), None);
        // Who is named otherwise may be another one.
        let named = fingerprint(1).to_string();
        assert_eq!(server_of(&["--fingerprint", &named, HOST], HOST), None);
        assert_eq!(server_of(&["--pair", "1234-5678", HOST], HOST), None);
    }

    #[test]
    fn a_program_that_lists_or_forgets_does_not_go_on_to_be_a_client() {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownHosts::in_directory(directory.path());
        known.remember(HOST, fingerprint(1), None).unwrap();

        assert!(parsed(&["--paired"]).unwrap().manage(&known).unwrap());
        assert!(!parsed(&[HOST]).unwrap().manage(&known).unwrap());
        let forget = parsed(&["--forget", HOST]).unwrap();
        assert!(forget.manage(&known).unwrap());
        assert_eq!(known.at(HOST).unwrap(), None);
        // It is gone, and the user is told so.
        assert!(forget.manage(&known).is_err());
    }

    #[test]
    fn a_list_says_where_each_host_is_what_it_proves_and_what_it_is_called() {
        let host = KnownHost {
            address: HOST.to_owned(),
            fingerprint: fingerprint(1),
            name: Some("the desk".to_owned()),
            server: Some(SERVER.to_owned()),
        };

        let list = list(&[host]);

        for said in [HOST, &"01".repeat(32), "the desk", SERVER] {
            assert!(list.contains(said), "{list}");
        }
    }
}

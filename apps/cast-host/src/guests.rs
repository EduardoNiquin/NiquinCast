//! The part of the command line about who comes in to this host.

use std::net::SocketAddr;

use anyhow::Context;
use cast_core::console;
use cast_identity::{Code, Fingerprint, Guests, KnownClient, KnownClients, Rights};
use cast_rendezvous::ShortName;
use clap::Args;
use clap::builder::{PossibleValuesParser, TypedValueParser};

/// Who comes in to this host.
#[derive(Debug, Args)]
pub(crate) struct GuestOptions {
    /// Let one more client in, for good: shows a code to give to
    /// `cast-client --pair` on the other machine within five minutes. The
    /// client may watch this machine, or, with `control`, also move its
    /// pointer, type and, on Linux, play with gamepads.
    #[arg(
        long,
        value_name = "watch|control",
        num_args = 0..=1,
        default_missing_value = WATCH,
        value_parser = PossibleValuesParser::new([WATCH, CONTROL]).map(|may| rights(&may)),
    )]
    pub(crate) pair: Option<Rights>,

    /// What to call the client that is let in, in the list of `--paired`
    /// and for `--forget`.
    #[arg(long, requires = "pair")]
    name: Option<String>,

    /// List the clients that are let in, and stop.
    #[arg(long, exclusive = true)]
    paired: bool,

    /// Forget a client, by its name or by eight or more of the first digits
    /// of its fingerprint, and stop. It is not let in any more, and a host
    /// that streams to it ends that. One that was started with
    /// `--allow-control` for this client goes on letting it in until it
    /// stops.
    #[arg(long, value_name = "CLIENT", exclusive = true)]
    forget: Option<String>,

    /// Let the client with this fingerprint in while this host runs, to
    /// watch and control this machine, without pairing. That counts for as
    /// long as this host runs, also for a client that is paired to watch
    /// alone, or forgotten meanwhile. A client prints its fingerprint when
    /// it starts. Can be given more than once.
    #[arg(long, value_name = "FINGERPRINT", conflicts_with = "test_pattern")]
    pub(crate) allow_control: Vec<Fingerprint>,
}

const WATCH: &str = "watch";
const CONTROL: &str = "control";

/// What a client may do that is paired to do `what`.
fn rights(what: &str) -> Rights {
    if what == CONTROL {
        Rights::Control
    } else {
        Rights::Watch
    }
}

impl GuestOptions {
    /// Does what the user wants with `known`, if it is that and not a host
    /// that they want. Says whether it was.
    pub(crate) fn manage(&self, known: &KnownClients) -> anyhow::Result<bool> {
        if self.paired {
            console::say(list(&known.all()?));
        } else if let Some(whom) = &self.forget {
            let client = known.forget(whom)?;
            console::say(forgotten(&client));
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// Shows the user the code for the client that they want to let in to
    /// this host, which listens on `address`, if they want one. If a server
    /// finds the host, `named` waits for the name that it gives it.
    pub(crate) fn invite(
        &self,
        guests: &Guests,
        address: SocketAddr,
        named: impl FnOnce() -> Option<ShortName>,
    ) -> anyhow::Result<()> {
        let Some(may) = self.pair else {
            return Ok(());
        };
        let lasting = Guests::CODE_LIFETIME;
        let code = guests
            .invite(may, self.name.clone(), lasting)
            .context("no code could be made up to pair with")?;
        let address = reached_at(address);
        let minutes = lasting.as_secs() / 60;
        console::say(format_args!(
            "the code is {code}. On the machine that is to {may}, within {minutes} minutes: \
             cast-client --pair {code} {address}"
        ));
        if let Some(server) = guests.server() {
            console::say(from_elsewhere(&code, server, named()));
        }
        Ok(())
    }
}

/// How a client on another network is told to pair over `code` with a host that
/// is found through `server`, and has this `name` there if it has one.
fn from_elsewhere(code: &Code, server: &str, name: Option<ShortName>) -> String {
    match name {
        Some(name) => format!(
            "on another network, instead: cast-client --pair {code} --signal {server} {name}"
        ),
        None => "the server does not answer yet, so nobody on another network can use this code: \
                 start again once it does"
            .to_owned(),
    }
}

/// How a client is told to reach a host that listens on `address`.
fn reached_at(address: SocketAddr) -> String {
    if address.ip().is_unspecified() {
        format!("<address of this machine>:{}", address.port())
    } else {
        address.to_string()
    }
}

fn list(known: &[KnownClient]) -> String {
    if known.is_empty() {
        return "no client is paired with this host".to_owned();
    }
    let lines = known.iter().map(described);
    lines.fold("paired with this host:".to_owned(), |list, client| {
        format!("{list}\n  {client}")
    })
}

/// What the user is told who had `client` forgotten. A host that was told to
/// let it in on its command line is another program, so this one cannot know.
fn forgotten(client: &KnownClient) -> String {
    format!(
        "forgotten: {}\nif a host runs that was started with `--allow-control {}`, it lets this \
         client in, to control, until that host stops",
        described(client),
        client.fingerprint
    )
}

fn described(client: &KnownClient) -> String {
    let KnownClient {
        fingerprint,
        may,
        name,
    } = client;
    let name = name.as_deref().unwrap_or("(no name)");
    format!("{fingerprint}  {name}, may {may}")
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::Cli;

    fn parsed(arguments: &[&str]) -> Result<GuestOptions, clap::Error> {
        Cli::try_parse_from([&["cast-host"], arguments].concat()).map(|cli| cli.guests)
    }

    #[test]
    fn a_client_is_paired_to_watch_unless_it_is_to_control() {
        assert_eq!(parsed(&[]).unwrap().pair, None);
        assert_eq!(parsed(&["--pair"]).unwrap().pair, Some(Rights::Watch));
        for (word, may) in [("watch", Rights::Watch), ("control", Rights::Control)] {
            assert_eq!(parsed(&["--pair", word]).unwrap().pair, Some(may));
        }
        assert!(parsed(&["--pair", "everything"]).is_err());
        assert!(parsed(&["--name", "laptop"]).is_err());
    }

    #[test]
    fn a_list_names_each_client_so_that_it_can_be_forgotten() {
        let client = |digit: u8, name: Option<&str>| KnownClient {
            fingerprint: Fingerprint::from([digit; 32]),
            may: Rights::Watch,
            name: name.map(str::to_owned),
        };

        let list = list(&[client(1, Some("laptop")), client(2, None)]);

        for said in ["laptop", &"01".repeat(32), &"02".repeat(32)] {
            assert!(list.contains(said), "{list}");
        }
    }

    #[test]
    fn whoever_has_a_client_forgotten_hears_who_may_still_let_it_in() {
        let fingerprint = Fingerprint::from([1; 32]);
        let told = forgotten(&KnownClient {
            fingerprint,
            may: Rights::Watch,
            name: Some("laptop".to_owned()),
        });

        assert!(told.starts_with("forgotten: "), "{told}");
        assert!(told.contains("laptop"), "{told}");
        let named = format!("--allow-control {fingerprint}");
        assert!(told.contains(&named), "{told}");
    }

    #[test]
    fn a_program_that_lists_or_forgets_does_not_go_on_to_be_a_host() {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownClients::in_directory(directory.path());

        assert!(parsed(&["--paired"]).unwrap().manage(&known).unwrap());
        let forget = parsed(&["--forget", "laptop"]).unwrap();
        // There is no such client.
        assert!(forget.manage(&known).is_err());
        assert!(!parsed(&["--pair"]).unwrap().manage(&known).unwrap());
    }

    #[test]
    fn who_is_on_another_network_is_told_the_server_and_the_name_and_no_address() {
        let code: Code = "1234-5678".parse().unwrap();
        let name = "012345678".parse().unwrap();

        let told = from_elsewhere(&code, "find.example:443/ab", Some(name));

        let command = "cast-client --pair 1234-5678 --signal find.example:443/ab 012-345-678";
        assert!(told.contains(command), "{told}");
        assert!(!from_elsewhere(&code, "find.example:443/ab", None).contains("--signal"));
    }

    #[test]
    fn an_address_that_is_every_one_of_the_machine_is_not_what_a_client_is_told() {
        let told = |address: &str| reached_at(address.parse().unwrap());

        assert_eq!(told("192.0.2.1:47800"), "192.0.2.1:47800");
        for every in ["0.0.0.0:5000", "[::]:5000"] {
            assert_eq!(told(every), "<address of this machine>:5000");
        }
    }
}

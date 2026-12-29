//! NiquinCast signal: a small server through which a host and a client find
//! each other that share no address.
//!
//! A person runs it on a machine of theirs that both can reach. It is trusted
//! with nothing: the two prove to each other who they are, and it carries a
//! few words between them that it cannot read. If that person wants it to, it
//! passes on whole streams, which it cannot read either, where the two find no
//! way of their own. How to set it up is in `packaging/signal/README.md`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;

use anyhow::Context;
use cast_core::{app, console, paths};
use cast_identity::{Fingerprint, Identity};
use cast_rendezvous::{Relaying, Server};
use clap::{Args, Parser};

/// Name of the file with the traffic of the month.
const LEDGER: &str = "relay-traffic";

/// Has NiquinCast hosts and clients find each other over the internet.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Address and port to listen on: a TCP one, and with `--relay` the UDP
    /// one of the same number too. Networks that let little out let
    /// out port 443, so another one keeps some clients away.
    #[arg(long, default_value = "0.0.0.0:443")]
    listen: SocketAddr,

    /// Let the host with this fingerprint be found, which it prints when it
    /// starts, and no other that is not named so. Can be given more than
    /// once. By default any host is, by whoever is paired with it.
    #[arg(long, value_name = "FINGERPRINT")]
    host: Vec<Fingerprint>,

    #[command(flatten)]
    relay: RelayOptions,
}

/// Which streams the server passes on, and at what cost.
#[derive(Debug, Args)]
struct RelayOptions {
    /// Pass on the streams between the named hosts and their clients until
    /// they find a way of their own, and for as long as they find none. Each
    /// stream keeps to this many Mbit/s. All that it passes on is traffic of
    /// this machine. By default it passes on none.
    #[arg(long, value_name = "MBIT", requires = "host",
          value_parser = clap::value_parser!(u32).range(1..=1_000))]
    relay: Option<u32>,

    /// How many streams it passes on at once.
    #[arg(long, value_name = "N", default_value_t = 4, requires = "relay")]
    relay_streams: usize,

    /// The most GB that may leave this machine for streams in a month of the
    /// calendar. After that it passes on none until the next one. By default
    /// there is no limit.
    #[arg(long, value_name = "GB", requires = "relay")]
    relay_month: Option<u64>,
}

impl RelayOptions {
    /// How the server passes streams on, if it does. What it counts it keeps
    /// in `ledger`.
    fn relaying(&self, ledger: PathBuf) -> Option<Relaying> {
        Some(Relaying {
            kilobits: self.relay?.saturating_mul(1_000),
            streams: self.relay_streams,
            month: self.relay_month.map(|gb| gb.saturating_mul(1_000_000_000)),
            ledger,
        })
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::run(env!("CARGO_PKG_NAME"), || run(cli))
}

/// Serves until the process is asked to stop.
fn run(cli: Cli) -> anyhow::Result<()> {
    let identity = Identity::load_or_generate(&paths::identity_dir()?)
        .context("could not load the identity of this server")?;
    let (stop, stopped) = mpsc::channel();
    app::on_interrupt(move || {
        let _ = stop.send(());
    })?;

    let named = cli.host.len();
    let relaying = cli.relay.relaying(paths::data_dir()?.join(LEDGER));
    let relays = relaying.is_some();
    let server = Server::start(cli.listen, &identity, cli.host, relaying)?;
    let address = server.local_address();
    if named == 0 {
        tracing::info!(%address, "any host can be found through this server");
    } else {
        tracing::info!(%address, named, "the hosts that are named can be found through this server");
    }
    if relays {
        tracing::info!(
            megabits = cli.relay.relay,
            streams = cli.relay.relay_streams,
            gigabytes_a_month = cli.relay.relay_month,
            "it passes on their streams where they find no way of their own"
        );
    }
    console::say(format_args!(
        "start `cast-host` and `cast-client` with: --signal <name or address of this \
         machine>:{}/{}",
        address.port(),
        identity.fingerprint()
    ));

    // An error would say that nobody can ask any more, which is no less a
    // reason to stop.
    let _ = stopped.recv();
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn it_listens_where_most_networks_let_their_users_go() {
        let cli = Cli::try_parse_from(["cast-signal"]).unwrap();

        assert_eq!(cli.listen.port(), 443);
        assert!(cli.listen.ip().is_unspecified() && cli.host.is_empty());
    }

    #[test]
    fn it_passes_streams_on_for_named_hosts_alone_and_only_if_it_is_told_to() {
        let host = "ab".repeat(32);
        let relaying = |options: &[&str]| {
            let named = ["cast-signal", "--host", &host];
            let cli = Cli::try_parse_from(named.iter().chain(options)).unwrap();
            cli.relay.relaying(PathBuf::new())
        };

        assert!(relaying(&[]).is_none());
        let by_default = relaying(&["--relay", "20"]).unwrap();
        assert_eq!((by_default.kilobits, by_default.streams), (20_000, 4));
        assert_eq!(by_default.month, None);
        let limited = [
            "--relay",
            "8",
            "--relay-streams",
            "1",
            "--relay-month",
            "500",
        ];
        let limited = relaying(&limited).unwrap();
        assert_eq!((limited.kilobits, limited.streams), (8_000, 1));
        assert_eq!(limited.month, Some(500_000_000_000));

        for wrong in [
            &["cast-signal", "--relay", "20"][..],
            &["cast-signal", "--host", &host, "--relay", "0"],
            &["cast-signal", "--host", &host, "--relay-month", "5"],
        ] {
            assert!(Cli::try_parse_from(wrong).is_err(), "{wrong:?}");
        }
    }
}

//! NiquinCast signal: a small server through which a host and a client find
//! each other that share no address.
//!
//! A person runs it on a machine of theirs that both can reach. It is trusted
//! with nothing: the two prove to each other who they are, and it carries a
//! few words between them that it cannot read. How to set it up is in
//! `packaging/signal/README.md`.

use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::mpsc;

use anyhow::Context;
use cast_core::{app, console, paths};
use cast_identity::{Fingerprint, Identity};
use cast_rendezvous::Server;
use clap::Parser;

/// Has NiquinCast hosts and clients find each other over the internet.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Address and TCP port to listen on. Networks that let little out let
    /// out port 443, so another one keeps some clients away.
    #[arg(long, default_value = "0.0.0.0:443")]
    listen: SocketAddr,

    /// Let the host with this fingerprint be found, which it prints when it
    /// starts, and no other that is not named so. Can be given more than
    /// once. By default any host is, by whoever is paired with it.
    #[arg(long, value_name = "FINGERPRINT")]
    host: Vec<Fingerprint>,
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
    let server = Server::start(cli.listen, &identity, cli.host)?;
    let address = server.local_address();
    if named == 0 {
        tracing::info!(%address, "any host can be found through this server");
    } else {
        tracing::info!(%address, named, "the hosts that are named can be found through this server");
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
}

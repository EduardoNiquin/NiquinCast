//! NiquinCast client: receives, decodes and presents a host's stream.
//!
//! The stream is shown in a window, which belongs to the first thread of
//! the program: that is where the pipeline runs.

use std::fmt::Display;
use std::net::{SocketAddr, ToSocketAddrs};
use std::process::ExitCode;

use anyhow::{Context, bail};
use cast_codec::backend::raw::RawDecoder;
use cast_core::app;
use cast_render::Renderer;
use cast_render::backend::null::NullRenderer;
use cast_render::backend::sdl3::Sdl3Renderer;
use cast_session::{ClientPipeline, StopSignal};
use cast_transport::backend::quic::{self, Fingerprint};
use clap::Parser;

/// What the title bar of the window says.
const WINDOW_TITLE: &str = "NiquinCast";

/// Connects to a NiquinCast host and displays its stream.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Address of the host, as `ip:port` or `name:port`.
    host: String,

    /// Fingerprint of the host, which it prints when it starts. The
    /// connection is refused if the host proves any other identity.
    #[arg(long)]
    fingerprint: Fingerprint,

    /// Receive and count the frames without showing them, as a machine
    /// without a display needs.
    #[arg(long)]
    no_window: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::run(env!("CARGO_PKG_NAME"), || watch(&cli))
}

/// Presents the host's stream until the host ends it, the window is closed
/// or the process is asked to stop.
fn watch(cli: &Cli) -> anyhow::Result<()> {
    let addresses = cli
        .host
        .to_socket_addrs()
        .with_context(|| format!("`{}` is not a valid host address", cli.host))?;
    let connection = first_reachable(addresses, |address| {
        tracing::info!(%address, "connecting to the host");
        quic::connect(address, cli.fingerprint, ClientPipeline::RECEIVE_LIMITS)
    })
    .with_context(|| format!("could not reach `{}`", cli.host))?;

    // Only now is there something to end in an orderly way: until here, a
    // request to stop ends the process at once.
    let stop = StopSignal::new();
    app::on_interrupt({
        let stop = stop.clone();
        move || stop.request()
    })?;
    // Opened last, so that a host that cannot be reached shows no window.
    let renderer: Box<dyn Renderer> = if cli.no_window {
        Box::new(NullRenderer)
    } else {
        let window = Sdl3Renderer::open(WINDOW_TITLE)
            .context("could not open a window; `--no-window` runs without one")?;
        Box::new(window)
    };
    ClientPipeline::new(connection, Box::new(RawDecoder), renderer).run(&stop)?;
    Ok(())
}

/// Tries each of `addresses` in turn and returns the first connection made.
///
/// A name often resolves to several addresses, and the host may be listening
/// on only one of them.
fn first_reachable<T, E: Display>(
    addresses: impl IntoIterator<Item = SocketAddr>,
    mut connect: impl FnMut(SocketAddr) -> Result<T, E>,
) -> anyhow::Result<T> {
    let mut failures = Vec::new();
    for address in addresses {
        match connect(address) {
            Ok(connection) => return Ok(connection),
            Err(error) => failures.push(format!("{address}: {error}")),
        }
    }

    if failures.is_empty() {
        bail!("the name does not resolve to any address");
    }
    bail!("{}", failures.join("; "))
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    const FIRST: SocketAddr =
        SocketAddr::new(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 1);
    const SECOND: SocketAddr =
        SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 1);

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn the_first_address_that_answers_is_used() {
        let mut tried = Vec::new();

        let reached = first_reachable([FIRST, SECOND], |address| {
            tried.push(address);
            Ok::<_, String>(address)
        });

        assert_eq!(reached.unwrap(), FIRST);
        assert_eq!(tried, [FIRST]);
    }

    #[test]
    fn an_address_that_does_not_answer_is_skipped() {
        let reached = first_reachable([FIRST, SECOND], |address| {
            if address == FIRST {
                Err("nobody home")
            } else {
                Ok(address)
            }
        });

        assert_eq!(reached.unwrap(), SECOND);
    }

    #[test]
    fn every_failure_is_reported_when_no_address_answers() {
        let reached = first_reachable([FIRST, SECOND], |_| Err::<(), _>("nobody home"));

        assert_eq!(
            reached.unwrap_err().to_string(),
            format!("{FIRST}: nobody home; {SECOND}: nobody home")
        );
    }

    #[test]
    fn a_name_without_addresses_is_reported() {
        let reached = first_reachable([], |_| Ok::<(), String>(()));

        assert!(reached.is_err());
    }
}

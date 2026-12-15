//! NiquinCast client: receives, decodes and presents a host's stream.
//!
//! For now the frames are decoded and counted but not shown.

use std::net::ToSocketAddrs;
use std::process::ExitCode;

use anyhow::Context;
use cast_codec::backend::raw::RawDecoder;
use cast_core::app;
use cast_render::backend::null::NullRenderer;
use cast_session::ClientPipeline;
use cast_transport::backend::quic::{self, Fingerprint};
use clap::Parser;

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
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::run(env!("CARGO_PKG_NAME"), || watch(&cli))
}

/// Presents the host's stream until the host ends it.
fn watch(cli: &Cli) -> anyhow::Result<()> {
    let address = cli
        .host
        .to_socket_addrs()
        .with_context(|| format!("`{}` is not a valid host address", cli.host))?
        .next()
        .with_context(|| format!("`{}` does not resolve to any address", cli.host))?;

    tracing::info!(%address, "connecting to the host");
    let connection = quic::connect(address, cli.fingerprint)?;
    ClientPipeline::new(connection, Box::new(RawDecoder), Box::new(NullRenderer)).run()?;
    Ok(())
}

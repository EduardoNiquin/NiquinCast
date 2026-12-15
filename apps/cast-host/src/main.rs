//! NiquinCast host: captures, encodes and streams this machine's display.

use cast_core::logging::{self, LogConfig};
use clap::Parser;

/// Streams this machine's display to NiquinCast clients.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    let _log_guard = logging::init(&LogConfig::for_app(env!("CARGO_PKG_NAME"))?)?;

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        "host started"
    );
    tracing::warn!("the streaming pipeline is not implemented yet");

    Ok(())
}

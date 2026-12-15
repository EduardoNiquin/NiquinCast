//! NiquinCast host: captures, encodes and streams this machine's display.
//!
//! For now the stream is a synthetic test pattern, sent uncompressed.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::process::ExitCode;

use anyhow::Context;
use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_codec::backend::raw::RawEncoder;
use cast_core::{app, paths};
use cast_frame::Size;
use cast_session::HostPipeline;
use cast_transport::backend::quic::{Identity, QuicListener};
use clap::Parser;

/// Directory, inside the application's data directory, that holds the
/// identity this host proves to its clients.
const IDENTITY_DIRECTORY: &str = "identity";

/// Streams this machine's display to NiquinCast clients.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Address and UDP port to listen on. The default accepts clients from
    /// this machine only; use `0.0.0.0:47800` to accept them from the network.
    #[arg(long, default_value = "127.0.0.1:47800")]
    listen: SocketAddr,

    /// Width of the test pattern, in pixels.
    #[arg(long, default_value_t = 160)]
    width: u32,

    /// Height of the test pattern, in pixels.
    #[arg(long, default_value_t = 90)]
    height: u32,

    /// Frames sent per second.
    #[arg(long, default_value = "60")]
    fps: NonZeroU32,

    /// End each stream after this many frames. By default a stream lasts
    /// until the client leaves.
    #[arg(long)]
    frames: Option<u64>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::run(env!("CARGO_PKG_NAME"), || serve(&cli))
}

/// Serves clients one after another until the process is stopped.
fn serve(cli: &Cli) -> anyhow::Result<()> {
    let source = SyntheticConfig {
        size: Size::new(cli.width, cli.height),
        frame_rate: cli.fps,
        frame_limit: cli.frames,
    };
    // Checked before listening: a host that cannot stream must say so when it
    // starts, not when its first client arrives.
    SyntheticCapturer::new(source).context("the test pattern cannot be generated")?;

    let identity_directory = paths::data_dir()?.join(IDENTITY_DIRECTORY);
    let identity = Identity::load_or_generate(&identity_directory)
        .context("could not load the identity of this host")?;
    let mut listener = QuicListener::bind(cli.listen, &identity)
        .with_context(|| format!("could not listen on {}", cli.listen))?;
    tracing::info!(
        address = %listener.local_address(),
        fingerprint = %identity.fingerprint(),
        "waiting for a client"
    );

    loop {
        let connection = listener.accept()?;
        let capturer = SyntheticCapturer::new(source)?;
        let pipeline = HostPipeline::new(Box::new(capturer), Box::new(RawEncoder), connection);

        // A stream that fails must not take the host down with it.
        if let Err(error) = pipeline.run() {
            tracing::warn!(error = app::chain(&error), "the stream ended with an error");
        }
        tracing::info!("waiting for a client");
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }
}

//! NiquinCast host: captures, encodes and streams this machine's display.
//!
//! The stream is sent uncompressed for now.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context;
use cast_capture::Capturer;
use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_codec::backend::raw::RawEncoder;
use cast_core::{app, paths};
use cast_frame::Size;
use cast_session::{HostPipeline, StopSignal};
use cast_transport::backend::quic::{Identity, QuicListener};
use clap::Parser;

/// Directory, inside the application's data directory, that holds the
/// identity this host proves to its clients.
const IDENTITY_DIRECTORY: &str = "identity";

/// File, inside the application's data directory, in which the screen is
/// remembered that the user of this machine agreed to share.
const SCREEN_MEMORY: &str = "shared-screen";

/// How long the host waits for a client before it looks again at whether it
/// was asked to stop.
const STOP_CHECK_INTERVAL: Duration = Duration::from_millis(100);

/// Streams this machine's display to NiquinCast clients.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Address and UDP port to listen on. The default accepts clients from
    /// this machine only; use `0.0.0.0:47800` to accept them from the network.
    #[arg(long, default_value = "127.0.0.1:47800")]
    listen: SocketAddr,

    /// Stream a moving test pattern instead of the screen.
    #[arg(long)]
    test_pattern: bool,

    /// Width of the test pattern, in pixels.
    #[arg(long, default_value_t = 160)]
    width: u32,

    /// Height of the test pattern, in pixels.
    #[arg(long, default_value_t = 90)]
    height: u32,

    /// Frames of the test pattern sent per second.
    #[arg(long, default_value = "60")]
    fps: NonZeroU32,

    /// End each stream of the test pattern after this many frames. By
    /// default a stream lasts until the client leaves.
    #[arg(long)]
    frames: Option<u64>,
}

/// What a host streams.
#[derive(Debug)]
enum Source {
    /// The screen of this machine. What its user agreed to share is
    /// remembered in the file.
    Screen(PathBuf),
    TestPattern(SyntheticConfig),
}

impl Source {
    fn chosen_by(cli: &Cli) -> anyhow::Result<Self> {
        if cli.test_pattern {
            return Ok(Self::TestPattern(SyntheticConfig {
                size: Size::new(cli.width, cli.height),
                frame_rate: cli.fps,
                frame_limit: cli.frames,
            }));
        }
        Ok(Self::Screen(paths::data_dir()?.join(SCREEN_MEMORY)))
    }

    /// Opens the source for one stream.
    fn open(&self) -> anyhow::Result<Box<dyn Capturer>> {
        match self {
            Self::Screen(memory) => cast_capture::backend::screen(memory).context(
                "the screen cannot be captured; `--test-pattern` streams a test pattern instead",
            ),
            Self::TestPattern(config) => {
                let capturer = SyntheticCapturer::new(*config)
                    .context("the test pattern cannot be generated")?;
                Ok(Box::new(capturer))
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::run(env!("CARGO_PKG_NAME"), || serve(&cli))
}

/// Serves clients one after another until the process is asked to stop.
fn serve(cli: &Cli) -> anyhow::Result<()> {
    let source = Source::chosen_by(cli)?;
    // Opened once before listening: a host that cannot stream must say so
    // when it starts, not when its first client arrives. It is also when
    // the user of this machine is asked for the screen, while they are
    // there to answer.
    drop(source.open()?);

    let identity_directory = paths::data_dir()?.join(IDENTITY_DIRECTORY);
    let identity = Identity::load_or_generate(&identity_directory)
        .context("could not load the identity of this host")?;
    let mut listener = QuicListener::bind(cli.listen, &identity, HostPipeline::RECEIVE_LIMITS)
        .with_context(|| format!("could not listen on {}", cli.listen))?;

    let stop = StopSignal::new();
    app::on_interrupt({
        let stop = stop.clone();
        move || stop.request()
    })?;
    tracing::info!(
        address = %listener.local_address(),
        fingerprint = %identity.fingerprint(),
        "waiting for a client"
    );

    while !stop.is_requested() {
        let Some(connection) = listener.accept(STOP_CHECK_INTERVAL) else {
            continue;
        };

        // A stream that fails must not take the host down with it.
        let outcome = source.open().and_then(|capturer| {
            let pipeline = HostPipeline::new(capturer, Box::new(RawEncoder), connection);
            Ok(pipeline.run(&stop)?)
        });
        if let Err(error) = outcome {
            tracing::warn!(
                error = app::chain(error.as_ref()),
                "the stream ended with an error"
            );
        }
        if !stop.is_requested() {
            tracing::info!("waiting for a client");
        }
    }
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
}

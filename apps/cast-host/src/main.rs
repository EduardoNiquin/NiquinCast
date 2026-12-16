//! NiquinCast host: captures, encodes and streams this machine's display.
//!
//! The stream is sent uncompressed for now.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context;
use cast_capture::Capturer;
use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_codec::backend::raw::RawEncoder;
use cast_core::{app, paths};
use cast_frame::Size;
use cast_session::{HostPipeline, SessionError, StopSignal};
use cast_transport::backend::quic::{Identity, QuicListener};
use clap::Parser;

/// Directory, inside the application's data directory, that holds the
/// identity this host proves to its clients.
const IDENTITY_DIRECTORY: &str = "identity";

/// File, inside the application's data directory, in which the screen is
/// remembered that the user of this machine agreed to share.
const SCREEN_MEMORY: &str = "shared-screen";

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
    #[arg(long, default_value_t = 160, requires = "test_pattern")]
    width: u32,

    /// Height of the test pattern, in pixels.
    #[arg(long, default_value_t = 90, requires = "test_pattern")]
    height: u32,

    /// Frames of the test pattern sent per second.
    #[arg(long, default_value = "60", requires = "test_pattern")]
    fps: NonZeroU32,

    /// End each stream of the test pattern after this many frames. By
    /// default a stream lasts until the client leaves.
    #[arg(long, requires = "test_pattern")]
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

/// How a stream that failed is reported.
struct Ended {
    described: String,
    /// Whether it was the client that made it fail, by what it did or did
    /// not say.
    by_the_client: bool,
}

impl Ended {
    fn with(error: &anyhow::Error) -> Self {
        let by_the_client = error
            .downcast_ref::<SessionError>()
            .is_some_and(SessionError::is_the_peers_doing);
        Self {
            described: app::chain(error.as_ref()),
            by_the_client,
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
    if matches!(source, Source::Screen(_)) && !cli.listen.ip().is_loopback() {
        tracing::warn!(
            address = %listener.local_address(),
            "clients are not asked who they are: anyone who reaches this address can watch the screen"
        );
    }
    tracing::info!(
        address = %listener.local_address(),
        fingerprint = %identity.fingerprint(),
        "waiting for a client"
    );

    while !stop.is_requested() {
        let Some(connection) = listener.accept(StopSignal::CHECK_INTERVAL) else {
            continue;
        };

        // A stream that fails must not take the host down with it.
        let outcome = source.open().and_then(|capturer| {
            let pipeline = HostPipeline::new(capturer, vec![Box::new(RawEncoder)], connection);
            Ok(pipeline.run(&stop)?)
        });
        if let Err(error) = outcome {
            let error = Ended::with(&error);
            // Anybody who reaches the host can make a stream end this way,
            // as often as they like. The log is not theirs to fill.
            if error.by_the_client {
                tracing::debug!(
                    error = error.described,
                    "a client did not follow the protocol"
                );
            } else {
                tracing::warn!(error = error.described, "the stream ended with an error");
            }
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

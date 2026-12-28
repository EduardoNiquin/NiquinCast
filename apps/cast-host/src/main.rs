//! NiquinCast host: captures, encodes and streams this machine's display.
//!
//! A stream is encoded by this machine's hardware when it has an encoder
//! for a codec the client can show, and sent uncompressed otherwise.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context;
use cast_capture::Capturer;
use cast_capture::backend::SCREEN_FRAME_RATE;
use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_codec::Encoder;
use cast_codec::Target;
use cast_codec::backend::Hardware;
use cast_codec::backend::raw::RawEncoder;
use cast_core::{app, paths};
use cast_frame::{GpuDevice, Size};
use cast_input::{Gamepads, Injector};
use cast_session::{HostPipeline, SessionError, StopSignal};
use cast_transport::backend::quic::{Accepted, Direct, Fingerprint, Identity, QuicListener};
use clap::Parser;

/// File, inside the application's data directory, in which the screen is
/// remembered that the user of this machine agreed to share.
const SCREEN_MEMORY: &str = "shared-screen";

/// The same, for the user's leave to use the pointer and the keyboard. The
/// name is from when it was the pointer alone; an answer from then is not
/// taken for one about both.
const CONTROL_MEMORY: &str = "shared-pointer";

/// Streams this machine's display to NiquinCast clients.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Address and UDP port to listen on. The default accepts clients from
    /// this machine only; use `0.0.0.0:47800` to accept them from the network.
    #[arg(long, default_value = "127.0.0.1:47800")]
    listen: SocketAddr,

    /// Help the clients that ask for it to find a shorter way to this
    /// machine than the address they were given, between the public
    /// addresses of both and through their routers. A public STUN server
    /// is asked for the one of this machine.
    #[arg(long)]
    direct: bool,

    /// Let the client with this fingerprint control this machine: its user
    /// moves the pointer, clicks, scrolls, types and plays with gamepads. A
    /// client prints its fingerprint when it starts. Can be given more than once; any other
    /// client only watches.
    #[arg(long, value_name = "FINGERPRINT", conflicts_with = "test_pattern")]
    allow_control: Vec<Fingerprint>,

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

    /// Keep the pictures of the screen on the graphics card on their way
    /// to the encoder, where the desktop lends them there, instead of
    /// passing them through memory. Off until it has been looked at on a
    /// real screen.
    #[arg(long, conflicts_with = "test_pattern")]
    on_card: bool,

    /// The most megabits per second a stream may take when this machine's
    /// hardware encodes it. The host asks for less when the connection
    /// carries less.
    #[arg(long, default_value = "20", value_name = "MBIT", value_parser = megabits)]
    bitrate: NonZeroU32,
}

/// Reads a number of megabits per second, as bits per second.
fn megabits(text: &str) -> Result<NonZeroU32, String> {
    const BITS_IN_ONE: NonZeroU32 = NonZeroU32::new(1_000_000).unwrap();
    let megabits: NonZeroU32 = text.parse().map_err(|_| "not a number above zero")?;
    megabits
        .checked_mul(BITS_IN_ONE)
        .ok_or_else(|| "more than any encoder takes".to_owned())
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

    /// Frames per second the source gives at most.
    fn frame_rate(&self) -> NonZeroU32 {
        match self {
            Self::Screen(_) => SCREEN_FRAME_RATE,
            Self::TestPattern(config) => config.frame_rate,
        }
    }

    /// Opens the source for one stream, with its pictures on `device`
    /// where it can put them there.
    fn open(&self, device: Option<&GpuDevice>) -> anyhow::Result<Box<dyn Capturer>> {
        match self {
            Self::Screen(memory) => cast_capture::backend::screen(memory, device).context(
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

/// Which clients control this machine.
#[derive(Debug)]
struct Controllers {
    allowed: Vec<Fingerprint>,
    /// Where it is remembered that the user of this machine agreed to it.
    memory: PathBuf,
}

impl Controllers {
    fn chosen_by(cli: &Cli) -> anyhow::Result<Self> {
        Ok(Self {
            allowed: cli.allow_control.clone(),
            memory: paths::data_dir()?.join(CONTROL_MEMORY),
        })
    }

    /// Asks the user of this machine for its pointer and keyboard, if any
    /// client is to control it, so that they are asked while they are there to answer.
    fn ask(&self) -> anyhow::Result<()> {
        if self.allowed.is_empty() {
            return Ok(());
        }
        cast_input::backend::injector(&self.memory)
            .map(drop)
            .context(
                "this machine cannot be controlled; without `--allow-control` clients only watch",
            )?;
        // Said now, and not to every client that comes.
        if let Err(error) = cast_input::backend::gamepads() {
            let error = app::chain(&error);
            tracing::warn!(error, "clients control this machine without gamepads");
        }
        Ok(())
    }

    /// What a client that controls this machine plugs its gamepads into, if
    /// this machine takes any.
    fn gamepads() -> Option<Box<dyn Gamepads>> {
        cast_input::backend::gamepads().ok()
    }

    /// What `client` controls this machine through, if it may. A desktop
    /// that no longer agrees leaves it to watch.
    fn injector_for(&self, client: Fingerprint) -> Option<Box<dyn Injector>> {
        if !self.allowed.contains(&client) {
            return None;
        }
        match cast_input::backend::injector(&self.memory) {
            Ok(injector) => {
                tracing::info!("the client controls this machine");
                Some(injector)
            }
            Err(error) => {
                let error = app::chain(&error);
                tracing::warn!(
                    error,
                    "the client only watches: this machine cannot be controlled"
                );
                None
            }
        }
    }
}

/// The encoders this host has for its streams.
struct Encoders {
    hardware: Hardware,
    target: Target,
}

impl Encoders {
    /// Finds the encoders of this machine's hardware, for streams of
    /// `target`.
    fn found_for(target: Target) -> Self {
        let hardware = Hardware::probe();
        if hardware.codecs().is_empty() {
            tracing::warn!("no hardware encoder was found: streams are sent uncompressed");
        } else {
            tracing::info!(codecs = ?hardware.codecs(), "hardware encoders found");
        }
        Self { hardware, target }
    }

    /// The graphics card the hardware's encoders take pictures on, if they
    /// take any.
    fn gpu_device(&self) -> Option<GpuDevice> {
        self.hardware.gpu_device()
    }

    /// The encoders for one stream, most wanted first. The last one needs
    /// no hardware, and no codec on the client either.
    fn for_a_stream(&self) -> Vec<Box<dyn Encoder>> {
        let mut encoders = self.hardware.encoders(self.target);
        encoders.push(Box::new(RawEncoder));
        encoders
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
    let encoders = Encoders::found_for(Target {
        bitrate: cli.bitrate,
        frame_rate: source.frame_rate(),
    });
    // Pictures go straight to the card the encoders take them on, where
    // there is one and the user asked for it (ADR 0031).
    let device = cli.on_card.then(|| encoders.gpu_device()).flatten();
    // Opened once before listening: a host that cannot stream must say so
    // when it starts, not when its first client arrives. It is also when
    // the user of this machine is asked for the screen, while they are
    // there to answer.
    drop(source.open(device.as_ref())?);
    let controllers = Controllers::chosen_by(cli)?;
    controllers.ask()?;

    let identity = Identity::load_or_generate(&paths::identity_dir()?)
        .context("could not load the identity of this host")?;
    let limits = HostPipeline::RECEIVE_LIMITS;
    let mut listener = if cli.direct {
        QuicListener::bind_with_direct_paths(cli.listen, &identity, limits, Direct::default())
    } else {
        QuicListener::bind(cli.listen, &identity, limits)
    }
    .with_context(|| format!("could not listen on {}", cli.listen))?;

    let stop = StopSignal::new();
    app::on_interrupt({
        let stop = stop.clone();
        move || stop.request()
    })?;
    if matches!(source, Source::Screen(_)) && !cli.listen.ip().is_loopback() {
        tracing::warn!(
            address = %listener.local_address(),
            "any client is served, whoever it is: anyone who reaches this address can watch the screen"
        );
    }
    tracing::info!(
        address = %listener.local_address(),
        fingerprint = %identity.fingerprint(),
        "waiting for a client"
    );

    while !stop.is_requested() {
        let Some(Accepted { connection, client }) = listener.accept(StopSignal::CHECK_INTERVAL)
        else {
            continue;
        };
        tracing::info!(fingerprint = %client, "serving a client");

        // A stream that fails must not take the host down with it.
        let outcome = source.open(device.as_ref()).and_then(|capturer| {
            let mut pipeline = HostPipeline::new(capturer, encoders.for_a_stream(), connection);
            if let Some(injector) = controllers.injector_for(client) {
                pipeline = pipeline.controlled_through(injector);
                if let Some(gamepads) = Controllers::gamepads() {
                    pipeline = pipeline.with_gamepads(gamepads);
                }
            }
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

    #[test]
    fn only_the_clients_named_control_this_machine() {
        let fingerprint = |digit: &str| digit.repeat(64).parse::<Fingerprint>().unwrap();
        let named = ["a".repeat(64), "b".repeat(64)];
        let arguments = [
            "cast-host",
            "--allow-control",
            &named[0],
            "--allow-control",
            &named[1],
        ];

        let cli = Cli::try_parse_from(arguments).unwrap();
        let controllers = Controllers::chosen_by(&cli).unwrap();

        assert_eq!(controllers.allowed, [fingerprint("a"), fingerprint("b")]);
        // Turned down before the desktop is asked for anything.
        assert!(controllers.injector_for(fingerprint("c")).is_none());
    }

    #[test]
    fn a_host_without_a_client_that_controls_it_asks_for_no_pointer() {
        let cli = Cli::try_parse_from(["cast-host"]).unwrap();

        // Asked, this machine would show its user a question.
        Controllers::chosen_by(&cli).unwrap().ask().unwrap();
    }

    #[test]
    fn the_screen_stays_on_the_card_only_when_asked_and_a_test_pattern_never_does() {
        let parse = |arguments: &[&str]| Cli::try_parse_from([&["cast-host"], arguments].concat());

        assert!(!parse(&[]).unwrap().on_card);
        assert!(parse(&["--on-card"]).unwrap().on_card);
        assert!(parse(&["--on-card", "--test-pattern"]).is_err());
    }
}

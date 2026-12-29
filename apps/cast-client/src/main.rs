//! NiquinCast client: receives, decodes and presents a host's stream.
//!
//! The stream is shown in a window, which belongs to the first thread of
//! the program: that is where the pipeline runs. It comes in the codec the
//! host wants most among those this machine decodes, and uncompressed when
//! they share no other. It is decoded on the graphics card the window
//! draws with, where the card can, so that a picture does not leave it.
//! The window waits for the display to refresh before it shows a frame,
//! unless it is told to show each one at once. It can cover the whole
//! display, and show over the picture how the stream is doing. What the host
//! plays is heard beside it, where this machine has an output.

mod check;

use std::net::ToSocketAddrs;
use std::process::ExitCode;

use anyhow::Context;
use cast_audio::AudioError;
use cast_audio::backend::opus::OpusDecoder;
use cast_audio::backend::sdl3::Sdl3Player;
use cast_codec::Decoder;
use cast_codec::backend::raw::RawDecoder;
use cast_core::{app, paths};
use cast_frame::GpuDevice;
use cast_render::Renderer;
use cast_render::backend::null::NullRenderer;
use cast_render::backend::sdl3::{Opening, Pacing, Sdl3Renderer};
use cast_session::{ClientPipeline, ClientSound, StopSignal};
use cast_transport::Fingerprint;
use cast_transport::backend::quic::{self, Direct, Identity};
use clap::{Args, CommandFactory, FromArgMatches, Parser};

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

    /// Look for a shorter way to the host than the address given, between
    /// the public addresses of both machines and through their routers. A
    /// public STUN server is asked for the one of this machine. The host
    /// has to be started with `--direct` too.
    #[arg(long)]
    direct: bool,

    /// Receive and count the frames without showing them, as a machine
    /// without a display needs. Nothing is played either.
    #[arg(long)]
    no_window: bool,

    /// Play no sound.
    #[arg(long)]
    no_sound: bool,

    #[command(flatten)]
    window: WindowOptions,
}

impl Cli {
    /// Whether the sound of the host is played: beside a window, unless the
    /// user wants none. A client without one only counts.
    fn plays_sound(&self) -> bool {
        !self.no_sound && !self.no_window
    }
}

/// How the window opens and shows the stream.
#[derive(Debug, Args)]
struct WindowOptions {
    /// Show each frame as soon as it is ready, without waiting for the
    /// display to refresh (vsync): sooner, but the picture may tear.
    #[arg(long, conflicts_with = "no_window")]
    no_vsync: bool,

    /// Start with the window over the whole display. Ctrl+Alt+Shift+F
    /// switches it at any time, and Ctrl+Alt+Shift+Q closes it.
    #[arg(long, conflicts_with = "no_window")]
    full_screen: bool,

    /// Start with the report of the stream drawn over the picture.
    /// Ctrl+Alt+Shift+S shows or hides it at any time.
    #[arg(long, conflicts_with = "no_window")]
    report: bool,
}

impl WindowOptions {
    /// How the window opens. Waiting for the display costs a frame half a
    /// refresh on average where the system says when the display refreshes,
    /// and elsewhere up to two more in `show` when frames come faster than
    /// the display; a torn picture is a fault anyone sees.
    fn opening(&self) -> Opening {
        Opening {
            pacing: if self.no_vsync {
                Pacing::Immediate
            } else {
                Pacing::Display
            },
            full_screen: self.full_screen,
            report: self.report,
        }
    }
}

fn main() -> ExitCode {
    let asked = check::beside(Cli::command()).get_matches();
    app::run(env!("CARGO_PKG_NAME"), || {
        if asked.subcommand_matches(check::NAME).is_some() {
            check::report();
            return Ok(());
        }
        watch(&Cli::from_arg_matches(&asked)?)
    })
}

/// Presents the host's stream until the host ends it, the window is closed
/// or the process is asked to stop.
fn watch(cli: &Cli) -> anyhow::Result<()> {
    let addresses = cli
        .host
        .to_socket_addrs()
        .with_context(|| format!("`{}` is not a valid host address", cli.host))?;
    let identity = Identity::load_or_generate(&paths::identity_dir()?)
        .context("could not load the identity of this machine")?;
    tracing::info!(fingerprint = %identity.fingerprint(), "this machine proves this identity");
    let limits = ClientPipeline::RECEIVE_LIMITS;
    let connection = if cli.direct {
        let direct = Direct::default();
        quic::connect_directly(addresses, cli.fingerprint, &identity, limits, &direct)
    } else {
        quic::connect(addresses, cli.fingerprint, &identity, limits)
    }
    .with_context(|| format!("could not reach `{}`", cli.host))?;

    // Only now is there something to end in an orderly way: until here, a
    // request to stop ends the process at once.
    let stop = StopSignal::new();
    app::on_interrupt({
        let stop = stop.clone();
        move || stop.request()
    })?;
    // Opened last, so that a host that cannot be reached shows no window.
    let (renderer, device): (Box<dyn Renderer>, _) = if cli.no_window {
        (Box::new(NullRenderer), None)
    } else {
        let window = Sdl3Renderer::open(WINDOW_TITLE, cli.window.opening())
            .context("could not open a window; `--no-window` runs without one")?;
        let device = window.gpu_device();
        (Box::new(window), device)
    };
    let mut client = ClientPipeline::new(connection, decoders(device.as_ref()), renderer);
    if cli.plays_sound() {
        match sound() {
            Ok(sound) => client = client.with_sound(sound),
            Err(error) => {
                let error = app::chain(&error);
                tracing::warn!(error, "the stream is shown without sound");
            }
        }
    }
    client.run(&stop)?;
    Ok(())
}

/// The output of this machine, and what it needs of the sound of a host.
fn sound() -> Result<ClientSound, AudioError> {
    Ok(ClientSound {
        decoder: Box::new(OpusDecoder::new()?),
        player: Box::new(Sdl3Player::open()?),
    })
}

/// The decoders this client has, on `device` where they can be. The last
/// one needs nothing of the system, and no codec on the host either.
fn decoders(device: Option<&GpuDevice>) -> Vec<Box<dyn Decoder>> {
    let mut decoders = cast_codec::backend::decoders(device);
    let codecs: Vec<_> = decoders.iter().map(|decoder| decoder.codec()).collect();
    if codecs.is_empty() {
        tracing::warn!("this system decodes no video codec: the stream comes uncompressed");
    } else {
        tracing::info!(?codecs, "decoders found");
    }
    decoders.push(Box::new(RawDecoder));
    decoders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        check::beside(Cli::command()).debug_assert();
    }

    #[test]
    fn a_machine_is_checked_without_anything_else_on_the_command_line() {
        let parse = |arguments: &[&str]| {
            let program = [&["cast-client"], arguments].concat();
            check::beside(Cli::command()).try_get_matches_from(program)
        };

        let asked = parse(&["check"]).unwrap();

        assert!(asked.subcommand_matches(check::NAME).is_some());
        assert!(parse(&["check", "--direct"]).is_err());
    }

    #[test]
    fn sound_is_played_beside_a_window_unless_the_user_wants_none() {
        let plays = |extra: &[&str]| {
            let fingerprint = "00".repeat(32);
            let host = ["cast-client", "host:1", "--fingerprint", &fingerprint];
            Cli::try_parse_from(host.iter().chain(extra))
                .unwrap()
                .plays_sound()
        };

        assert!(plays(&[]));
        assert!(!plays(&["--no-sound"]));
        assert!(!plays(&["--no-window"]));
    }

    #[test]
    fn the_window_opens_as_the_command_line_says() {
        let parse = |extra: &[&str]| {
            let fingerprint = "00".repeat(32);
            let arguments = [
                "cast-client",
                "127.0.0.1:47800",
                "--fingerprint",
                &fingerprint,
            ];
            Cli::try_parse_from(arguments.iter().chain(extra))
                .unwrap()
                .window
                .opening()
        };

        // It waits for the display, beside other windows, with its report
        // in its title alone, unless it is told otherwise.
        let plain = Opening {
            pacing: Pacing::Display,
            full_screen: false,
            report: false,
        };
        assert_eq!(parse(&[]), plain);
        assert_eq!(
            parse(&["--no-vsync"]),
            Opening {
                pacing: Pacing::Immediate,
                ..plain
            }
        );
        assert_eq!(
            parse(&["--full-screen", "--report"]),
            Opening {
                full_screen: true,
                report: true,
                ..plain
            }
        );
    }
}

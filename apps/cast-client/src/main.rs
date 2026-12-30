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
//! plays is heard beside it, where this machine has an output. The host is
//! one that this machine was paired with, or whose fingerprint its user
//! gives.

mod check;
mod hosts;
mod trouble;

use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::process::ExitCode;

use anyhow::Context;
use cast_audio::AudioError;
use cast_audio::backend::opus::OpusDecoder;
use cast_audio::backend::sdl3::Sdl3Player;
use cast_codec::Decoder;
use cast_codec::backend::raw::RawDecoder;
use cast_core::trouble::Trouble;
use cast_core::{app, paths};
use cast_frame::GpuDevice;
use cast_identity::{Fingerprint, Identity, KnownHosts};
use cast_local::{Teller, Watched};
use cast_render::Renderer;
use cast_render::backend::null::NullRenderer;
use cast_render::backend::sdl3::{Opening, Pacing, Sdl3Renderer};
use cast_rendezvous::ServerAddress;
use cast_session::{ClientPipeline, ClientSound, StopSignal};
use cast_transport::Connection;
use cast_transport::backend::quic::{self, Direct};
use cast_words::Language;
use clap::{Args, CommandFactory, FromArgMatches, Parser};

use crate::hosts::{HostOptions, NotPaired};

/// What the title bar of the window says.
const WINDOW_TITLE: &str = "NiquinCast";

/// Connects to a NiquinCast host and displays its stream.
#[derive(Debug, Parser)]
#[command(version, about)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is a flag of its own on the command line"
)]
struct Cli {
    /// Address of the host, as `ip:port` or `name:port`.
    #[arg(required_unless_present_any = ["paired", "forget"])]
    host: Option<String>,

    #[command(flatten)]
    which: HostOptions,

    /// Look for no shorter way to the host than the address given. By default,
    /// if that takes more than 10 ms there and back, the two look for one
    /// between the public addresses of both machines and through their
    /// routers, for which a public STUN server is asked for the one of this
    /// machine. With this nobody is asked and the host is told no address, also
    /// with `--signal`: the stream stays with that server if it passes streams
    /// on, and there is no connection through one that does not.
    #[arg(long)]
    no_direct: bool,

    /// Find the host through this server, from any network, if it does not
    /// answer at its address within a second: what `cast-signal` prints when
    /// it starts, as `name:port/fingerprint`. The host has to be started with
    /// the same, and be paired with this machine. The two then connect through
    /// their routers, for which a public STUN server is asked for the address
    /// of this machine, unless `--no-direct` says otherwise. A host that was
    /// started with a server when the two were paired has named it, and is
    /// looked for through that one without this.
    #[arg(long, value_name = "SERVER", conflicts_with = "pair")]
    signal: Option<ServerAddress>,

    /// Receive and count the frames without showing them, as a machine
    /// without a display needs. Nothing is played either.
    #[arg(long)]
    no_window: bool,

    /// Play no sound.
    #[arg(long)]
    no_sound: bool,

    /// End at once when there is no stream to show, instead of saying why in
    /// the window until it is closed: for a program that says it itself, by
    /// the exit code.
    #[arg(long)]
    no_explaining: bool,

    /// Write to the output, once a second, how the stream goes and how long a
    /// picture takes, for the program that started this one to read.
    #[arg(long)]
    tell: bool,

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
    fn opening(&self, language: Language) -> Opening {
        Opening {
            pacing: if self.no_vsync {
                Pacing::Immediate
            } else {
                Pacing::Display
            },
            full_screen: self.full_screen,
            report: self.report,
            way_out: language.words().stream.way_out,
        }
    }
}

fn main() -> ExitCode {
    let asked = check::beside(Cli::command()).get_matches();
    let body = || {
        if let Some(asked) = asked.subcommand_matches(check::NAME) {
            return check::report(asked);
        }
        run(&Cli::from_arg_matches(&asked)?)
    };
    app::run_naming_trouble(env!("CARGO_PKG_NAME"), body, trouble::of)
}

/// Does what the command line asks for.
fn run(cli: &Cli) -> anyhow::Result<()> {
    let known = KnownHosts::in_directory(&paths::paired_dir()?);
    if cli.which.manage(&known)? {
        return Ok(());
    }
    let host = cli.host.as_deref().context("no host was named")?;
    watch(cli, host, &known)
}

/// Presents the stream of `host` until the host ends it, the window is
/// closed or the process is asked to stop.
fn watch(cli: &Cli, host: &str, known: &KnownHosts) -> anyhow::Result<()> {
    let language = Language::of_the_system();
    let server = match &cli.signal {
        Some(server) => Some(server.clone()),
        None => cli.which.server_of(host, known)?,
    };
    // With a server it need not lead anywhere from here.
    let addresses = if server.is_some() {
        Vec::new()
    } else {
        found_at(host).with_context(|| format!("`{host}` is not a valid host address"))?
    };
    let identity = Identity::load_or_generate(&paths::identity_dir()?)
        .context("could not load the identity of this machine")?;
    tracing::info!(fingerprint = %identity.fingerprint(), "this machine proves this identity");
    let expected = cli.which.expected_of(host, &addresses, &identity, known)?;
    let Some(expected) = expected else {
        if !cli.no_explaining {
            let (mut renderer, _) = renderer(cli, language)?;
            let stop = stop_on_interrupt()?;
            let words = language.words();
            cast_session::explain(renderer.as_mut(), Trouble::Unpaired, words, &stop)?;
        }
        return Err(NotPaired(host.to_owned()).into());
    };
    let connection = connect(cli, host, addresses, server, expected, &identity)
        .with_context(|| format!("could not reach `{host}`"))?;

    // Only now is there something to end in an orderly way: until here, a
    // request to stop ends the process at once.
    let stop = stop_on_interrupt()?;
    // Opened last, so that a host that cannot be reached shows no window.
    let (renderer, device) = renderer(cli, language)?;
    let mut client =
        ClientPipeline::new(connection, decoders(device.as_ref()), renderer).speaking(language);
    if cli.no_explaining {
        client = client.without_explaining();
    }
    if cli.tell {
        let teller = Teller::begin().context("could not say how the stream goes")?;
        client = client.telling(move |going, latency| teller.tell(Watched { going, latency }));
    }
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

/// The addresses that `host` leads to, as the user wrote it.
fn found_at(host: &str) -> io::Result<Vec<SocketAddr>> {
    Ok(host.to_socket_addrs()?.collect())
}

/// Connects to the host that proves `expected`, at one of `addresses` or, if
/// there is a `server`, wherever `host` leads or through that.
fn connect(
    cli: &Cli,
    host: &str,
    addresses: Vec<SocketAddr>,
    server: Option<ServerAddress>,
    expected: Fingerprint,
    identity: &Identity,
) -> anyhow::Result<Connection> {
    let limits = ClientPipeline::RECEIVE_LIMITS;
    let direct = (!cli.no_direct).then(Direct::default);
    let straight = {
        let direct = direct.clone();
        move |addresses: Vec<SocketAddr>, identity: &Identity| match &direct {
            Some(direct) => quic::connect_directly(addresses, expected, identity, limits, direct),
            None => quic::connect(addresses, expected, identity, limits),
        }
    };
    let Some(server) = server else {
        return Ok(straight(addresses, identity)?);
    };
    let at_its_address = {
        let (host, identity) = (host.to_owned(), identity.clone());
        move || {
            let addresses = found_at(&host).unwrap_or_else(|error| {
                tracing::info!(%error, "the address of the host leads nowhere from here");
                Vec::new()
            });
            straight(addresses, &identity)
        }
    };
    let identity = identity.clone();
    let through_the_server = move || {
        cast_session::find(&server, expected, &identity, |met| {
            quic::connect_introduced(met, expected, &identity, limits, direct.as_ref())
        })
    };
    Ok(cast_session::reach_either_way(
        at_its_address,
        through_the_server,
    )?)
}

/// A signal that is raised when the process is asked to stop.
fn stop_on_interrupt() -> anyhow::Result<StopSignal> {
    let stop = StopSignal::new();
    app::on_interrupt({
        let stop = stop.clone();
        move || stop.request()
    })?;
    Ok(stop)
}

/// What the user sees the stream on, who speaks `language`, and the graphics card it draws with if
/// there is one that decoders can share.
fn renderer(
    cli: &Cli,
    language: Language,
) -> anyhow::Result<(Box<dyn Renderer>, Option<GpuDevice>)> {
    if cli.no_window {
        return Ok((Box::new(NullRenderer), None));
    }
    let window = Sdl3Renderer::open(WINDOW_TITLE, cli.window.opening(language))
        .context("could not open a window; `--no-window` runs without one")?;
    let device = window.gpu_device();
    Ok((Box::new(window), device))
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
    use cast_local::ClientOrder;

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
        assert!(parse(&["check", "--no-direct"]).is_err());
    }

    #[test]
    fn what_the_interface_orders_is_what_this_program_does() {
        let plain = ClientOrder {
            address: "--forget:1".to_owned(),
            direct: true,
            server: None,
            sound: true,
            vsync: true,
            full_screen: false,
        };
        let parse = |order: &ClientOrder| {
            let program = ["cast-client".to_owned()].into_iter();
            Cli::try_parse_from(program.chain(order.arguments())).unwrap()
        };

        let cli = parse(&plain);
        assert_eq!(cli.host.as_deref(), Some("--forget:1"));
        assert!(cli.no_explaining && cli.plays_sound() && cli.tell && !cli.no_direct);
        assert!(cli.signal.is_none());
        assert_eq!(
            cli.window.opening(Language::English).pacing,
            Pacing::Display
        );
        assert!(!cli.window.opening(Language::English).full_screen);

        let server = format!("find.example:443/{}", "ab".repeat(32));
        let cli = parse(&ClientOrder {
            direct: false,
            server: Some(server.clone()),
            sound: false,
            vsync: false,
            full_screen: true,
            ..plain
        });
        assert!(cli.no_direct && !cli.plays_sound());
        assert_eq!(cli.signal.unwrap().to_string(), server);
        assert_eq!(
            cli.window.opening(Language::English).pacing,
            Pacing::Immediate
        );
        assert!(cli.window.opening(Language::English).full_screen);
    }

    #[test]
    fn a_host_is_looked_for_through_a_server_too_once_the_two_are_paired() {
        let server = format!("find.example:443/{}", "ab".repeat(32));
        let parse = |extra: &[&str]| {
            let named = ["cast-client", "192.0.2.1:47800", "--signal", &server];
            Cli::try_parse_from(named.iter().chain(extra))
        };

        assert_eq!(parse(&[]).unwrap().signal.unwrap().to_string(), server);
        assert!(parse(&["--no-direct"]).is_ok());
        assert!(parse(&["--pair", "1234-5678"]).is_err());
    }

    #[test]
    fn sound_is_played_beside_a_window_unless_the_user_wants_none() {
        let plays = |extra: &[&str]| {
            let host = ["cast-client", "host:1"];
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
            let arguments = ["cast-client", "127.0.0.1:47800"];
            Cli::try_parse_from(arguments.iter().chain(extra))
                .unwrap()
                .window
                .opening(Language::Spanish)
        };

        // It waits for the display, beside other windows, with its report
        // in its title alone, unless it is told otherwise.
        let plain = Opening {
            pacing: Pacing::Display,
            full_screen: false,
            report: false,
            way_out: "Ctrl+Alt+Mayús+Q cierra esta ventana.",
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

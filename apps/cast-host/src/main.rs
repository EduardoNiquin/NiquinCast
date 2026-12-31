//! NiquinCast host: captures, encodes and streams this machine's display.
//!
//! A stream is encoded by this machine's hardware when it has an encoder
//! for a codec the client can show, and sent uncompressed otherwise. What
//! this machine plays goes with it, where it can be captured. Only clients
//! that were paired with this machine are streamed to.

mod awake;
mod check;
mod controls;
mod desk;
mod displays;
mod guests;
mod sign;
mod stop;
mod trouble;

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use anyhow::Context;
use cast_audio::backend::opus::OpusEncoder;
use cast_audio::{AudioError, backend::system_sound};
use cast_capture::Capturer;
use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_capture::backend::{SCREEN_FRAME_RATE, Wanted};
use cast_codec::Encoder;
use cast_codec::Target;
use cast_codec::backend::Hardware;
use cast_codec::backend::raw::RawEncoder;
use cast_core::{app, paths, urgent};
use cast_frame::{Codec, GpuDevice, Size};
use cast_identity::{Fingerprint, Guests, Identity, KnownClients, Rights};
use cast_local::{ClicksIgnored, HostOrder};
use cast_rendezvous::{Presence, ServerAddress};
use cast_session::{HostPipeline, HostSound, HostStages, OpenError, Place, StageFactory};
use cast_transport::backend::pipe;
use cast_transport::backend::quic::{Direct, QuicListener};
use clap::{Args, CommandFactory, FromArgMatches, Parser};

use crate::controls::{Controls, Need};
use crate::desk::Reachable;
use crate::guests::GuestOptions;
use crate::stop::Stop;

/// File, inside the application's data directory, in which the screen is
/// remembered that the user of this machine agreed to share.
const SCREEN_MEMORY: &str = "shared-screen";

/// Streams this machine's display to NiquinCast clients.
#[derive(Debug, Parser)]
#[command(version, about)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is a flag of its own on the command line"
)]
struct Cli {
    /// Address and UDP port to listen on. The default accepts clients from
    /// this machine only; use `0.0.0.0:47800` to accept them from the network.
    #[arg(long, default_value = "127.0.0.1:47800")]
    listen: SocketAddr,

    /// Help no client to a shorter way to this machine than the address it was
    /// given. By default those that are paired with this host and take more
    /// than 10 ms there and back get help: the two look for a way between the
    /// public addresses of both and through their routers, for which a public
    /// STUN server is asked for the one of this machine. With this nobody is
    /// asked and no client is told an address, also with `--signal`: a stream
    /// stays with that server if it passes streams on, and no client comes
    /// through one that does not.
    #[arg(long)]
    no_direct: bool,

    /// Have the clients that are paired with this host find it through this
    /// server, from any network: what `cast-signal` prints when it starts, as
    /// `name:port/fingerprint`. The two then connect through their routers,
    /// without a port opened in either, for which a public STUN server is
    /// asked for the address of this machine, unless `--no-direct` says
    /// otherwise. This host needs no address for that, and `--listen` counts
    /// beside it as ever. With `--pair` it also shows a number by which a
    /// client on another network finds it while the code is good.
    #[arg(long, value_name = "SERVER")]
    signal: Option<ServerAddress>,

    /// Show this display, by the name that `cast-host displays` gives it,
    /// instead of the main one, which stands in for it while it is not there.
    /// For Windows: on Linux the desktop asks its user.
    #[arg(long, value_name = "NAME", conflicts_with = "test_pattern")]
    display: Option<String>,

    /// Stream a moving test pattern instead of the screen.
    #[arg(long)]
    test_pattern: bool,

    /// Stream no sound. By default the clients hear what this machine
    /// plays, also beside a test pattern.
    #[arg(long)]
    no_sound: bool,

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

    /// Pass the pictures of the screen through memory on their way to the
    /// encoder, also where the desktop lends them on the graphics card and
    /// they could stay there. Slower: for a card or a desktop that shows
    /// them wrong.
    #[arg(long, conflicts_with = "test_pattern")]
    through_memory: bool,

    /// Keep this machine from going to sleep by itself for as long as this
    /// host runs, and not only while a client is connected. Its screen may
    /// turn off and be locked, and its user can send it to sleep.
    #[arg(long)]
    keep_awake: bool,

    #[command(flatten)]
    guests: GuestOptions,

    #[command(flatten)]
    encoding: Encoding,
}

impl Cli {
    /// What the interface would order for a host to run like this one.
    fn order(&self) -> HostOrder {
        HostOrder {
            listen: self.listen,
            direct: !self.no_direct,
            server: self.signal.as_ref().map(ToString::to_string),
            sound: !self.no_sound,
            megabits: self.encoding.bitrate,
            keep_awake: self.keep_awake,
            display: self.display.clone(),
        }
    }
}

/// How this machine's hardware encodes a stream.
#[derive(Debug, Args)]
struct Encoding {
    /// Let an encoder that goes through Media Foundation, on Windows, leave
    /// a lost frame out of what the next ones refer to, where it can,
    /// instead of sending a keyframe. For clients that decode on a graphics
    /// card: the decoder of others may fail the whole stream.
    #[arg(long)]
    long_term_references: bool,

    /// The most megabits per second a stream may take when this machine's
    /// hardware encodes it. The host asks for less when the connection
    /// carries less.
    #[arg(long, default_value = "20", value_name = "MBIT", value_parser = megabits)]
    bitrate: NonZeroU32,
}

impl Encoding {
    /// The same in bits per second, as the encoders take it.
    fn bits(&self) -> NonZeroU32 {
        self.bitrate.saturating_mul(BITS_IN_ONE)
    }
}

/// The bits in a megabit.
const BITS_IN_ONE: NonZeroU32 = NonZeroU32::new(1_000_000).unwrap();

/// Reads a number of megabits per second, of which the bits can be counted.
fn megabits(text: &str) -> Result<NonZeroU32, String> {
    let megabits: NonZeroU32 = text.parse().map_err(|_| "not a number above zero")?;
    megabits
        .checked_mul(BITS_IN_ONE)
        .map(|_| megabits)
        .ok_or_else(|| "more than any encoder takes".to_owned())
}

/// What a host streams.
#[derive(Debug)]
enum Source {
    /// The screen of this machine.
    Screen(Wanted),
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
        Ok(Self::Screen(Wanted {
            display: cli.display.clone(),
            memory: Self::memory()?,
            asks_anew: false,
        }))
    }

    /// The file in which it is remembered what the user of this machine agreed
    /// to share.
    fn memory() -> anyhow::Result<PathBuf> {
        Ok(paths::data_dir()?.join(SCREEN_MEMORY))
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
            Self::Screen(wanted) => cast_capture::backend::screen(wanted, device).context(
                "the screen cannot be captured; `--test-pattern` streams a test pattern instead",
            ),
            Self::TestPattern(config) => {
                let capturer = SyntheticCapturer::new(*config)
                    .map(SyntheticCapturer::with_pointer)
                    .map(SyntheticCapturer::leaving_out_late_frames)
                    .context("the test pattern cannot be generated")?;
                Ok(Box::new(capturer))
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
    fn found_for(target: Target, long_term_references: bool) -> Self {
        let hardware = Hardware::probe();
        if hardware.codecs().is_empty() {
            tracing::warn!("no hardware encoder was found: streams are sent uncompressed");
        } else {
            tracing::info!(codecs = ?hardware.codecs(), "hardware encoders found");
        }
        let hardware = if long_term_references {
            hardware.with_long_term_references()
        } else {
            hardware
        };
        Self { hardware, target }
    }

    /// The graphics card the hardware's encoders take pictures on, if they
    /// take any. Pictures stay there unless the user wants them to go
    /// `through_memory` (ADR 0056).
    fn gpu_device(&self, through_memory: bool) -> Option<GpuDevice> {
        self.hardware.gpu_device().filter(|_| !through_memory)
    }

    /// The codecs of the encoders for a stream, in their order.
    fn codecs(&self) -> Vec<Codec> {
        let mut codecs = self.hardware.codecs().to_vec();
        codecs.push(Codec::Raw);
        codecs
    }

    /// The encoders for one stream, most wanted first. The last one needs
    /// no hardware, and no codec on the client either.
    fn for_a_stream(&self) -> Vec<Box<dyn Encoder>> {
        let mut encoders = self.hardware.encoders(self.target);
        encoders.push(Box::new(RawEncoder));
        encoders
    }
}

/// What this host makes its streams of, anew for each client.
struct Stages {
    source: Source,
    /// Whether the source keeps its pictures in memory, and off the card of
    /// the encoders.
    through_memory: bool,
    /// Locked while a stream is opened: a card that was lost is found anew
    /// then.
    encoders: Mutex<Encoders>,
    controls: Arc<Controls>,
    /// Whether the streams have sound.
    sound: bool,
}

impl Stages {
    fn encoders(&self) -> MutexGuard<'_, Encoders> {
        self.encoders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The sound of a stream whose pictures count from `epoch`, if it is to
    /// have any. A machine whose sound cannot be captured streams its
    /// pictures.
    fn sound_since(&self, epoch: Instant) -> Option<HostSound> {
        if !self.sound {
            return None;
        }
        match open_sound(epoch) {
            Ok(sound) => Some(sound),
            Err(error) => {
                let error = app::chain(&error);
                tracing::warn!(error, "the client hears nothing of this machine");
                None
            }
        }
    }
}

/// What this machine plays, stamped from `epoch` on.
fn open_sound(epoch: Instant) -> Result<HostSound, AudioError> {
    Ok(HostSound {
        capturer: system_sound(epoch)?,
        encoder: Box::new(OpusEncoder::new()?),
    })
}

impl StageFactory for Stages {
    fn codecs(&self) -> Vec<Codec> {
        self.encoders().codecs()
    }

    fn open(&self, _client: Fingerprint, may: Rights) -> Result<HostStages, OpenError> {
        let (device, encoders) = {
            let mut encoders = self.encoders();
            encoders.hardware.regain_card()?;
            let device = encoders.gpu_device(self.through_memory);
            (device, encoders.for_a_stream())
        };
        let capturer = self.source.open(device.as_ref())?;
        let sound = self.sound_since(capturer.epoch());
        let injector = self.controls.injector_for(may);
        Ok(HostStages {
            capturer,
            encoders,
            gamepads: injector.as_ref().and_then(|_| Controls::gamepads()),
            injector,
            sound,
        })
    }
}

fn main() -> ExitCode {
    let asked = command_line().get_matches();
    let body = || {
        if let Some(options) = asked.subcommand_matches(check::NAME) {
            return check::report(options);
        }
        if let Some(options) = asked.subcommand_matches(displays::NAME) {
            return displays::report(options);
        }
        run(&Cli::from_arg_matches(&asked)?)
    };
    app::run_naming_trouble(env!("CARGO_PKG_NAME"), body, trouble::of)
}

/// All that this program understands: a stream, or something else beside it.
fn command_line() -> clap::Command {
    displays::beside(check::beside(Cli::command())).args_conflicts_with_subcommands(true)
}

/// Does what the command line asks for.
fn run(cli: &Cli) -> anyhow::Result<()> {
    let known = KnownClients::in_directory(&paths::paired_dir()?);
    if cli.guests.manage(&known)? {
        return Ok(());
    }
    stream(cli, known)
}

/// Serves the clients in `known`, and those that the command line lets in,
/// until the process is asked to stop.
fn stream(cli: &Cli, known: KnownClients) -> anyhow::Result<()> {
    let stop = Arc::new(Stop::default());
    app::on_interrupt({
        let stop = Arc::clone(&stop);
        move || stop.request()
    })?;
    // Before anything of PipeWire's runs, and any thread that a stream waits for.
    match cast_priority::backend::put_first() {
        Ok(how) => urgent::put_first_by(how),
        Err(error) => {
            let error = app::chain(&error);
            tracing::warn!(error, "a busy machine may hold the stream up");
        }
    }
    // Not before it is known how this host ends.
    let _console = ClicksIgnored::from_now_on();
    let identity = Identity::load_or_generate(&paths::identity_dir()?)
        .context("could not load the identity of this host")?;
    let named = cli.guests.allow_control.clone();
    let guests = Guests::new(identity.fingerprint(), known, named);
    let guests = Arc::new(guests.told_of(cli.signal.as_ref().map(ToString::to_string)));
    let source = Source::chosen_by(cli)?;
    let place = Arc::new(Place::default());
    let controls = Arc::new(Controls::of(&source));
    // From here on, so that the interface sees a host that waits for its user
    // to answer the desktop.
    let desk = Reachable::begin(cli.order(), &guests, &place, &controls, &stop);
    let target = Target {
        bitrate: cli.encoding.bits(),
        frame_rate: source.frame_rate(),
    };
    let encoders = Encoders::found_for(target, cli.encoding.long_term_references);
    let device = encoders.gpu_device(cli.through_memory);
    // Opened once before listening: a host that cannot stream must say so
    // when it starts, not when its first client arrives. It is also when
    // the user of this machine is asked for the screen, while they are
    // there to answer.
    drop(source.open(device.as_ref())?);
    controls.open_for(Need::of(&cli.guests, &guests, &source)?)?;

    let limits = HostPipeline::RECEIVE_LIMITS;
    let direct = (!cli.no_direct).then(Direct::default);
    let mut listener = if let Some(direct) = direct.clone() {
        let is_known = {
            let guests = Arc::clone(&guests);
            move |client| guests.admits(client).is_some()
        };
        QuicListener::bind_with_direct_paths(cli.listen, &identity, limits, direct, is_known)
    } else {
        QuicListener::bind(cli.listen, &identity, limits)
    }
    .map_err(|error| trouble::not_listening(cli.listen, error))?;

    if let Some(server) = &cli.signal {
        desk.is_found_by(found_through(
            server, &listener, &identity, &guests, direct,
        )?);
    }

    // The last thing before it can be used: its time runs from here.
    cli.guests
        .invite(&guests, listener.local_address(), || desk.short_name())?;
    if guests.is_nobody()? {
        tracing::warn!(
            "no client is paired with this host, so none is let in; `--pair` lets one in"
        );
    }
    stop.listens();
    desk.listens_on(listener.local_address());
    let _sign = desk.sign(&guests);
    let _awake = desk.keep_awake(cli.keep_awake);
    tracing::info!(
        address = %listener.local_address(),
        fingerprint = %identity.fingerprint(),
        "waiting for a client"
    );

    let factory: Arc<dyn StageFactory> = Arc::new(Stages {
        source,
        through_memory: cli.through_memory,
        encoders: Mutex::new(encoders),
        controls,
        sound: !cli.no_sound,
    });
    cast_session::serve(&mut listener, &guests, &factory, &place, stop.signal());
    Ok(())
}

/// Has the host behind `listener`, which proves `identity`, found by its
/// `guests` through `server`, for as long as what is returned lives, and
/// reached by a `direct` path if one may be looked for. Whoever they invite
/// pairs with it there too.
fn found_through(
    server: &ServerAddress,
    listener: &QuicListener,
    identity: &Identity,
    guests: &Arc<Guests>,
    direct: Option<Direct>,
) -> anyhow::Result<Presence> {
    let is_known = {
        let guests = Arc::clone(guests);
        move |client| guests.admits(client).is_some()
    };
    let introducer = listener.introducer(identity, direct, is_known)?;
    let meet = move |client, met| introducer.introduce(client, met);
    let speak = {
        let identity = identity.clone();
        move |pipe| pipe::accept(pipe, &identity)
    };
    Ok(cast_session::be_found(
        server.clone(),
        identity,
        guests,
        meet,
        speak,
    )?)
}

#[cfg(test)]
mod tests {
    use cast_local::asked;

    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        command_line().debug_assert();
    }

    #[test]
    fn what_the_interface_orders_is_what_this_program_does() {
        let plain = HostOrder {
            listen: "192.0.2.1:5000".parse().unwrap(),
            direct: true,
            server: None,
            sound: true,
            megabits: NonZeroU32::new(35).unwrap(),
            keep_awake: false,
            display: None,
        };
        let parse = |order: &HostOrder| {
            let program = ["cast-host".to_owned()].into_iter();
            Cli::try_parse_from(program.chain(order.arguments())).unwrap()
        };

        let cli = parse(&plain);
        assert_eq!(cli.listen, plain.listen);
        assert_eq!(cli.encoding.bits().get(), 35_000_000);
        assert!(!cli.no_direct && !cli.no_sound && !cli.keep_awake && cli.signal.is_none());

        let server = format!("find.example:443/{}", "ab".repeat(32));
        assert_eq!(cli.order(), plain);

        let other = HostOrder {
            listen: "[2001:db8::1]:5000".parse().unwrap(),
            direct: false,
            server: Some(server.clone()),
            sound: false,
            keep_awake: true,
            display: Some("ABC1234#5&1a2b3c4d&0&UID4353".to_owned()),
            ..plain
        };
        let cli = parse(&other);
        assert_eq!(cli.order(), other);
        assert!(cli.listen.is_ipv6() && cli.no_direct && cli.no_sound && cli.keep_awake);
        assert_eq!(cli.signal.unwrap().to_string(), server);
    }

    #[test]
    fn the_port_that_the_interface_knows_is_the_one_of_this_program() {
        let cli = Cli::try_parse_from(["cast-host"]).unwrap();

        assert_eq!(cli.listen.port(), cast_local::PORT);
    }

    #[test]
    fn a_host_is_found_through_a_server_beside_all_else_it_does() {
        let server = format!("find.example:443/{}", "ab".repeat(32));
        let arguments = ["cast-host", "--no-direct", "--signal", &server];

        let cli = Cli::try_parse_from(arguments).unwrap();

        assert_eq!(cli.signal.unwrap().to_string(), server);
        assert!(Cli::try_parse_from(["cast-host", "--signal", "find.example:443"]).is_err());
    }

    #[test]
    fn a_machine_is_asked_without_anything_else_on_the_command_line() {
        let parse = |arguments: &[&str]| {
            let program = [&["cast-host"], arguments].concat();
            command_line().try_get_matches_from(program)
        };

        for name in [check::NAME, displays::NAME] {
            let asked = parse(&[name]).unwrap();

            assert!(asked.subcommand_matches(name).is_some());
            assert!(parse(&[name, "--json"]).is_ok());
            assert!(parse(&[name, "--no-direct"]).is_err());
            assert!(parse(&["--no-direct", name]).is_err());
        }
    }

    #[test]
    fn what_the_interface_asks_a_host_for_to_choose_a_screen_is_understood() {
        let program = ["cast-host"].into_iter().chain(asked::CHOOSE_SCREEN);

        let asked = command_line().try_get_matches_from(program).unwrap();

        assert!(asked.subcommand_matches(displays::NAME).is_some());
    }

    #[test]
    fn the_codecs_a_client_is_told_are_those_of_the_encoders_it_then_gets() {
        // On a machine with a card and on one without.
        let target = Target {
            bitrate: NonZeroU32::new(2_000_000).unwrap(),
            frame_rate: NonZeroU32::new(60).unwrap(),
        };
        for long_term_references in [false, true] {
            let encoders = Encoders::found_for(target, long_term_references);

            let opened: Vec<_> = encoders.for_a_stream().iter().map(|e| e.codec()).collect();

            assert_eq!(encoders.codecs(), opened);
        }
    }

    #[test]
    fn the_screen_goes_through_memory_only_when_asked_and_a_test_pattern_has_no_choice() {
        let parse = |arguments: &[&str]| Cli::try_parse_from([&["cast-host"], arguments].concat());

        assert!(!parse(&[]).unwrap().through_memory);
        assert!(parse(&["--through-memory"]).unwrap().through_memory);
        assert!(parse(&["--through-memory", "--test-pattern"]).is_err());
    }
}

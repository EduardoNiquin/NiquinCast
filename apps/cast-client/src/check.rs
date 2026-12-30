//! `cast-client check`: says what this machine can do as a client, and why
//! it cannot do the rest.

use cast_core::ability::Ability;
use cast_local::asked;
use clap::{Arg, ArgAction, ArgMatches, Command};

/// What the user writes after the name of the program.
pub(crate) const NAME: &str = "check";

/// The option of another program that shows it to the user.
const JSON: &str = "json";

/// `program`, which can also be asked for this instead of a stream.
pub(crate) fn beside(program: Command) -> Command {
    let check = Command::new(NAME)
        .about(
            "Say what this machine can do as a client, by which means, and why others do not work. \
         No window is seen, nothing is heard and no host is needed",
        )
        .arg(
            Arg::new(JSON)
                .long(JSON)
                .action(ArgAction::SetTrue)
                .help("Write it to the output too, for another program to read"),
        );
    program
        .subcommand(check)
        .args_conflicts_with_subcommands(true)
}

/// Tries what a client needs, and writes to the log what came of it, and to the
/// output if the `options` say so.
pub(crate) fn report(options: &ArgMatches) -> anyhow::Result<()> {
    let (window, device) = cast_render::backend::sdl3::ability();
    let mut abilities = vec![window];
    // On the card of the window, as when a stream is shown.
    abilities.extend(cast_codec::backend::decoding_abilities(device.as_ref()));
    abilities.push(cast_audio::backend::sdl3::ability());

    // Together, after what each backend had to say while it was tried.
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "what this machine can do as a client"
    );
    abilities.iter().for_each(Ability::log);
    if options.get_flag(JSON) {
        asked::hand_over(&abilities)?;
    }
    Ok(())
}

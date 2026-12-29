//! `cast-host check`: says what this machine can do as a host, and why it
//! cannot do the rest.

use cast_codec::backend::Hardware;
use cast_core::ability::Ability;
use clap::Command;

/// What the user writes after the name of the program.
pub(crate) const NAME: &str = "check";

/// `program`, which can also be asked for this instead of a stream.
pub(crate) fn beside(program: Command) -> Command {
    let check = Command::new(NAME).about(
        "Say what this machine can do as a host, by which means, and why others do not work. \
         Nobody is asked for anything and nothing is streamed",
    );
    program
        .subcommand(check)
        .args_conflicts_with_subcommands(true)
}

/// Tries what a host needs, and writes to the log what came of it.
pub(crate) fn report() {
    let mut abilities = vec![cast_capture::backend::screen_ability()];
    abilities.extend_from_slice(Hardware::probe().abilities());
    abilities.push(cast_audio::backend::system_sound_ability());
    abilities.extend(cast_input::backend::control_abilities());

    // Together, after what each backend had to say while it was tried.
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "what this machine can do as a host"
    );
    abilities.iter().for_each(Ability::log);
}

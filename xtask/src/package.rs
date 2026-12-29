//! Makes the installer of the system this runs on, from programs it builds.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, ensure};

use crate::backend::installer;
use crate::{cargo, licences};

/// The apps whose programs a user installs.
const APPS: [&str; 3] = ["cast-client", "cast-host", "cast-interface"];

/// The version of the installer and of all it has: that of the workspace,
/// from its `Cargo.toml`, as this tool takes it too.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Directory, relative to the workspace root, that receives the installer.
const OUTPUT_DIRECTORY: &str = "target/package";
/// Directory, relative to the workspace root, with the programs.
const PROGRAMS_DIRECTORY: &str = "target/release";
/// The licences of everything that is built into the programs.
const LICENCES_FILE: &str = "THIRD-PARTY-LICENCES.txt";

/// What an installer is made from.
#[derive(Debug)]
pub(crate) struct Parts {
    pub(crate) version: &'static str,
    /// The root of the workspace.
    pub(crate) workspace: PathBuf,
    /// The directory with the programs.
    pub(crate) programs: PathBuf,
    /// The file with the licences of what is built into them.
    pub(crate) licences: PathBuf,
    /// The directory for the installer.
    pub(crate) output: PathBuf,
}

/// Builds the programs of the workspace at `root` and makes the installer of
/// this system. Returns where it is.
pub(crate) fn make(root: &Path) -> anyhow::Result<PathBuf> {
    let output = root.join(OUTPUT_DIRECTORY);
    // One that fails must not leave the installer of an earlier run.
    if output.exists() {
        std::fs::remove_dir_all(&output)
            .with_context(|| format!("could not empty `{}`", output.display()))?;
    }
    std::fs::create_dir_all(&output)
        .with_context(|| format!("could not create `{}`", output.display()))?;

    let apps = APPS.map(str::to_owned);
    run(cargo::command(root)
        .args(["build", "--release", "--locked"])
        .args(cargo::packages(&apps)))?;

    let parts = Parts {
        version: VERSION,
        workspace: root.to_owned(),
        programs: root.join(PROGRAMS_DIRECTORY),
        licences: output.join(LICENCES_FILE),
        output,
    };
    let licences = licences::of(root, &APPS)?;
    std::fs::write(&parts.licences, licences)
        .with_context(|| format!("could not write `{}`", parts.licences.display()))?;
    run(&mut installer::command(&parts)?)?;
    made_in(&parts.output)
}

/// Runs `command`, which says to the terminal what it does.
fn run(command: &mut Command) -> anyhow::Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .with_context(|| format!("could not run `{program}`"))?;
    ensure!(status.success(), "`{program}` failed: {status}");
    Ok(())
}

/// The installer in `directory`, whose name the tool that made it chose.
fn made_in(directory: &Path) -> anyhow::Result<PathBuf> {
    std::fs::read_dir(directory)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .with_context(|| format!("could not list `{}`", directory.display()))?
        .into_iter()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|e| e == installer::EXTENSION))
        .context("no installer was made")
}

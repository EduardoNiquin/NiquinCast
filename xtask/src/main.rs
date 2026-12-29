//! Workspace automation: one entry point for every quality gate, and for the
//! installers.
//!
//! Run it as `cargo xtask <command>`. Each gate writes its full output to
//! `target/xtask/<gate>.log` and the run is summarized in
//! `target/xtask/report.json`.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "this is a command-line tool: the terminal is its user interface"
)]

mod architecture;
mod backend;
mod cargo;
mod gates;
mod hardware;
mod libtest;
mod licences;
mod package;
mod pipeline;
mod process;
mod report;
mod sources;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::pipeline::{Step, Unmet};

/// Runs the NiquinCast quality gates, and makes its installers.
#[derive(Debug, Parser)]
#[command(about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run every gate, exactly as continuous integration does.
    Ci,
    /// Check formatting.
    Fmt,
    /// Check the dependency rules between workspace crates.
    Arch,
    /// Run Clippy with warnings denied.
    Lint,
    /// Run Clippy on each layer without its features.
    Bare,
    /// Run every test in the workspace.
    Test,
    /// Build the documentation with warnings denied.
    Doc,
    /// Audit dependencies: licenses, advisories and sources.
    Deny,
    /// Run the tests that need more than a processor, which no gate does.
    ///
    /// Without a name, every group runs that leaves the person at the
    /// machine alone and whose needs are met.
    Hardware {
        /// The groups to run, whatever they do.
        #[arg(value_parser = hardware::group_names())]
        groups: Vec<String>,
    },
    /// Build the programs, and the installer of this system from them.
    ///
    /// It is left in `target/package`. Nothing is installed.
    Package,
}

impl Command {
    /// What it checks. None if it does something else.
    fn steps(&self) -> Option<Vec<Step>> {
        let steps = match self {
            Self::Ci => gates::all(),
            Self::Fmt => vec![gates::fmt()],
            Self::Arch => vec![gates::arch()],
            Self::Lint => vec![gates::lint()],
            Self::Bare => vec![gates::bare()],
            Self::Test => vec![gates::test()],
            Self::Doc => vec![gates::doc()],
            Self::Deny => vec![gates::deny()],
            Self::Hardware { groups } => hardware::steps(groups),
            Self::Package => return None,
        };
        Some(steps)
    }

    /// A run of everything tolerates a step that lacks what it needs, such
    /// as a tool that is not installed; one requested by name must actually
    /// run.
    fn unmet(&self) -> Unmet {
        match self {
            Self::Ci => Unmet::Skip,
            Self::Hardware { groups } if groups.is_empty() => Unmet::Skip,
            _ => Unmet::Fail,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match run(&cli.command) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("xtask: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Does what was asked for. Returns whether it came out well.
fn run(command: &Command) -> anyhow::Result<bool> {
    let root = workspace_root();
    if let Some(steps) = command.steps() {
        return Ok(pipeline::run(&root, &steps, command.unmet())?.passed());
    }
    let installer = package::make(&root)?;
    println!("{}", installer.display());
    Ok(true)
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the xtask crate lives one level below the workspace root")
        .to_owned()
}

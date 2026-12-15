//! Workspace automation: one entry point for every quality gate.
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
mod cargo;
mod pipeline;
mod report;
mod sources;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::pipeline::{MissingTool, Step};

/// Runs the NiquinCast quality gates.
#[derive(Debug, Parser)]
#[command(about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Clone, Copy, Subcommand)]
enum Command {
    /// Run every gate, exactly as continuous integration does.
    Ci,
    /// Check formatting.
    Fmt,
    /// Check the dependency rules between workspace crates.
    Arch,
    /// Run Clippy with warnings denied.
    Lint,
    /// Run every test in the workspace.
    Test,
    /// Build the documentation with warnings denied.
    Doc,
    /// Audit dependencies: licenses, advisories and sources.
    Deny,
}

impl Command {
    fn steps(self) -> &'static [Step] {
        match self {
            Self::Ci => &pipeline::ALL,
            Self::Fmt => &[pipeline::FMT],
            Self::Arch => &[pipeline::ARCH],
            Self::Lint => &[pipeline::LINT],
            Self::Test => &[pipeline::TEST],
            Self::Doc => &[pipeline::DOC],
            Self::Deny => &[pipeline::DENY],
        }
    }

    /// A full run tolerates an optional tool that is not installed; a gate
    /// requested by name must actually run.
    fn missing_tool(self) -> MissingTool {
        match self {
            Self::Ci => MissingTool::Skip,
            _ => MissingTool::Fail,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let command = cli.command;
    match pipeline::run(&workspace_root(), command.steps(), command.missing_tool()) {
        Ok(report) if report.passed() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("xtask: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the xtask crate lives one level below the workspace root")
        .to_owned()
}

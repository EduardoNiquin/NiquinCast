//! Access to the Cargo executable that is running this tool.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, bail};
use serde::de::DeserializeOwned;

use crate::process;

/// A Cargo command that runs from the workspace `root`.
pub(crate) fn command(root: &Path) -> Command {
    // Cargo exports its own path to the processes it runs; reuse it so nested
    // invocations use the same toolchain.
    let program = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(program);
    command.current_dir(root);
    command
}

/// The arguments that have Cargo work on the packages `names`.
pub(crate) fn packages(names: &[String]) -> impl Iterator<Item = &str> {
    names.iter().flat_map(|name| ["--package", name])
}

/// What Cargo knows of the workspace at `root`, asked for with `arguments`.
pub(crate) fn metadata<T: DeserializeOwned>(root: &Path, arguments: &[&str]) -> anyhow::Result<T> {
    let output = process::answer(
        command(root)
            .args(["metadata", "--format-version", "1", "--locked"])
            .args(arguments),
    )
    .context("could not run `cargo metadata`")?;
    if !output.status.success() {
        bail!(
            "`cargo metadata` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    serde_json::from_slice(&output.stdout).context("could not parse `cargo metadata`")
}

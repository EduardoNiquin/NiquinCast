//! Access to the Cargo executable that is running this tool.

use std::path::Path;
use std::process::Command;

/// A Cargo command that runs from the workspace `root`.
pub(crate) fn command(root: &Path) -> Command {
    // Cargo exports its own path to the processes it runs; reuse it so nested
    // invocations use the same toolchain.
    let program = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(program);
    command.current_dir(root);
    command
}

//! The RPM for Fedora, which `packaging/linux/niquincast.spec` describes.

use std::process::Command;

use crate::licences::Work;
use crate::package::Parts;

/// What the programs are built for.
pub(crate) const TARGET: &str = "x86_64-unknown-linux-gnu";
/// What the name of an installer ends in.
pub(crate) const EXTENSION: &str = "rpm";

const SPEC: &str = "packaging/linux/niquincast.spec";

/// What is built into the programs besides crates: nothing. The other
/// libraries are those of the system.
#[allow(
    clippy::unnecessary_wraps,
    reason = "that of Windows reads files, which may fail"
)]
pub(crate) fn built_in() -> anyhow::Result<Vec<Work>> {
    Ok(Vec::new())
}

/// The command that makes the installer from `parts`.
#[allow(
    clippy::unnecessary_wraps,
    reason = "that of Windows looks for a library, which may be missing"
)]
pub(crate) fn command(parts: &Parts) -> anyhow::Result<Command> {
    let path = |path: &std::path::Path| path.display().to_string();
    let mut command = Command::new("rpmbuild");
    command.arg("-bb");
    for (name, value) in [
        ("_topdir", path(&parts.output.join("rpmbuild"))),
        ("_rpmdir", path(&parts.output)),
        // Not in a directory for each architecture, as there is but one.
        (
            "_rpmfilename",
            "%%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm".to_owned(),
        ),
        ("workspace", path(&parts.workspace)),
        ("programs", path(&parts.programs)),
        ("licences", path(&parts.licences)),
        ("cast_version", parts.version.to_owned()),
    ] {
        command.args(["--define", &format!("{name} {value}")]);
    }
    command.arg(parts.workspace.join(SPEC));
    Ok(command)
}

//! The MSI for Windows, which `packaging/windows/niquincast.wxs` describes.
//! `WiX` makes it.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context;

use crate::licences::Work;
use crate::package::Parts;
use crate::process;

/// What the programs are built for.
pub(crate) const TARGET: &str = "x86_64-pc-windows-msvc";
/// What the name of an installer ends in.
pub(crate) const EXTENSION: &str = "msi";

const SOURCE: &str = "packaging/windows/niquincast.wxs";

/// The variables that say where vcpkg is and which of its builds is used, as
/// the build of the programs reads them.
const VCPKG: &str = "VCPKG_ROOT";
const TRIPLET: &str = "VCPKGRS_TRIPLET";
const USUAL_TRIPLET: &str = "x64-windows-static-md";

/// The library that every program built with Microsoft's compiler needs, and
/// that Windows does not bring. Visual Studio has it to be given away.
const RUNTIME: &str = r"VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\vcruntime140.dll";
/// Finds what belongs to Visual Studio, and is always there itself.
const FINDER: &str = r"Microsoft Visual Studio\Installer\vswhere.exe";

/// What is built into the programs besides crates. SDL and Opus are not among
/// it, because each comes inside a crate, with its licence.
pub(crate) fn built_in() -> anyhow::Result<Vec<Work>> {
    let vcpkg = std::env::var_os(VCPKG).with_context(|| format!("{VCPKG} is not set"))?;
    let triplet = std::env::var(TRIPLET).unwrap_or_else(|_| USUAL_TRIPLET.to_owned());
    let licence = PathBuf::from(vcpkg)
        .join("installed")
        .join(triplet)
        .join(r"share\ffmpeg\copyright");
    let text = std::fs::read_to_string(&licence)
        .with_context(|| format!("could not read `{}`", licence.display()))?;
    Ok(vec![Work {
        name: "FFmpeg (libavcodec, libavutil, libswresample)".to_owned(),
        licence: "LGPL-2.1-or-later".to_owned(),
        origin: "https://ffmpeg.org, built as `.github/actions/windows-ffmpeg` in the source of \
                 NiquinCast says, with which anyone can build the programs with another one"
            .to_owned(),
        texts: vec![text],
    }])
}

/// The command that makes the installer from `parts`.
pub(crate) fn command(parts: &Parts) -> anyhow::Result<Command> {
    let name = format!("NiquinCast-{}-x64.{EXTENSION}", parts.version);
    let mut command = Command::new("wix");
    command
        .arg("build")
        .args(["-arch", "x64", "-pdbtype", "none"])
        .arg("-out")
        .arg(parts.output.join(name));
    for (name, value) in [
        ("Version", Path::new(parts.version)),
        ("Workspace", &parts.workspace),
        ("Programs", &parts.programs),
        ("Licences", &parts.licences),
        ("Runtime", &runtime()?),
    ] {
        command.arg("-d").arg(format!("{name}={}", value.display()));
    }
    command.arg(parts.workspace.join(SOURCE));
    Ok(command)
}

/// Where the runtime library is, the newest if there are several.
fn runtime() -> anyhow::Result<PathBuf> {
    let programs = std::env::var_os("ProgramFiles(x86)").context("this is no 64-bit Windows")?;
    let finder = PathBuf::from(programs).join(FINDER);
    let found =
        process::answer(Command::new(finder).args(["-latest", "-products", "*", "-find", RUNTIME]))
            .context("could not ask where Visual Studio is")?;
    let found = String::from_utf8_lossy(&found.stdout);
    let newest = found.lines().max();
    newest
        .map(PathBuf::from)
        .with_context(|| format!("Visual Studio has no `{RUNTIME}`"))
}

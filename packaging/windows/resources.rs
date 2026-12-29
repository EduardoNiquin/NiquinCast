//! The build script of the three programs that a user installs: puts into each
//! of them, for Windows, its icon, its version and the name that the system
//! shows of it, as in the question of the firewall. See ADR 0071.

#![allow(
    clippy::print_stdout,
    reason = "it is how a build script speaks to Cargo"
)]

use std::{env, io};

/// From the directory of an app, where Cargo runs this.
const ICON: &str = "../../packaging/icon/niquincast.ico";

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed={ICON}");
    // Only the tools of Windows make resources. To look a program over for
    // Windows on another system, nobody needs them.
    if variable("CARGO_CFG_TARGET_OS") != "windows" || !variable("HOST").contains("windows") {
        return Ok(());
    }
    let name = match variable("CARGO_PKG_NAME").as_str() {
        "cast-host" => "NiquinCast host",
        "cast-client" => "NiquinCast client",
        _ => "NiquinCast",
    };
    // The version is that of the package.
    winresource::WindowsResource::new()
        .set_icon(ICON)
        .set("ProductName", "NiquinCast")
        .set("FileDescription", name)
        .compile()
}

/// A variable that Cargo sets for every build script.
fn variable(name: &str) -> String {
    env::var(name).unwrap_or_default()
}

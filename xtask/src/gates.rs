//! The quality gates.
//!
//! The time each may take leaves room for a first build on a slow machine,
//! where the libraries that Windows has no place for are built from source.
//! It is there to end a gate that hangs, not to judge one that is slow.

use std::path::Path;
use std::time::Duration;

use crate::architecture::layers_with_features;
use crate::pipeline::{Action, Need, Step};
use crate::{architecture, cargo, process};

/// How much memory tests may take, with the build before them. One that
/// allocated without end took the whole machine down twice.
pub(crate) const MEMORY_LIMIT: u64 = 8 << 30;

/// Every gate, cheapest first.
pub(crate) fn all() -> Vec<Step> {
    vec![fmt(), arch(), lint(), bare(), test(), doc(), deny()]
}

pub(crate) fn fmt() -> Step {
    Step {
        name: "fmt",
        time_limit: Duration::from_mins(2),
        memory_limit: None,
        need: None,
        action: cargo_with(&["fmt", "--all", "--check"]),
    }
}

pub(crate) fn arch() -> Step {
    Step {
        name: "arch",
        time_limit: Duration::from_mins(2),
        memory_limit: None,
        need: None,
        action: Action::Check(architecture::check),
    }
}

pub(crate) fn lint() -> Step {
    Step {
        name: "lint",
        time_limit: Duration::from_mins(20),
        memory_limit: None,
        need: None,
        action: cargo_with(&[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--locked",
            "--",
            "-D",
            "warnings",
        ]),
    }
}

/// The layers as they are when no app has chosen a backend of theirs. The
/// rest of the workspace has nothing to leave out, and an app would turn the
/// features on again.
///
/// With what `lint` has checked by then, this is five small crates.
pub(crate) fn bare() -> Step {
    Step {
        name: "bare",
        time_limit: Duration::from_mins(10),
        memory_limit: None,
        need: None,
        action: Action::Run(Box::new(|root| {
            let mut command = cargo::command(root);
            command
                .args(["clippy", "--all-targets", "--no-default-features"])
                .args(cargo::packages(&layers_with_features(root)?))
                .args(["--locked", "--", "-D", "warnings"]);
            Ok(command)
        })),
    }
}

pub(crate) fn test() -> Step {
    Step {
        name: "test",
        time_limit: Duration::from_mins(20),
        memory_limit: Some(MEMORY_LIMIT),
        need: None,
        action: cargo_with(&[
            "test",
            "--workspace",
            "--all-features",
            "--locked",
            // Every failing test of the workspace is reported, not only
            // those of the first crate that has one.
            "--no-fail-fast",
        ]),
    }
}

pub(crate) fn doc() -> Step {
    Step {
        name: "doc",
        time_limit: Duration::from_mins(10),
        memory_limit: None,
        need: None,
        action: Action::Run(Box::new(|root| {
            let mut command = cargo::command(root);
            command
                .args(["doc", "--workspace", "--all-features", "--no-deps"])
                // Most of the code is private; its documentation is checked too.
                .args(["--document-private-items", "--locked"])
                .env("RUSTDOCFLAGS", "-D warnings");
            Ok(command)
        })),
    }
}

pub(crate) fn deny() -> Step {
    Step {
        name: "deny",
        // It fetches the advisories.
        time_limit: Duration::from_mins(5),
        memory_limit: None,
        need: Some(Need {
            is_met: |root| {
                process::answer(cargo::command(root).args(["deny", "--version"]))
                    .is_ok_and(|output| output.status.success())
            },
            missing: "cargo-deny is not installed",
        }),
        action: cargo_with(&["deny", "check"]),
    }
}

/// Runs Cargo with `args`.
fn cargo_with(args: &'static [&'static str]) -> Action {
    Action::Run(Box::new(move |root: &Path| {
        let mut command = cargo::command(root);
        command.args(args);
        Ok(command)
    }))
}

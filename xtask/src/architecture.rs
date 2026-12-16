//! Checks the workspace against the rules in `docs/architecture.md`.
//!
//! Every workspace package has a role, given by its directory and name, and a
//! role decides which other packages it may depend on. Development
//! dependencies are exempt: they never reach a shipped binary. What the
//! dependencies cannot show is checked in the sources themselves.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Deserialize;

/// Crates every other crate may build on, in dependency order.
const FOUNDATION_CRATES: [&str; 2] = ["cast-core", "cast-frame"];
/// Crates allowed to wire layers together.
const ASSEMBLER_CRATES: [&str; 1] = ["cast-session"];
/// Crates only binaries may use: a library returns typed errors.
const BINARY_ONLY_CRATES: [&str; 1] = ["anyhow"];

const LIBRARY_DIRECTORY: &str = "crates";
const APP_DIRECTORY: &str = "apps";
const TOOL_DIRECTORY: &str = "xtask";

const DEVELOPMENT_KIND: &str = "dev";

/// What a package is for, which decides what it may depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Shared by everything; depends on nothing above itself.
    Foundation,
    /// One pipeline stage; depends only on foundation crates.
    Layer,
    /// Wires layers together.
    Assembler,
    /// A binary; chooses backends and runs pipelines.
    App,
    /// Workspace automation; independent of the product.
    Tool,
}

impl Role {
    fn may_depend_on(self, dependency: Self) -> bool {
        match self {
            Self::Foundation | Self::Layer => dependency == Self::Foundation,
            Self::Assembler => matches!(dependency, Self::Foundation | Self::Layer),
            Self::App => matches!(dependency, Self::Foundation | Self::Layer | Self::Assembler),
            Self::Tool => false,
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Foundation => "foundation crate",
            Self::Layer => "layer crate",
            Self::Assembler => "assembler crate",
            Self::App => "app",
            Self::Tool => "tool",
        })
    }
}

/// A workspace package reduced to what the rules need.
#[derive(Debug)]
struct Package {
    name: String,
    role: Role,
    /// What it depends on outside of tests.
    dependencies: Vec<Dependency>,
}

/// One dependency of a package.
#[derive(Debug)]
struct Dependency {
    name: String,
    /// The features of the dependency that the package turns on.
    features: Vec<String>,
}

/// Returns one line per broken rule in the workspace at `root`.
pub(crate) fn check(root: &Path) -> anyhow::Result<Vec<String>> {
    let output = crate::cargo::command(root)
        .args(["metadata", "--no-deps", "--format-version", "1", "--locked"])
        .output()
        .context("could not run `cargo metadata`")?;
    if !output.status.success() {
        bail!(
            "`cargo metadata` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let metadata: Metadata =
        serde_json::from_slice(&output.stdout).context("could not parse `cargo metadata`")?;
    let mut problems = violations(&packages(root, metadata)?);
    problems.extend(crate::sources::check(root, &ASSEMBLER_CRATES)?);
    Ok(problems)
}

fn violations(packages: &[Package]) -> Vec<String> {
    let find = |name: &str| packages.iter().find(|package| package.name == name);

    let mut violations = Vec::new();
    for package in packages {
        let is_binary = matches!(package.role, Role::App | Role::Tool);
        for Dependency { name, features } in &package.dependencies {
            if let Some(dependency) = find(name) {
                if !allows(package, dependency) {
                    violations.push(format!(
                        "`{}` ({}) must not depend on `{}` ({})",
                        package.name, package.role, dependency.name, dependency.role
                    ));
                }
                // The features of a layer are its backends, and choosing
                // backends is what apps are for.
                if dependency.role == Role::Layer && package.role != Role::App {
                    for feature in features {
                        violations.push(format!(
                            "`{}` ({}) must not turn on `{feature}` of `{}`: only apps choose backends",
                            package.name, package.role, dependency.name
                        ));
                    }
                }
            } else if !is_binary && BINARY_ONLY_CRATES.contains(&name.as_str()) {
                violations.push(format!(
                    "`{}` ({}) must not depend on `{name}`: only binaries may",
                    package.name, package.role
                ));
            }
        }
    }
    violations
}

fn allows(package: &Package, dependency: &Package) -> bool {
    if !package.role.may_depend_on(dependency.role) {
        return false;
    }
    // Foundation crates are ordered: each may use only the ones listed before it.
    let rank = |name: &str| {
        FOUNDATION_CRATES
            .iter()
            .position(|foundation| *foundation == name)
    };
    package.role != Role::Foundation || rank(&dependency.name) < rank(&package.name)
}

fn packages(root: &Path, metadata: Metadata) -> anyhow::Result<Vec<Package>> {
    metadata
        .packages
        .into_iter()
        .map(|package| {
            let role = role(root, &package)?;
            let dependencies = package
                .dependencies
                .into_iter()
                .filter(|dependency| dependency.kind.as_deref() != Some(DEVELOPMENT_KIND))
                .map(|dependency| Dependency {
                    name: dependency.name,
                    features: dependency.features,
                })
                .collect();
            Ok(Package {
                name: package.name,
                role,
                dependencies,
            })
        })
        .collect()
}

fn role(root: &Path, package: &MetadataPackage) -> anyhow::Result<Role> {
    let location = package.manifest_path.strip_prefix(root).with_context(|| {
        format!(
            "`{}` is outside the workspace root",
            package.manifest_path.display()
        )
    })?;
    let directory = location
        .iter()
        .next()
        .and_then(|component| component.to_str());

    match directory {
        Some(LIBRARY_DIRECTORY) if FOUNDATION_CRATES.contains(&package.name.as_str()) => {
            Ok(Role::Foundation)
        }
        Some(LIBRARY_DIRECTORY) if ASSEMBLER_CRATES.contains(&package.name.as_str()) => {
            Ok(Role::Assembler)
        }
        Some(LIBRARY_DIRECTORY) => Ok(Role::Layer),
        Some(APP_DIRECTORY) => Ok(Role::App),
        Some(TOOL_DIRECTORY) => Ok(Role::Tool),
        _ => bail!(
            "`{}` lives in `{}`, which is not a known workspace directory",
            package.name,
            location.display()
        ),
    }
}

/// The parts of `cargo metadata` the rules need.
#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
}

#[derive(Debug, Deserialize)]
struct MetadataPackage {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<MetadataDependency>,
}

#[derive(Debug, Deserialize)]
struct MetadataDependency {
    name: String,
    /// `None` for normal dependencies, otherwise `dev` or `build`.
    kind: Option<String>,
    features: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, role: Role, dependencies: &[&str]) -> Package {
        let dependencies = dependencies
            .iter()
            .map(|name| Dependency {
                name: (*name).to_owned(),
                features: Vec::new(),
            })
            .collect();
        Package {
            name: name.to_owned(),
            role,
            dependencies,
        }
    }

    /// Makes `package` turn on `feature` of its dependency `on`.
    fn with_feature(mut package: Package, on: &str, feature: &str) -> Package {
        for dependency in &mut package.dependencies {
            if dependency.name == on {
                dependency.features.push(feature.to_owned());
            }
        }
        package
    }

    fn workspace(extra: Package) -> Vec<Package> {
        vec![
            package("cast-core", Role::Foundation, &[]),
            package("cast-frame", Role::Foundation, &["cast-core"]),
            package("cast-capture", Role::Layer, &["cast-core", "cast-frame"]),
            package("cast-codec", Role::Layer, &["cast-frame"]),
            package(
                "cast-session",
                Role::Assembler,
                &["cast-core", "cast-capture", "cast-codec"],
            ),
            package(
                "cast-host",
                Role::App,
                &["cast-core", "cast-capture", "cast-session"],
            ),
            package("xtask", Role::Tool, &[]),
            extra,
        ]
    }

    #[test]
    fn a_workspace_that_follows_the_rules_has_no_violations() {
        let packages = workspace(package("cast-client", Role::App, &["cast-session"]));

        assert_eq!(violations(&packages), Vec::<String>::new());
    }

    #[test]
    fn dependencies_outside_the_workspace_are_ignored() {
        let packages = workspace(package(
            "cast-render",
            Role::Layer,
            &["thiserror", "tracing"],
        ));

        assert_eq!(violations(&packages), Vec::<String>::new());
    }

    #[test]
    fn only_binaries_may_use_untyped_errors() {
        let mut packages = workspace(package("cast-client", Role::App, &["anyhow"]));
        packages[6] = package("xtask", Role::Tool, &["anyhow"]);
        assert_eq!(violations(&packages), Vec::<String>::new());

        packages.push(package("cast-render", Role::Layer, &["anyhow"]));
        assert_eq!(
            violations(&packages),
            ["`cast-render` (layer crate) must not depend on `anyhow`: only binaries may"]
        );
    }

    #[test]
    fn a_layer_must_not_depend_on_another_layer() {
        let packages = workspace(package("cast-render", Role::Layer, &["cast-codec"]));

        assert_eq!(
            violations(&packages),
            ["`cast-render` (layer crate) must not depend on `cast-codec` (layer crate)"]
        );
    }

    #[test]
    fn a_layer_must_not_depend_on_the_assembler() {
        let packages = workspace(package("cast-render", Role::Layer, &["cast-session"]));

        assert_eq!(violations(&packages).len(), 1);
    }

    #[test]
    fn only_apps_turn_on_the_backends_of_a_layer() {
        let client = package("cast-client", Role::App, &["cast-codec", "cast-session"]);
        let mut packages = workspace(with_feature(client, "cast-codec", "ffmpeg"));
        assert_eq!(violations(&packages), Vec::<String>::new());

        let session = package(
            "cast-session",
            Role::Assembler,
            &["cast-core", "cast-codec"],
        );
        packages[4] = with_feature(session, "cast-codec", "ffmpeg");
        assert_eq!(
            violations(&packages),
            [
                "`cast-session` (assembler crate) must not turn on `ffmpeg` of `cast-codec`: \
              only apps choose backends"
            ]
        );
    }

    #[test]
    fn foundation_crates_depend_only_on_earlier_foundation_crates() {
        let mut packages = workspace(package("cast-client", Role::App, &[]));
        packages[0] = package("cast-core", Role::Foundation, &["cast-frame"]);

        assert_eq!(
            violations(&packages),
            ["`cast-core` (foundation crate) must not depend on `cast-frame` (foundation crate)"]
        );
    }

    #[test]
    fn nothing_may_depend_on_an_app_or_on_the_tool() {
        let packages = workspace(package("cast-client", Role::App, &["cast-host", "xtask"]));

        assert_eq!(violations(&packages).len(), 2);
    }

    #[test]
    fn the_tool_stays_independent_of_the_product() {
        let mut packages = workspace(package("cast-client", Role::App, &[]));
        packages[6] = package("xtask", Role::Tool, &["cast-core"]);

        assert_eq!(violations(&packages).len(), 1);
    }
}

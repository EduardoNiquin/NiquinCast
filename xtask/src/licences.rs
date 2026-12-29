//! The licences of what is built into the programs that a user installs: most
//! of them ask to be given along.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;

use crate::backend::installer;
use crate::cargo;

/// What the names of files begin with that say under which terms a work is.
const LICENCE_FILES: [&str; 6] = [
    "license",
    "licence",
    "copying",
    "copyright",
    "notice",
    "unlicense",
];
/// The licence of the letters of the interface, relative to the workspace root.
const LETTERS: &str = "apps/cast-interface/fonts/OFL.txt";

const INTRODUCTION: &str = "\
The programs of NiquinCast are under the licence in the file LICENSE. These
works of others are built into them, or took part in building them, each under
the licence that is named with it. Where that leaves a choice, it is taken as
MIT, or else as Apache-2.0. The standard library of Rust is among them too, under
MIT OR Apache-2.0: https://github.com/rust-lang/rust.

The texts of the licences follow, each with the works that bring it. A work
without a text of its own is under the text that others bring of the same
licence, and its authors are named in this list.
";

/// Something of others that the programs have inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Work {
    /// Its name and version.
    pub(crate) name: String,
    /// Its licence by its short name, as `MIT OR Apache-2.0`.
    pub(crate) licence: String,
    /// Where it comes from, or from whom.
    pub(crate) origin: String,
    /// The texts it brings.
    pub(crate) texts: Vec<String>,
}

/// The licences of what is built into the programs of `apps`, for a person to
/// read.
pub(crate) fn of(root: &Path, apps: &[&str]) -> anyhow::Result<String> {
    let metadata = cargo::metadata(root, &["--filter-platform", installer::TARGET])?;
    let mut works = built_into(apps, metadata)?;
    works.extend(installer::built_in()?);
    works.push(Work {
        name: "Noto Sans".to_owned(),
        licence: "OFL-1.1".to_owned(),
        origin: "https://notofonts.github.io".to_owned(),
        texts: vec![read(&root.join(LETTERS))?],
    });
    Ok(written(&works))
}

/// The crates of others that the programs of `apps` are built from, by name.
fn built_into(apps: &[&str], metadata: Metadata) -> anyhow::Result<Vec<Work>> {
    let mut needs: HashMap<String, Vec<String>> = metadata
        .resolve
        .nodes
        .into_iter()
        .map(|node| (node.id.clone(), node.needs()))
        .collect();
    let mut pending: Vec<String> = metadata
        .packages
        .iter()
        .filter(|package| apps.contains(&package.name.as_str()))
        .map(|package| package.id.clone())
        .collect();
    let mut found = HashSet::new();
    while let Some(id) = pending.pop() {
        pending.extend(needs.remove(&id).unwrap_or_default());
        found.insert(id);
    }

    let mut packages = metadata.packages;
    // Our own come from no registry.
    packages.retain(|package| package.source.is_some() && found.contains(&package.id));
    packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    packages.into_iter().map(Work::try_from).collect()
}

/// `works` in words: a list of them, and each text once with whose it is.
fn written(works: &[Work]) -> String {
    let mut document = INTRODUCTION.to_owned();
    let mut texts: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    document.push('\n');
    for work in works {
        let Work {
            name,
            licence,
            origin,
            texts: own,
        } = work;
        // Writing to a string does not fail.
        let _ = writeln!(document, "- {name}: {licence}. {origin}");
        for text in own {
            texts.entry(text).or_default().push(name);
        }
    }
    for (text, whose) in texts {
        let line = "=".repeat(78);
        let whose = whose.join(", ");
        let _ = write!(document, "\n{line}\n{whose}\n{line}\n\n{text}\n");
    }
    document
}

/// The text of `file`, the same whatever system it was written on.
fn read(file: &Path) -> anyhow::Result<String> {
    let text =
        std::fs::read(file).with_context(|| format!("could not read `{}`", file.display()))?;
    let text = String::from_utf8_lossy(&text).replace("\r\n", "\n");
    Ok(text.trim_matches('\n').to_owned())
}

/// The licence texts anywhere below `directory`, because a crate may carry the
/// library of somebody else inside.
fn texts_below(directory: &Path) -> anyhow::Result<Vec<String>> {
    let mut files = Vec::new();
    let mut pending = vec![directory.to_owned()];
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(&directory)
            .with_context(|| format!("could not list `{}`", directory.display()))?;
        for entry in entries {
            let entry =
                entry.with_context(|| format!("could not list `{}`", directory.display()))?;
            // Of the entry itself: a link leads to what is found anyway.
            let kind = entry
                .file_type()
                .with_context(|| format!("could not look at `{}`", entry.path().display()))?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() && is_a_licence(&entry.path()) {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    let mut texts = files
        .iter()
        .map(|file| read(file))
        .collect::<anyhow::Result<Vec<_>>>()?;
    // Some bring the same one twice.
    texts.sort();
    texts.dedup();
    Ok(texts)
}

fn is_a_licence(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let name = name.to_lowercase();
    // Code may be called so as well.
    let is_code = file.extension().is_some_and(|e| e == "rs" || e == "html");
    !is_code && LICENCE_FILES.iter().any(|begin| name.starts_with(begin))
}

/// The parts of `cargo metadata` that say what is built into what.
#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Debug, Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    license: Option<String>,
    authors: Vec<String>,
    repository: Option<String>,
    /// The registry it comes from. None for what is in the workspace.
    source: Option<String>,
    manifest_path: PathBuf,
}

#[derive(Debug, Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

/// A package, and what it needs with the features that are turned on.
#[derive(Debug, Deserialize)]
struct Node {
    id: String,
    deps: Vec<Need>,
}

#[derive(Debug, Deserialize)]
struct Need {
    pkg: String,
    dep_kinds: Vec<Kind>,
}

#[derive(Debug, Deserialize)]
struct Kind {
    /// None for what is built into the package, otherwise `dev` or `build`.
    kind: Option<String>,
}

impl Node {
    /// What is built into it.
    fn needs(self) -> Vec<String> {
        let built_in = |need: &Need| need.dep_kinds.iter().any(|kind| kind.kind.is_none());
        self.deps
            .into_iter()
            .filter(built_in)
            .map(|need| need.pkg)
            .collect()
    }
}

impl TryFrom<Package> for Work {
    type Error = anyhow::Error;

    fn try_from(package: Package) -> anyhow::Result<Self> {
        let directory = package.manifest_path.parent();
        let texts = texts_below(directory.context("a manifest is in a directory")?)?;
        let mut origin = Vec::from_iter(package.repository);
        if texts.is_empty() && !package.authors.is_empty() {
            origin.push(format!("By {}", package.authors.join(", ")));
        }
        Ok(Self {
            name: format!("{} {}", package.name, package.version),
            licence: package.license.context("a crate names no licence")?,
            origin: origin.join(". "),
            texts,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// A crate as `cargo metadata` tells of it, whose files are in a directory
    /// of its name below `root`.
    fn package(root: &Path, name: &str, source: Option<&str>) -> Value {
        std::fs::create_dir_all(root.join(name)).unwrap();
        json!({
            "id": name,
            "name": name,
            "version": "1.0.0",
            "license": "MIT",
            "authors": ["Somebody"],
            "repository": format!("https://example.com/{name}"),
            "source": source,
            "manifest_path": root.join(name).join("Cargo.toml"),
        })
    }

    fn need(name: &str, kind: Option<&str>) -> Value {
        json!({ "pkg": name, "dep_kinds": [{ "kind": kind }] })
    }

    #[test]
    fn what_is_built_into_a_program_is_found_however_deep_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let registry = Some("registry");
        let metadata = json!({
            "packages": [
                package(root, "zeta", registry),
                package(root, "app", None),
                package(root, "other-app", None),
                package(root, "alpha", registry),
                package(root, "tested-with", registry),
                package(root, "built-with", registry),
                package(root, "of-the-other", registry),
            ],
            "resolve": { "nodes": [
                { "id": "app", "deps": [
                    need("zeta", None),
                    need("tested-with", Some("dev")),
                    need("built-with", Some("build")),
                ] },
                { "id": "zeta", "deps": [need("alpha", None)] },
                { "id": "other-app", "deps": [need("of-the-other", None)] },
            ] },
        });

        let works = built_into(&["app"], serde_json::from_value(metadata).unwrap()).unwrap();

        let names: Vec<_> = works.iter().map(|work| work.name.as_str()).collect();
        assert_eq!(names, ["alpha 1.0.0", "zeta 1.0.0"]);
    }

    #[test]
    fn a_crate_brings_its_texts_and_those_of_what_it_carries_or_names_its_authors() {
        let root = tempfile::tempdir().unwrap();
        let work = |name: &str| {
            let package = package(root.path(), name, Some("registry"));
            let package: Package = serde_json::from_value(package).unwrap();
            Work::try_from(package).unwrap()
        };
        let carried = root.path().join("carrier/library");
        std::fs::create_dir_all(&carried).unwrap();
        for (file, text) in [
            ("../LICENSE-MIT", "one\r\ntext\r\n"),
            ("COPYING", "another"),
            ("license.rs", "fn code() {}"),
            ("README", "words"),
        ] {
            std::fs::write(carried.join(file), text).unwrap();
        }

        assert_eq!(work("carrier").texts, ["another", "one\ntext"]);
        assert_eq!(work("carrier").origin, "https://example.com/carrier");
        assert_eq!(
            work("silent").origin,
            "https://example.com/silent. By Somebody"
        );
    }

    #[test]
    fn a_text_that_many_share_is_written_once_with_the_names_of_all() {
        let work = |name: &str, text: &str| Work {
            name: name.to_owned(),
            licence: "MIT".to_owned(),
            origin: "somewhere".to_owned(),
            texts: vec![text.to_owned()],
        };
        let works = [
            work("first 1", "shared"),
            work("second 2", "its own"),
            work("third 3", "shared"),
        ];

        let document = written(&works);

        assert_eq!(document.matches("\nshared\n").count(), 1);
        assert!(document.contains("\nfirst 1, third 3\n"));
        assert!(document.contains("\n- second 2: MIT. somewhere\n"));
    }
}

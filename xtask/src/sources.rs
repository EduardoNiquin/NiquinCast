//! Checks the source files against the rules of `docs/architecture.md` that
//! the dependencies between crates cannot show.

use std::path::{Path, PathBuf};

use anyhow::Context;

/// Directories whose sources make up the product.
const PRODUCT_DIRECTORIES: [&str; 2] = ["crates", "apps"];
/// Directory of a crate that holds its backends: the only home of code that
/// depends on the platform.
const BACKEND_DIRECTORY: &str = "backend";
const SOURCE_DIRECTORY: &str = "src";
const SOURCE_EXTENSION: &str = "rs";

/// Conditions that always name a platform.
const PLATFORM_CONDITIONS: [&str; 2] = ["target_os", "target_family"];
/// Platform families, which name a platform inside a condition or a path.
const PLATFORM_FAMILIES: [&str; 2] = ["unix", "windows"];

/// Returns one line per broken rule in the sources of the workspace at
/// `root`. The crates named in `assemblers` wire layers together.
pub(crate) fn check(root: &Path, assemblers: &[&str]) -> anyhow::Result<Vec<String>> {
    let mut problems = Vec::new();
    for_each_source(root, |location, text| {
        problems.extend(problems_in(location, text, assemblers));
    })?;
    Ok(problems)
}

/// A test that runs only when it is asked for.
#[derive(Debug)]
pub(crate) struct IgnoredTest {
    /// Its file, as a path relative to the workspace root.
    pub(crate) location: PathBuf,
    /// The line that has it ignored.
    pub(crate) line: usize,
    /// Its name as its test program knows it: the path from the root of the
    /// crate.
    pub(crate) name: String,
}

/// Every ignored test of the product in the workspace at `root`.
pub(crate) fn ignored_tests(root: &Path) -> anyhow::Result<Vec<IgnoredTest>> {
    let mut tests = Vec::new();
    for_each_source(root, |location, text| {
        tests.extend(ignored_tests_in(location, text));
    })?;
    Ok(tests)
}

/// Calls `look` with every source file of the product in the workspace at
/// `root`: its path relative to the root, and its content.
fn for_each_source(root: &Path, mut look: impl FnMut(&Path, &str)) -> anyhow::Result<()> {
    for directory in PRODUCT_DIRECTORIES {
        for file in source_files(&root.join(directory))? {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("could not read `{}`", file.display()))?;
            look(file.strip_prefix(root).unwrap_or(&file), &text);
        }
    }
    Ok(())
}

/// The ignored tests of the source file at `location`, a path relative to
/// the workspace root, whose content is `text`.
fn ignored_tests_in(location: &Path, text: &str) -> Vec<IgnoredTest> {
    // `crates/<crate>/src/a/b.rs` is the module `a::b`, and so is
    // `crates/<crate>/src/a/b/mod.rs`.
    let mut modules: Vec<String> = location
        .with_extension("")
        .iter()
        .skip(3)
        .map(|part| part.to_string_lossy().into_owned())
        .collect();
    modules.pop_if(|file| matches!(file.as_str(), "mod" | "lib" | "main"));

    let mut tests = Vec::new();
    let mut inner = None;
    let mut ignored_at = None;
    for (number, line) in text.lines().enumerate() {
        if let Some(module) = module_opened_by(line) {
            inner = Some(module);
        } else if line.trim_start().starts_with("#[ignore") {
            ignored_at = Some(number + 1);
        } else if let Some((_, function)) = line.split_once("fn ")
            && let Some(ignored_at) = ignored_at.take()
        {
            let function = function.split('(').next().unwrap_or(function);
            let path = modules.iter().map(String::as_str).chain(inner);
            let name: Vec<&str> = path.chain([function]).collect();
            tests.push(IgnoredTest {
                location: location.to_owned(),
                line: ignored_at,
                name: name.join("::"),
            });
        }
    }
    tests
}

/// The name of the module that `line` opens at the root of its file.
fn module_opened_by(line: &str) -> Option<&str> {
    let (visibility, module) = line.strip_suffix(" {")?.split_once("mod ")?;
    (visibility.is_empty() || visibility.starts_with("pub")).then_some(module)
}

/// The rules broken by the source file at `location`, a path relative to the
/// workspace root, whose content is `text`.
fn problems_in(location: &Path, text: &str, assemblers: &[&str]) -> Vec<String> {
    // `crates/<crate>/src/backend/...`: a directory of that name anywhere
    // else, in an app for instance, is no home for platform code.
    let mut components = location.iter();
    let in_backend = components
        .next()
        .is_some_and(|c| c == PRODUCT_DIRECTORIES[0])
        && components.nth(1).is_some_and(|c| c == SOURCE_DIRECTORY)
        && components.next().is_some_and(|c| c == BACKEND_DIRECTORY);
    let wires_layers = assemblers.iter().any(|assembler| {
        let sources: PathBuf = [PRODUCT_DIRECTORIES[0], assembler, SOURCE_DIRECTORY]
            .iter()
            .collect();
        location.starts_with(sources)
    });

    let mut problems = Vec::new();
    let mut report = |line: usize, rule: &str| {
        problems.push(format!("{}:{}: {rule}", location.display(), line + 1));
    };
    for (number, line) in text.lines().enumerate() {
        if !in_backend && names_a_platform(line) {
            report(number, "only a `backend` module may name a platform");
        }
        if wires_layers && names_a_backend(line) {
            report(number, "only apps choose backends");
        }
    }
    problems
}

/// Whether `line` reaches into the `backend` module of a crate, however
/// the path is written: `a::backend::b`, `use a::backend;` or
/// `use a::{backend::b}`.
fn names_a_backend(line: &str) -> bool {
    line.contains("::backend") || line.contains("backend::")
}

fn names_a_platform(line: &str) -> bool {
    let family_in = |context: &str| {
        PLATFORM_FAMILIES
            .iter()
            .any(|family| line.contains(&context.replace("{}", family)))
    };
    PLATFORM_CONDITIONS
        .iter()
        .any(|condition| line.contains(condition))
        || (line.contains("cfg") && family_in("{}"))
        || family_in("::os::{}")
}

/// Every Rust source file below `directory`, in a stable order.
fn source_files(directory: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![directory.to_owned()];
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(&directory)
            .with_context(|| format!("could not list `{}`", directory.display()))?;
        for entry in entries {
            let path = entry
                .with_context(|| format!("could not list `{}`", directory.display()))?
                .path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == SOURCE_EXTENSION) {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSEMBLERS: [&str; 1] = ["cast-session"];

    fn problems(location: &str, text: &str) -> Vec<String> {
        problems_in(Path::new(location), text, &ASSEMBLERS)
    }

    #[test]
    fn ordinary_code_breaks_no_rule() {
        let text = "use crate::backend::raw;\n// Windows and Unix differ here.\nfn main() {}\n";

        assert_eq!(
            problems("crates/cast-codec/src/lib.rs", text),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_platform_is_named_only_inside_a_backend() {
        let text = "fn portable() {}\n#[cfg(target_os = \"linux\")]\nfn native() {}\n";

        assert_eq!(
            problems("crates/cast-capture/src/backend/pipewire.rs", text),
            Vec::<String>::new()
        );
        assert_eq!(
            problems("crates/cast-capture/src/lib.rs", text).len(),
            1,
            "the condition outside a backend must be reported"
        );
    }

    #[test]
    fn a_directory_called_backend_is_a_home_for_platform_code_only_in_a_crate() {
        let text = "#[cfg(target_os = \"linux\")]\nfn native() {}\n";

        for elsewhere in [
            "apps/cast-host/src/backend/screen.rs",
            "crates/cast-capture/tests/backend/screen.rs",
            "crates/cast-capture/src/portal/backend/screen.rs",
        ] {
            assert_eq!(problems(elsewhere, text).len(), 1, "missed `{elsewhere}`");
        }
    }

    #[test]
    fn every_way_of_naming_a_platform_is_recognized() {
        for line in [
            "#[cfg(unix)]",
            "#[cfg(not(windows))]",
            "if cfg!(target_family = \"unix\") {",
            "#[cfg_attr(windows, path = \"win.rs\")]",
            "use std::os::unix::fs::PermissionsExt;",
            "std::os::windows::io::AsRawHandle::as_raw_handle(&file);",
        ] {
            assert_eq!(
                problems("apps/cast-host/src/main.rs", line).len(),
                1,
                "missed `{line}`"
            );
        }
    }

    #[test]
    fn a_problem_says_where_it_is() {
        let text = "fn portable() {}\n#[cfg(unix)]\n";

        let problems = problems("crates/cast-core/src/paths.rs", text);

        let expected = Path::new("crates/cast-core/src/paths.rs")
            .display()
            .to_string();
        assert_eq!(
            problems,
            [format!(
                "{expected}:2: only a `backend` module may name a platform"
            )]
        );
    }

    #[test]
    fn an_ignored_test_is_found_by_the_name_its_program_gives_it() {
        let text = r#"
fn helper() {}

#[test]
#[ignore = "needs a card"]
fn a_card_encodes() {}

pub(crate) mod inner {
    #[test]
    fn a_plain_test() {}

    #[test]
    #[ignore = "needs a screen, \
                and time"]
    fn a_screen_is_seen() {}
}
"#;
        let found = |location: &str| -> Vec<(usize, String)> {
            ignored_tests_in(Path::new(location), text)
                .into_iter()
                .map(|test| (test.line, test.name))
                .collect()
        };

        assert_eq!(
            found("crates/cast-codec/src/backend/nvenc/tests.rs"),
            [
                (5, "backend::nvenc::tests::a_card_encodes".to_owned()),
                (
                    13,
                    "backend::nvenc::tests::inner::a_screen_is_seen".to_owned()
                ),
            ]
        );
        assert_eq!(
            found("crates/cast-codec/src/backend/mod.rs")[0].1,
            "backend::a_card_encodes"
        );
        assert_eq!(found("apps/cast-host/src/main.rs")[0].1, "a_card_encodes");
    }

    #[test]
    fn an_assembler_does_not_choose_backends() {
        let text = "use cast_transport::backend::loopback;\n";

        assert_eq!(problems("crates/cast-session/src/host.rs", text).len(), 1);
        for other_spelling in [
            "use cast_render::backend;",
            "use cast_render::{Renderer, backend::null::NullRenderer};",
        ] {
            assert_eq!(
                problems("crates/cast-session/src/client.rs", other_spelling).len(),
                1,
                "missed `{other_spelling}`"
            );
        }
        // Its tests, like the apps, must choose some.
        assert_eq!(
            problems("crates/cast-session/tests/loopback.rs", text),
            Vec::<String>::new()
        );
        assert_eq!(
            problems("apps/cast-host/src/main.rs", text),
            Vec::<String>::new()
        );
    }
}

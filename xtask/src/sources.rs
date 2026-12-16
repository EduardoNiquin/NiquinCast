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
    for directory in PRODUCT_DIRECTORIES {
        for file in source_files(&root.join(directory))? {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("could not read `{}`", file.display()))?;
            let location = file.strip_prefix(root).unwrap_or(&file);
            problems.extend(problems_in(location, &text, assemblers));
        }
    }
    Ok(problems)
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

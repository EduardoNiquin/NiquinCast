# Conventions

Formatting and most style rules are enforced by tools, not by this document.
`cargo xtask ci` runs all of them; CI runs the same command on Linux and
Windows.

## Tooling

| Concern | Tool | Configuration |
|---|---|---|
| Toolchain version | rustup | `rust-toolchain.toml` |
| Formatting | rustfmt | `rustfmt.toml` |
| Lints | Clippy (`all` + `pedantic`), rustc | `[workspace.lints]` in `Cargo.toml`, `clippy.toml` |
| Dependencies | cargo-deny | `deny.toml` |
| Automation | xtask | `xtask/` |

Warnings fail the build in `cargo xtask ci`. Silence a lint only at the
narrowest scope, with a comment explaining why.

## Code

- Follow the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/).
- Every public item has a doc comment. Fallible functions document `# Errors`.
- Libraries define their own error enum with `thiserror`. Binaries and `xtask`
  use `anyhow` and add context at the boundary.
- No `unwrap` outside tests. Use `expect` only for invariants, with a message
  that states the invariant.
- `unsafe` requires `#[allow(unsafe_code)]` on the module and a `// SAFETY:`
  comment on every block. Keep it inside `backend/` modules.
- Dependencies and their versions are declared once in
  `[workspace.dependencies]`; crates use `name.workspace = true`.
- Comments explain why, not what.

## Logging and metrics

- Use `tracing` macros with structured fields:
  `tracing::info!(frame = 42, "frame captured")`, not formatted strings.
- Levels: `error` for failures that stop an operation, `warn` for degraded but
  working, `info` for state changes and progress, `debug` for diagnosis,
  `trace` for per-frame detail.
- Record measurements with `cast_core::metrics`. Aggregate per-frame values
  before recording them.
- Console verbosity: `CAST_LOG` (default `info`). File verbosity:
  `CAST_LOG_FILE` (default `debug`). Both accept directives such as
  `info,cast_core=trace`.
- Log files are JSON lines, rotated daily, 14 files kept:
  - Linux: `~/.local/state/niquincast/logs/`
  - Windows: `%LOCALAPPDATA%\NiquinCast\data\logs\`

## Tests

- Unit tests live in a `tests` module next to the code. Tests that go through
  the public API live in the crate's `tests/` directory.
- `unwrap` is fine in tests. Files in `tests/` start with
  `#![allow(clippy::unwrap_used)]`, because Clippy exempts only `#[test]`
  functions and not their helpers.
- Test names state the expected behavior:
  `skipped_steps_do_not_fail_the_run`.
- Tests must pass without a GPU, a display or a network. Hardware paths are
  covered through the synthetic backends.
- A bug fix comes with a test that fails without it.

## Adding a crate

1. Create `crates/<name>/` with `Cargo.toml` inheriting `version`, `edition`,
   `rust-version`, `authors`, `repository` and `publish` from the workspace,
   plus `[lints] workspace = true`.
2. Start `src/lib.rs` with a `//!` comment stating the crate's single
   responsibility.
3. Add it to the table in `docs/architecture.md`, and to
   `[workspace.dependencies]` once another crate depends on it.
4. Check that it respects the dependency rules in `docs/architecture.md`.

## Git

- `main` always passes CI. Work happens on short-lived branches merged through
  pull requests.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/):
  `type(scope): summary`, with the crate or area as scope.
  Types: `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`,
  `chore`.
- Versions follow Semantic Versioning and are released as `vX.Y.Z` tags.

## Decision records

A decision that is not obvious from the code gets a short record in
`docs/adr/`, copied from `0000-template.md` and numbered sequentially. Records
are not edited after acceptance; a new record supersedes an old one.

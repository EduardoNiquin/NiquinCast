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
| Unused dependencies | Cargo, in the gate `lint` | `[workspace.lints.cargo]` in `Cargo.toml` |
| Architecture rules: dependencies, platform code, who names backends | `cargo xtask arch` | `xtask/src/architecture.rs`, `xtask/src/sources.rs` |
| Automation | xtask | `xtask/` |

Actions in `.github/` are pinned to a commit, with the tag it had in a
comment, and vcpkg to the commit in
`.github/actions/windows-ffmpeg/vcpkg-commit.txt`. Nothing moves them by
itself.

Warnings fail the build in `cargo xtask ci`. Silence a lint only at the
narrowest scope and always with a reason, which Clippy requires:
`#[allow(clippy::some_lint, reason = "...")]`.

## Code

- Follow the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/).
- Every public item has a doc comment. Fallible functions document `# Errors`.
- Libraries define their own error enum with `thiserror`. Binaries and `xtask`
  use `anyhow` and add context at the boundary.
- No `unwrap` outside tests. Use `expect` only for invariants, with a message
  that states the invariant.
- `unsafe` requires `#[allow(unsafe_code, reason = "...")]` on the smallest
  item that needs it, a function before a module, and a `// SAFETY:` comment
  on every block; Clippy rejects blocks without one. Keep it inside
  `backend/` modules.
- Dependencies and their versions are declared once in
  `[workspace.dependencies]`; crates use `name.workspace = true`.
- Comments explain why, not what.
- Do not add a type, variant, parameter or public function until something
  uses it.

## Native backends

A backend that binds a native library follows
[ADR 0009](adr/0009-native-backends.md):

1. It is an optional dependency and a feature of its layer crate, named
   after the library. The app that uses it turns the feature on.
2. The manifest says where the library comes from on each platform, with a
   comment that says why.
3. Its tests need no hardware: they use whatever software mode the library
   has. What cannot be tested that way stays as small as possible.
4. CI installs the library, and the README lists it among the requirements.

## File layout

A source file reads top to bottom, from what a caller needs to how it is done:

1. `//!` comment stating what the file is for.
2. Imports, in the three groups `rustfmt` keeps: the standard library, other
   crates, then `crate` and `super`.
3. Constants.
4. Public types and their `impl` blocks, most important first.
5. Private helpers.
6. `#[cfg(test)] mod tests`.

One file holds one concept. A crate's `lib.rs` declares its modules, its trait
and the error type of that trait; implementations live in their own modules.
An error that only one type returns lives in the file of that type.

## Logging and metrics

- Use `tracing` macros with structured fields:
  `tracing::info!(frame = 42, "frame captured")`, not formatted strings.
- Levels: `error` for failures that stop an operation, `warn` for degraded but
  working, `info` for state changes and progress, `debug` for diagnosis,
  `trace` for per-frame detail.
- What the user asked a program to print, as a list or a code, goes through
  `cast_core::console`: to the console whatever its level, and never to the
  log file. No secret goes anywhere else.
- Record measurements with `cast_core::metrics`. Aggregate per-frame values
  before recording them.
- Console verbosity: `CAST_LOG` (default `info`). File verbosity:
  `CAST_LOG_FILE` (default `debug`, and `warn` for QUIC, which says something
  of every packet that makes no sense). Both accept directives such as
  `info,cast_core=trace`.
- What a stranger can cause is logged at `debug`, and little of it each time:
  the log is not theirs to fill.
- Panics on any thread are logged as `error` events automatically.
- Binaries start through `cast_core::app::run`, which sets up logging and
  logs the error that stops the process, with its causes.
- Log files are JSON lines, rotated daily, 14 files kept. A program writes
  64 MiB a day at the most, and its last line says that the log is full:
  - Linux: `~/.local/state/niquincast/logs/`
  - Windows: `%LOCALAPPDATA%\NiquinCast\data\logs\`

## Tests

- Unit tests live in a `tests` module next to the code. Tests that go through
  the public API live in the crate's `tests/` directory.
- `unwrap` is fine in tests. Files in `tests/` start with
  `#![allow(clippy::unwrap_used, reason = "...")]`, because Clippy exempts
  only `#[test]` functions and not their helpers.
- Test names state the expected behavior:
  `skipped_steps_do_not_fail_the_run`.
- Tests must pass without a GPU, a display or a network. Hardware paths are
  covered through the synthetic backends. Sockets on the loopback interface
  are allowed, bound to port 0 so that the system picks a free one.
- A test that cannot do without hardware or a desktop is `#[ignore]`d, with
  what it needs as the reason, and belongs to a group in
  `xtask/src/hardware.rs`, by which `cargo xtask hardware` runs it. One that
  the person at the machine would notice goes into a group that runs only
  when it is named ([ADR 0067](adr/0067-gates-that-hold.md)).
- Data a test reads is kept beside it, in a `testdata` module that says what
  it is and how it is made again.
- What the congestion controller does on a path is tested on a simulated
  clock, in `tests/simulated.rs` of the QUIC transport: such a test takes no
  time and does not depend on how busy the machine is
  ([ADR 0086](adr/0086-a-rate-that-holds.md)). `cast-impair` is for what real
  sockets and threads do.
- A bug fix comes with a test that fails without it.
- A test must fail, not hang, when the behavior is wrong. If it waits on a
  thread or a channel, close the other end first.
- What a test or its doubles record must be bounded too. A loop that never
  ends must run out of patience, not of memory: give a double a limit on how
  often it may be called. The gate has limits on both, which end the whole
  run of the tests and are no substitute.
- Prove that a new test can fail: break the code it covers once and watch it
  go red.

## Adding a crate

1. Create `crates/<name>/` with `Cargo.toml` inheriting `version`, `edition`,
   `rust-version`, `authors`, `repository` and `publish` from the workspace,
   plus `[lints] workspace = true`.
2. Start `src/lib.rs` with a `//!` comment stating the crate's single
   responsibility.
3. Add it to the table in `docs/architecture.md`, and to
   `[workspace.dependencies]` once another crate depends on it.
4. If it is not a layer, give it its role in `xtask/src/architecture.rs` and
   in the dependency table in `docs/architecture.md`.

## Git

- `main` always passes CI. Work happens on short-lived branches merged through
  pull requests.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/):
  `type(scope): summary`, with the crate or area as scope.
  Types: `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`,
  `chore`.
- Versions follow Semantic Versioning and are released as `vX.Y.Z` tags. The
  version is written once, in the `Cargo.toml` of the workspace; programs and
  installers take it from there.
- To release: raise the version in a pull request, and once that is merged tag
  its commit on `main` and push the tag. `release.yml` makes the installers,
  tries them and publishes them with their checksums. A tag that is not the
  version, or not on `main`, publishes nothing
  ([ADR 0074](adr/0074-releases-and-newer-versions.md)).

## Decision records

A decision that is not obvious from the code gets a short record in
`docs/adr/`, copied from `0000-template.md` and numbered sequentially. Records
are not edited after acceptance; a new record supersedes or refines an old
one, and the old one names it in its status line.

A review of the whole project is written up in `docs/audits/`, numbered the
same way: what was looked at and how, what was found, and what was left.
What it decides goes into a record; what it leaves goes into the roadmap.

# NiquinCast

Low-latency screen streaming (host and client) for Linux and Windows, in Rust.
Read `docs/architecture.md` and `docs/conventions.md` before changing code.

## Roadmap

- `docs/roadmap.md` is the plan and the checklist. Work on its first unticked
  step, and tick the step in the pull request that finishes it.
- Work left for later goes into that file, not into a comment or a memory.

## Verifying work

- `cargo xtask ci` is the single source of truth. Run it before reporting any
  change as done; do not run the individual tools by hand instead.
- It prints one line per gate and a verdict. On failure, the full output is
  printed and saved to `target/xtask/<gate>.log`; `target/xtask/report.json`
  has the machine-readable summary.
- Single gates: `cargo xtask fmt | arch | lint | bare | test | doc | deny`.
  Tests that need hardware: `cargo xtask hardware`.
- Fix formatting with `cargo fmt --all`.
- xtask runs with `--locked`. After changing dependencies, refresh the
  lockfile with `cargo check` first.
- Each gate has a time limit: one that hangs is stopped and names the test. On
  Linux the test gate may take 8 GiB of memory; if a desktop says the system
  is low on memory meanwhile, it was the gate (ADR 0067).

## Rules

- Every change must build on Linux and Windows. Platform code lives in
  `backend/` modules behind `#[cfg(target_os = "...")]`; nothing else may name
  an operating system.
- Layer crates depend only on `cast-core` and `cast-frame`, never on each
  other. Only `cast-session` wires layers together, and only apps name
  backends. `cargo xtask arch` enforces the table in `docs/architecture.md`.
- Create a crate when its first real code is written, not before. Follow the
  crate checklist in `docs/conventions.md`.
- Libraries return typed errors (`thiserror`); only binaries and `xtask` use
  `anyhow`. No `unwrap` outside tests.
- No `println!`/`eprintln!` outside `xtask`: use `tracing` and
  `cast_core::metrics`. The one exception is in `cast_core::app`, for an error
  before logging has started.
- `unsafe` is denied workspace-wide. FFI code inside a `backend/` module
  opts in with `#[allow(unsafe_code, reason = "...")]` on the smallest item
  that needs it, and a `// SAFETY:` comment on every block. Every `#[allow]`
  needs a `reason`.
- Do not add a type, variant, parameter or public function until something
  uses it.
- New behavior ships with tests. Hardware-dependent code must stay testable
  through the synthetic backends.
- Record non-trivial design decisions as a new file in `docs/adr/`.
- Commits follow Conventional Commits (`feat(capture): ...`). Code, comments,
  docs and commit messages are written in English.

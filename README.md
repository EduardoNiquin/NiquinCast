# NiquinCast

Low-latency screen streaming for Linux and Windows, host and client on both.

The project is in its foundation stage. The full pipeline (capture, encode,
transport, decode, render) runs end to end with hardware-free backends under
test; real capture, codecs and networking come next.

## Requirements

- [rustup](https://rustup.rs). The toolchain version is pinned in
  `rust-toolchain.toml` and installed automatically.
- Optional: [`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny) for the
  dependency audit. The gate is skipped locally when it is missing and always
  runs in CI.

## Everyday commands

| Command | What it does |
|---|---|
| `cargo xtask ci` | Runs every quality gate, exactly as CI does |
| `cargo xtask fmt` / `arch` / `lint` / `test` / `doc` / `deny` | Runs a single gate |
| `cargo fmt --all` | Formats the code |
| `cargo run -p cast-host` | Runs the host |
| `cargo run -p cast-client` | Runs the client |

Each gate writes its full output to `target/xtask/<gate>.log`; the run is
summarized in `target/xtask/report.json`.

## Documentation

- [Architecture](docs/architecture.md): pipeline, crates and dependency rules.
- [Protocol](docs/protocol.md): the wire format.
- [Conventions](docs/conventions.md): code, testing, logging and Git standards.
- [Decision records](docs/adr/): why things are the way they are.

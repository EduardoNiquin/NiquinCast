# NiquinCast

Low-latency screen streaming for Linux and Windows, host and client on both.

The project is in an early stage. Host and client connect over the network
with an encrypted QUIC transport, in which the client verifies the host, and
stream a synthetic test pattern; real capture, codecs and a window on the
client come next.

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

Each gate writes its full output to `target/xtask/<gate>.log`; the run is
summarized in `target/xtask/report.json`.

## Trying it

Start the host. It prints the address it listens on and its fingerprint:

```bash
cargo run --release -p cast-host
```

Connect a client, giving it the host's fingerprint:

```bash
cargo run --release -p cast-client -- 127.0.0.1:47800 --fingerprint <fingerprint>
```

Both sides report frames per second and bitrate once per second. The client
decodes and counts the frames; it does not show them yet. When the link
cannot carry every frame, the host skips some instead of falling behind, and
reports how many.

Stop either program with Ctrl-C. It closes the connection, so the other one
sees the stream end at once; a second Ctrl-C ends the program without
waiting for that.

To connect from another machine, start the host with
`--listen 0.0.0.0:47800`, allow UDP port 47800 through its firewall, and give
the client the host's network address. The host does not authenticate clients
yet, so do this only on a network you trust. `--help` lists the other options.

Two things that look like problems and are not:

- On Windows, a link with a small packet size (a VPN, for instance) makes the
  QUIC library log `sendmsg error ... 10040` warnings while it probes for
  larger packets. The stream is not affected.
- Some machines reserve ranges of UDP ports, and binding the default one
  fails with "address already in use" although nothing uses it. Choose
  another with `--listen`.

## Documentation

- [Roadmap](docs/roadmap.md): what is done and what comes next.
- [Architecture](docs/architecture.md): pipeline, crates and dependency rules.
- [Protocol](docs/protocol.md): the messages and how they travel over QUIC.
- [Conventions](docs/conventions.md): code, testing, logging and Git standards.
- [Decision records](docs/adr/): why things are the way they are.

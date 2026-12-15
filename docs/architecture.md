# Architecture

## Pipeline

```
Host:    capture -> encode -> transport ~~~ network
Client:  network ~~~ transport -> decode -> render
```

Input and audio travel over the same transport: input from client to host,
audio from host to client.

## Workspace layout

```
crates/   Libraries, one responsibility each.
apps/     Thin binaries that assemble libraries. No logic of their own.
xtask/    Workspace automation (quality gates).
docs/     Architecture, conventions and decision records (adr/).
```

## Crates

Crates are created when their first real code is written.

| Crate | Responsibility | Status |
|---|---|---|
| `cast-core` | Logging and metrics shared by everything | exists |
| `cast-frame` | The `Frame` type exchanged between layers (DMA-BUF, CUDA, D3D11, CPU) | planned |
| `cast-proto` | Wire messages, versioning, capability negotiation | planned |
| `cast-capture` | Screen capture | planned |
| `cast-codec` | Video encoding and decoding | planned |
| `cast-transport` | Network transport | planned |
| `cast-input` | Input capture (client) and injection (host) | planned |
| `cast-audio` | Audio capture, coding and playback | planned |
| `cast-render` | Presentation of decoded frames | planned |
| `cast-session` | Assembles host and client pipelines | planned |
| `cast-ffi` | C ABI for non-Rust front ends | planned |

| App | Responsibility | Status |
|---|---|---|
| `cast-host` | Streams this machine's display | skeleton |
| `cast-client` | Displays a host's stream | skeleton |
| `cast-signal` | Signaling and pairing service | planned |

## Dependency rules

1. Layer crates depend only on `cast-core` and `cast-frame`, never on each
   other.
2. `cast-session` is the only crate that wires layers together.
3. Apps depend on `cast-session` and `cast-core`.
4. `cast-core` contains no platform-specific code.

## Layer crate shape

Every layer exposes one trait and hides its implementations:

```
crates/cast-capture/src/
  lib.rs            Trait, shared types, error type, probe().
  backend/
    mod.rs          cfg-gated module list and backend selection.
    pipewire.rs     #[cfg(target_os = "linux")]
    wgc.rs          #[cfg(target_os = "windows")]
    synthetic.rs    Always built; hardware-free, used by tests and CI.
```

- `#[cfg(target_os)]` decides which backends are compiled.
- `probe()` decides at run time which compiled backend is used.
- The synthetic backend keeps the whole pipeline testable without a GPU.

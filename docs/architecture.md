# Architecture

## Pipeline

```
Host:    capture -> encode -> transport ~~~ network
Client:  network ~~~ transport -> decode -> render
```

Input and audio travel over the same transport: input from client to host,
audio from host to client.

Today the whole path runs end to end with hardware-free backends: a synthetic
capturer, a raw codec, an in-process loopback transport and a null renderer.
Real backends replace them one layer at a time.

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
| `cast-frame` | Raw and encoded frame types exchanged between layers | exists: CPU buffers |
| `cast-proto` | Wire messages and versioning ([protocol.md](protocol.md)) | exists: greeting, video |
| `cast-capture` | Screen capture | exists: synthetic |
| `cast-codec` | Video encoding and decoding | exists: raw |
| `cast-transport` | Message transport | exists: loopback |
| `cast-input` | Input capture (client) and injection (host) | planned |
| `cast-audio` | Audio capture, coding and playback | planned |
| `cast-render` | Presentation of decoded frames | exists: null |
| `cast-session` | Assembles host and client pipelines | exists |
| `cast-ffi` | C ABI for non-Rust front ends | planned |

| App | Responsibility | Status |
|---|---|---|
| `cast-host` | Streams this machine's display | skeleton |
| `cast-client` | Displays a host's stream | skeleton |
| `cast-signal` | Signaling and pairing service | planned |

## Dependency rules

1. Layer crates depend only on `cast-core` and `cast-frame`, never on each
   other.
2. `cast-session` is the only crate that wires layers together. It receives
   every stage already built, as a trait object, and never names a backend.
3. Apps choose the backends and depend on `cast-session` and `cast-core`.
4. `cast-core` contains no platform-specific code.

## Execution model

Layer traits are synchronous: a call blocks until its frame or message is
ready. A pipeline runs on the thread that calls `run`, and every stage is
`Send`, so the session decides how stages are spread over threads. Backends
that need an async runtime keep it to themselves. See
[ADR 0002](adr/0002-synchronous-layer-traits.md).

## Layer crate shape

Every layer exposes one trait and hides its implementations:

```
crates/cast-capture/src/
  lib.rs            Trait and error type.
  backend/
    mod.rs          cfg-gated module list.
    synthetic.rs    Always built; hardware-free, used by tests and CI.
    pipewire.rs     #[cfg(target_os = "linux")]      (planned)
    wgc.rs          #[cfg(target_os = "windows")]    (planned)
```

- `#[cfg(target_os)]` decides which backends are compiled.
- Each layer has one hardware-free backend, so the whole pipeline is testable
  without a GPU, a display or a network.
- Run-time selection among compiled backends (`probe()`) is added to a layer
  when its second backend arrives.

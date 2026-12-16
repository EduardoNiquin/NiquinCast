# Architecture

## Pipeline

```
Host:    capture -> encode -> transport ~~~ network
Client:  network ~~~ transport -> decode -> render
```

Input and audio travel over the same transport: input from client to host,
audio from host to client.

Today host and client run as separate programs connected over QUIC. What they
exchange is still hardware-free: a synthetic capturer, a raw codec and a null
renderer. Real backends replace them one layer at a time.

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
| `cast-core` | Logging, metrics, paths and program start-up shared by everything | exists |
| `cast-frame` | Raw and encoded frame types exchanged between layers | exists: CPU buffers |
| `cast-proto` | Wire messages and versioning ([protocol.md](protocol.md)) | exists: greeting, video |
| `cast-capture` | Screen capture | exists: synthetic |
| `cast-codec` | Video encoding and decoding | exists: raw |
| `cast-transport` | Message transport | exists: loopback, QUIC |
| `cast-input` | Input capture (client) and injection (host) | planned |
| `cast-audio` | Audio capture, coding and playback | planned |
| `cast-render` | Presentation of decoded frames | exists: null |
| `cast-session` | Assembles host and client pipelines | exists |
| `cast-ffi` | C ABI for non-Rust front ends | planned |

| App | Responsibility | Status |
|---|---|---|
| `cast-host` | Streams this machine's display | streams a test pattern |
| `cast-client` | Displays a host's stream | receives and counts frames |
| `cast-signal` | Signaling and pairing service | planned |

## Dependency rules

Every workspace package has a role, and the role decides what it may depend on.

| Role | Packages | May depend on |
|---|---|---|
| Foundation | `cast-core`, `cast-frame` | Foundation crates listed before it |
| Layer | Every other crate in `crates/` | Foundation |
| Assembler | `cast-session` | Foundation, layers |
| App | Everything in `apps/` | Foundation, layers, assembler |
| Tool | `xtask` | No workspace package |

`cargo xtask arch` enforces this table on every run of the quality gates.
Development dependencies are exempt. Three consequences worth spelling out:

1. Layers never depend on each other; they meet only through `cast-frame`.
2. `cast-session` receives every stage already built, as a trait object, and
   never names a backend. Apps choose the backends.
3. `cast-core` contains no platform-specific code.

The same gate reads the sources for what dependencies cannot show: a platform
is named (`target_os`, `cfg(unix)`, `std::os::windows`...) only under a
`backend/` directory, `cast-session` names no backend, and only binaries
depend on `anyhow`.

## Execution model

Layer traits are synchronous: a call blocks until its frame or message is
ready. A pipeline runs on the thread that calls `run`, and every stage is
`Send`, so the session decides how stages are spread over threads. Backends
that need an async runtime keep it to themselves, as the QUIC transport does.
See [ADR 0002](adr/0002-synchronous-layer-traits.md) and
[ADR 0004](adr/0004-transport-contract.md).

No call waits for a peer to speak without a time limit, and none waits for
a peer that has stopped taking or acknowledging data. A pipeline runs with a
stop signal, which it looks at between two such calls; the programs raise it
when they are interrupted, and the pipeline then closes its connection in an
orderly way. See [ADR 0007](adr/0007-bounded-waits-and-stopping.md).

The host treats its client as a stranger. Before every frame it takes what
the client has sent: the end of the connection ends the stream, and anything
else ends the session. Its connection accepts only what a client may send,
and its listener spends nothing on a client before the client has proved its
address and has a place to wait. See
[ADR 0008](adr/0008-clients-the-host-does-not-trust.md).

The host works in real time: before encoding a frame it asks the transport
whether the connection is congested, and skips the frame if it is. See
[ADR 0006](adr/0006-real-time-flow.md).

## Known limits

These gaps are deliberate and are closed by the step that first needs them.

- **Security:** the host proves its identity but does not authenticate
  clients, so it listens on the loopback address by default. Whoever reaches
  it can watch the stream and hold its only place for as long as they like.
  See [ADR 0005](adr/0005-host-identity.md).
- **Host:** serves one client at a time; others wait their turn.
- **Flow:** the host skips whole frames while the connection is congested, so
  a slow link lowers the frame rate instead of the quality. A frame that
  loses a packet waits for its retransmission and may arrive too late to be
  shown. On a path that loses packets and has a long round trip, QUIC's
  congestion control keeps the rate far below what the path carries. Rate
  control and error correction come with real codecs; see
  [ADR 0006](adr/0006-real-time-flow.md).
- **Slow peers:** a peer is given up on when it stops taking or
  acknowledging data, not when it does so slowly. One that takes a little
  every few seconds holds a `send` or a `close`, and a request to stop
  behind it, for as long as it keeps that up. See
  [ADR 0008](adr/0008-clients-the-host-does-not-trust.md).
- **Protocol:** no negotiation of codec or capabilities, and nothing flows
  from client to host after the greeting.
- **Codec:** strictly one frame in, one frame out. An encoder cannot be asked
  for a keyframe or a new bitrate, and any decode error ends the session.
- **Frame:** holds only packed pixels in system memory. GPU handles and planar
  formats such as NV12 are not representable yet.
- **Renderer:** driven only when a frame arrives, so it cannot process window
  events in between.
- **Stopping:** a stop takes effect between two frames. Capturing has no
  time limit, so a source that waits long for its next frame delays the
  stop; the synthetic one never waits longer than a frame interval.
- **Latency:** not measured yet. Comparing timestamps across machines needs
  their clocks to be related first.

## Layer crate shape

Every layer crate with more than one implementation has the same shape: its
traits and error type at the root, its implementations under `backend/`
(`cast-proto` has a single wire format and no backends):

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

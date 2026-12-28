# 0002. Synchronous layer traits and injected backends

- Status: accepted; refined by 0007 (bounded waits and the stop signal),
  0009 (backends chosen by feature), 0010 (the renderer stays on one
  thread), 0045 (a host listens on a thread of its own), 0051 (each
  client of a host has a thread) and 0055 (so has its sound)
- Date: 2026-12-15

## Context

The pipeline layers need a common shape before any real backend exists. Two
questions decide that shape: whether layer traits are async, and who chooses
the implementation of each layer.

The stages have very different natures. Capture and presentation are driven by
the display, hardware codecs are blocking calls into a driver, and only the
network is naturally asynchronous. Latency, not throughput, is the goal, so
predictable scheduling matters more than multiplexing many tasks on few
threads.

## Decision

- Layer traits are synchronous. A call blocks until its frame or message is
  ready.
- Every stage is `Send`. A pipeline runs on the thread that calls `run`; how
  stages are spread over threads is an internal matter of `cast-session`.
- A backend that needs an async runtime (QUIC, for instance) owns it and hides
  it behind the synchronous trait.
- `cast-session` receives its stages as trait objects, already built. It never
  names a backend; apps and tests choose them.

## Consequences

- Stage code is plain blocking code, easy to test and to reason about, and
  there is no executor between a frame and the next stage.
- The same pipeline code runs with hardware backends and with the synthetic
  ones, which is what makes it testable in CI.
- Each connection costs a few dedicated threads. This is fine for a handful of
  clients per host and would need revisiting for a relay serving thousands.
- Async backends pay for a channel hop to bridge into the blocking trait.
- A pipeline cannot be stopped from outside yet; it ends when its source or its
  connection does. A stop signal is added with the first real capturer.

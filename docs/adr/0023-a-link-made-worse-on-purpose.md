# 0023. A link made worse on purpose

- Status: accepted; refined by 0029 (losses on the way to the host, and a
  delay that varies) and 0024 (the link keeps its own time)
- Date: 2026-12-21
- Refines: 0019 (the relay of the transport's tests, which delays and
  loses packets)

## Context

The steps of M3 that follow, rate control, video on QUIC datagrams with
forward error correction, and recovery without a keyframe, are about links
that lose packets, take long and carry less than the stream. The tests of
the transport have such a link: a UDP relay in one process that limits the
rate, delays and loses ([ADR 0019](0019-congestion-control-for-video.md)).
Those steps need the same between a real host and a real client, on two
machines or on one, with the loss, delay and rate chosen by whoever runs
them.

There must be one relay, not a copy for the tests and another for the
program. The rules of the workspace narrow where it can live:

- An app is a thin binary, so the relay cannot be the program itself.
- `xtask` depends on no workspace package, and a binary cannot be a
  dependency of the transport's tests.
- A layer is a stage of the pipeline, and an assembler wires layers. A
  relay is neither, and as a layer the assembler could depend on it.
- In `cast-transport` it would be a public part of the transport that is
  not a transport, shipped in every program that streams.
- `cast-core` is shared by everything and stays small.

The relay of the tests left what waits for the link in the socket, which
drops what does not fit without saying so. On Linux it holds 92 datagrams of
up to 1452 bytes, measured; what it holds on Windows was never measured.

## Decision

**A crate of its own, `cast-impair`, with a role of its own: test
equipment.** It depends only on the foundation, for the metrics of
`cast-core`. Apps may depend on it, and so may the tests of any package, as
a development dependency; no library may. `cargo xtask arch` knows the
role. The transport's tests use its relay through a thin wrapper that keeps
their names, and the program `cast-link` puts one between a client and a
host.

**What the relay does** is what the test relay did, set from the command
line:

- It listens where it is told, on any address and port, and carries
  datagrams each way between the client it last heard from and one host.
  It sees nothing of what they hold: the client connects to the relay's
  address with the host's fingerprint, and the host's proof of its identity
  crosses unchanged.
- Each way, a link takes one datagram at a time, for as long as its size
  takes at the rate, and delivers it its delay after taking it.
- The link loses datagrams the host sends at fixed places, one in so many,
  so that a run can be repeated. What a client sends is never lost, as in
  the tests.
- **New: losses in bursts.** The link can lose several in a row, keeping
  their share. Forward error correction is sized by the longest burst it
  repairs; periodic single losses are the easiest case it will meet, and a
  frame of 15 packets rarely meets two of them.
- **New: a queue of its own, in bytes.** The relay reads every datagram as
  it comes and keeps it until the link is free, or drops it when it does
  not fit, so that it can count what the queue drops. One that finds the
  queue empty always enters. The tests keep 128 KB, about what a socket of
  Linux held for them; `cast-link` too, unless told otherwise.
- **New: it says what it did**, once a second and when it stops: what was
  forwarded each way, in datagrams and bytes, what the link lost and what
  the queue dropped, in the log and as metrics.
- Towards a host on the loopback interface it binds there, so that no other
  machine can reach the relay's side of it.

**A datagram that cannot be received or sent is passed over.** On Windows,
a UDP socket reports a datagram that found nobody at its address as an
error of its next receive, and elsewhere a connected socket does; the relay
logs it at `debug` and goes on receiving, which is what a host that
restarts or a client that leaves needs. A datagram the system refuses to
send is lost, as a network would lose it.

**A receive waits for as long as nothing comes** (since 2026-12-28). Until
then it gave up every 50 ms to see whether to stop, and the documentation
of Windows calls the state of a socket after that "indeterminate". A relay
that stops sends each of its sockets an empty datagram instead. For that
the socket towards the host is not connected to it: the relay itself takes
nothing there from anyone but the host.

## Consequences

- The tests of the transport behave the same on Linux and Windows where
  their link is full: the queue is the relay's, not the system's. Their
  bounds were kept, and they pass on Linux.
- The relay serves one client. A second one that speaks takes the place
  of the first, which is what a client that restarts needs, and lets
  anyone who reaches the relay take the stream: it belongs on a network
  that is trusted, as the host does.
- Losses come at fixed places, not at random, and the delay does not vary:
  a run can be repeated, but a real link is not that regular. Losses on the
  way to the host, and a delay that varies, are left for the step that
  needs them.
- No test on Linux covers the error of a send or of a receive: there, a
  socket that is not connected is not told that a datagram found nobody.

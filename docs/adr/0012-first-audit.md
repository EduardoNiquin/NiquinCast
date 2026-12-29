# 0012. What the first audit changed

- Status: accepted; refined by 0044 (a client proves who it is, which has to
  come before input), 0051 (a client whose greeting is refused is told) and
  0064 (who may watch)
- Date: 2026-12-16
- Refines: 0003 (wire format), 0005 (host identity), 0008 (clients the host
  does not trust), 0010 (client threads), 0011 (screen capture on Linux)

## Context

Before hardware encoding, the code of the first four steps of M1 was read
again by four reviewers who had not written it, and run under measurement.
The whole account is in
[docs/audits/0001-before-hardware-encoding.md](../audits/0001-before-hardware-encoding.md).

Most of what they found was repaired without a decision to make. Some
repairs settle a question that earlier records had answered wrongly, or not
at all. Those are here.

## Decision

**What a peer can have held is set by flow control**

- [ADR 0008](0008-clients-the-host-does-not-trust.md) said a host holds at
  most eight messages of 64 KiB from its client. That was true of the
  queue of messages and not of QUIC below it, which by default lets a peer
  fill 1.25 MB on each of 64 streams: 80 MB, also for a client that nobody
  had accepted.
- The windows of a connection now follow what its side accepts: a stream
  holds one message of the largest size, capped at QUIC's default, and the
  connection as many as may wait to be taken. Datagrams, which this
  transport does not use, are not taken.
- A limit of zero for a class means that no message of it is accepted, not
  even an empty one, and its streams are refused at their first byte.

**A host that only skips never finds a client that stopped taking data**

- ADR 0008 put the stall rule in `send`. A host skips a frame while its
  connection is congested, and a client that takes nothing keeps it
  congested, so the host never sent and the rule never ran.
- After two seconds in which every frame was skipped, the host sends the
  next one whatever the connection says. On a link that is merely slow the
  frame waits its turn. To a client that takes nothing it is what lets the
  transport give up, within the ten seconds of its own rule.

**How a connection ended is told the same way by everyone**

- QUIC reports a connection that this side closed, in order or not, with
  one and the same value. Both halves and the reading task now share what
  this side did: closed in order, or closed for a violation. A connection
  that this side dropped is lost for its own receiving half too, and a
  loss is not overwritten by a close that comes after it.
- An endpoint that goes closes what is still open on it, so a client caught
  in its handshake is told.

**The client, when things go wrong**

- A panic on either thread of a client takes the pipeline down. A renderer
  that panicked used to leave the other thread running behind a scope that
  waited for it for ever.
- A window that is closed, and a stop, end the presenting at once and drop
  the renderer before the connection is closed, where
  [ADR 0010](0010-client-threads.md) had it present until the other thread
  was done.

**The capture backend**

- The buffers asked of the desktop are the kinds this process can read,
  said in so many words. [ADR 0011](0011-screen-capture-on-linux.md) took
  it that saying nothing about buffers of the graphics card was enough,
  which holds for one desktop and not for all.
- Nothing follows the end of a stream: a frame that arrives after it is
  discarded, and the end keeps the cause it had.
- A frame is refused when its rows are not a whole number of pixels apart.
  Renderers count rows in pixels.

**What a protocol version covers**

- A version covers what a codec's payload may hold, besides the layouts and
  the flow. Step 4 gave the raw codec a second pixel layout and kept
  version 3. It is version 4 now.

**The real screen before pairing**

- [ADR 0005](0005-host-identity.md) accepted a host that does not
  authenticate its clients "only while the stream is a test pattern", and
  required pairing "before real capture or input". Step 4 captures the real
  screen, and pairing is in M5.
- The real screen may be streamed before pairing, on these terms: the host
  listens on this machine alone unless whoever runs it names another
  address, and it warns every time it is told to. That choice says the
  network is one its user trusts.
- Input is another matter, and that half of ADR 0005 stands: a host takes
  no input from a client it has not authenticated. Whoever can watch a
  screen sees it; whoever can type on it owns the machine.

**The written rules, where the code was right**

- `unsafe` is allowed on the smallest item that needs it. The rule said the
  module; the one place that has any allows it on one function, which lets
  less through.
- Imports come in the three groups `rustfmt` keeps. The conventions named
  four, and no tool could hold a file to that.
- The error type of a crate's trait lives in `lib.rs`; an error that one
  type alone returns lives with that type.

**Failures a stranger can cause**

- A session that ends because the peer broke the protocol is logged at
  `debug` by the host, like a connection attempt that fails. ADR 0008 said
  so of the listener only.

## Consequences

- What ADR 0008 promised of a host is now what the code does, and tests
  hold it to that: a flood from a client nobody accepted, and a client
  that stops taking data.
- Until pairing exists, whoever reaches a host that was told to listen on
  a network can watch its screen. The first step that carries input has to
  bring authentication with it, or wait for it; the roadmap says so under
  M2.
- The fields of what a PipeWire stream needs are dropped in an order that
  matters, which only a comment guards. No test without a memory checker
  can.

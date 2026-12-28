# 0007. Bounded waits and stopping a pipeline

- Status: accepted; refined by 0008 (the waits left unbounded here, and a
  deadline that has passed), 0010 (stopping a client), 0011 (capturing
  with a time limit) and 0051 (a stop while the screen is opened)
- Date: 2026-12-15
- Refines: 0002 (synchronous layer traits), 0004 (transport contract)

## Context

Layer traits block ([ADR 0002](0002-synchronous-layer-traits.md)). Receiving
blocked until a message arrived and accepting until a client did, and nothing
could interrupt either. Three problems came from that:

- A pipeline could not be stopped from outside. Stopping a program dropped
  its connection, and the peer reported it as lost after five seconds of
  silence. ADR 0002 promised a stop signal.
- A peer that connected and stayed silent held the other side in the
  greeting for as long as it kept the connection alive.
- The client window, which comes next, needs its pipeline to end when the
  window is closed, also while no frame is arriving.

Two ways of ending a wait were considered:

1. **A timed receive:** the call takes a time limit and says so when it runs
   out.
2. **A handle that wakes it:** a second object, usable from another thread,
   that makes a pending receive return.

## Decision

**Waits are bounded**

- `MessageReceiver::recv` takes a timeout and reports one of three things: a
  message, the orderly end of the connection, or that nothing arrived in
  time. The QUIC listener's `accept` takes one too.
- The limit is a duration, as in the standard library. A caller with a
  deadline works out what is left of it; the session does that in one place.
- The wake handle was not chosen. It serves stopping but not deadlines: the
  greeting would still need a timer. Every backend would need a second
  mechanism shared between threads, with races of its own (a wake that
  arrives just before the wait starts), and so would every other blocking
  call. A time limit is one line on top of what each backend already waits
  on.

**Stopping**

- A pipeline runs with a `StopSignal`: a flag that any thread can raise and
  that stays raised. It lives in `cast-session`. Layers never see it; the
  session looks at it between two blocking calls, which is why those calls
  must be bounded.
- While it waits for its peer, a pipeline looks at the signal every 50 ms,
  and before taking a message that is already waiting, so a peer that never
  pauses cannot keep it running.
- A stopped pipeline ends the connection with an orderly close, whichever
  side it is. The host does what it does when its source ends; the client
  closes too, so the host learns that it left.
- The programs raise the signal when they are interrupted (Ctrl-C, or the
  system asking them to end). A second interrupt ends the process at once.

**Greeting**

- A side waits at most five seconds for the other's greeting and discards at
  most 64 messages that overtake it. Past either limit it ends the connection
  with an error. This changes the connection flow, so the protocol becomes
  version 3.

## Consequences

- Stopping either program ends the stream for the other one at once and in
  an orderly way, instead of as a lost connection five seconds later.
- A client that connects and says nothing costs the host five seconds, after
  which it serves the next one.
- A test that waits for a message that never comes fails instead of hanging.
- A waiting pipeline wakes up twenty times a second, and a stop takes effect
  up to 50 ms late. Both are far below what a close costs on the network.
- Not every wait is bounded yet:
  - `send` and `close` still wait for a peer that stops acknowledging data,
    and a stop waits behind them. The second interrupt is the way out until
    they give up on their own.
  - `Capturer::next_frame` has no time limit. The synthetic source never
    waits longer than one frame interval; a source that waits for the screen
    to change needs a limit, which arrives with it.
- The host does not read what a client sends after the greeting, so it
  learns that a client left only when its next send fails, and reports the
  stream as failed although the client closed in an orderly way.

# 0016. Second audit: what a first stream between two machines showed

- Status: accepted; refined by 0021 (a picture held to be sent again), 0087 (as
  many pictures as the display of the client shows) and
  0027 (the encoder is told the rate its source really has)
- Date: 2026-12-16
- Refines: 0006 (real-time flow), 0011 (screen capture on Linux)

## Context

[Audit 0002](../audits/0002-after-the-first-stream.md) followed the first
stream that was watched from one machine on another. Most of what it found
was repaired as found, or left in the roadmap. Three of its repairs chose
between ways of doing a thing, and are recorded here.

## Decision

**The desktop is told the most pictures a second, and nothing checks that
it listens**

- A desktop offers its rate as "variable" and limits it by another
  property, the most pictures a second. A side that does not name that
  property gets the desktop's own, which is the refresh rate of its screen.
  The offer now names it: at most what the encoder is told of.
- KWin and mutter both keep to it, by their sources, and KWin on the
  development machine settles on 60 for a screen of 165 Hz.
- A guard for a desktop that does not keep to it was not written. It would
  belong in the host's loop, would need the loop to be told the rate, and
  has nothing to be tested against. Rate control in M3 tells the encoder
  the rate its source really has, which is the same knowledge.

**A frame the connection has no room for is held, not left out**

- [ADR 0006](0006-real-time-flow.md) left out every frame captured while
  the connection was congested. The last frame before a screen stands still
  is then never sent.
- The host now holds the newest frame it could not send and looks at the
  connection again every 5 ms. A newer frame takes its place, and only then
  is the older one counted as skipped. What a held frame waited counts
  towards its latency.
- The patience of ADR 0006 holds as before: after 2 s without a send, the
  frame goes whatever the connection says, which is what finds a client
  that stopped taking data.

**The sending side logs the state of its path every second**

- Round trip, window, bytes in flight, packets lost and congestion events,
  at the level of the log file, while the host asks whether the connection
  is congested. It is what explained the slow start of a stream, in one
  run.
- It is a log line and not a metric: it is the QUIC backend's own state,
  which the transport contract does not know of.

## Consequences

- A host on a fast screen costs what one on a 60 Hz screen does.
- `frames_skipped` of a host counts frames that were replaced while they
  waited, and one still waiting when the stream ended.
- A stream that is congested polls its connection 200 times a second
  instead of once per captured frame.

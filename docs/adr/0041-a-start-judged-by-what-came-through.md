# 0041. A start judged by what came through

- Status: accepted; refined by 0086 (a start goes on where a late round trip
  carried little)
- Date: 2026-12-22
- Refines: 0019 (what the rate falls to when the start ends) and 0037 (the
  start's own fall, which it kept)

## Context

The congestion controller doubles its rate each round trip in which the
window was full, until the first sign of a queue. Then, if the window was
full, the rate fell to the bytes acknowledged in that round trip over its
length, taken for what the path carries
([ADR 0019](0019-congestion-control-for-video.md)).
[ADR 0037](0037-a-connection-that-keeps-to-its-path.md) added the rate
measured through a queue, from the start too, and kept that fall beside it.

What a round trip acknowledges is what the path carries only if the path
was busy for all of it, and its acknowledgements are of packets that left
a round trip earlier. Neither held where the rule was applied:

- **A stream starts with a keyframe.** It fills the window in the first
  round trip after the connection is set up, and what comes back in that
  round trip are the packets that set it up: a few hundred bytes. If they
  come back 30 ms late, the round trip counts as one with a queue, and the
  rate fell to those bytes over that time: below the least rate, 128
  kbit/s, from which it grows by 5% a round trip. Over a path of 1 Mbit/s
  and 300 ms the window went from 77 kB to 9.7 kB 150 ms after the keyframe
  left, and three seconds later it allowed a third of what the path
  carries.
- **A round trip of the controller does not start when a burst does.** One
  that the acknowledgements of a burst reached part of the way through
  acknowledged 37 kB in 443 ms, 85 kB a second, while 124 kB a second came
  through the queue, which the controller had measured.

`a_connection_whose_queue_drained_carries_every_frame_again_within_a_second`
showed it: it failed on the Windows runner of CI in the first run of `main`
with ADR 0037, with 62% of its frames sent and the machine having held the
run up for 23 ms, less than is taken for a pause
([ADR 0024](0024-a-link-on-time-and-a-machine-that-pauses.md)). On Linux,
with every processor taken twice over, it failed 14 runs of 28.

The test had two faults of its own, which the same runs showed once the
controller was mended:

- It took the queue for drained once the connection said that nothing
  waited. A connection says so as soon as nothing it sent is in flight,
  and before the first packets of the burst come back late: it started its
  stream 300 ms into a burst that takes a second and a half to cross the
  link, and measured the connection holding frames back as it should.
- Its stream of a kilobyte a frame is two datagrams a frame with the
  parity of a message of one datagram, 97% of the link. The controller
  comes down by 15% in each round trip while the queue of the burst drains,
  four or five times over, so the test measured whether what was left of
  the rate carried the whole link, not how soon the connection stops
  holding frames back.

## Decision

**When the start ends, the rate falls to what came through.** In the round
trip with a queue, too many losses or a mark that ends it:

- If packets that met a queue were acknowledged, four packets' worth or
  more, the rate they left the queue at is what the path carries
  ([ADR 0037](0037-a-connection-that-keeps-to-its-path.md)), and the round
  trip's own average is not looked at.
- If none were, as on a path that loses packets instead of queueing them,
  the rate falls to the bytes acknowledged over the round trip, if the
  window was full in it and in the round trip before it: those bytes then
  left while the window held the sender back.
- Otherwise it comes down by 15%, as after the start.

**The test waits for the link, and streams half of what it carries.** The
queue has drained once the connection says that nothing waits and the
relay has carried nothing to the client for 100 ms; while the burst waits,
a datagram leaves the link every 8 ms. Frames are 500 bytes, 62 kB a
second on the wire over a link of 125. A failure says what the connection
found the path to carry.

## Consequences

- A start that meets a late round trip before its keyframe is acknowledged
  loses 15% and its doubling, not its rate: from 850 kbit/s it grows by 5%
  a round trip, which over a wide path is still slow. A round trip that
  carried a few hundred bytes should not end the start at all; the
  roadmap has it.
- While the queue of one burst drains, the rate still comes down by 15% in
  each round trip, to half of what the path carries after four of them,
  although each of them measured what came through. The roadmap has it,
  with the rate control it belongs to.
- A path that loses instead of queueing, and whose window fills for the
  first time in the round trip that loses, comes down by 15% a round trip
  until one follows another with a full window.

## Measurements

The test alone, on Linux, 16 processors, with 32 threads that never yield
beside it:

| Controller | Test | Failed | Frames sent in the runs that failed |
|---|---|---|---|
| ADR 0037 | as it was | 14 of 28 | 28% to 85% |
| this one | as it was | 13 of 52 | 42% to 48% (started before the queue drained), 85% to 88% (the rate after five falls) |
| this one | this one | 0 of 30 | |
| ADR 0037 | this one | 2 of 20 | 58% and 62%, the path found to carry 119 kbit/s |

With nothing beside it, 8 of 8 runs passed on each side. With congestion
judged by the smoothed round trip, as before ADR 0037, the test as it is
now failed 4 runs of 4, with 2% to 3% of its frames sent.

End to end on a machine with nothing else to do, where the start's rule
seldom met a late round trip, nothing changed. A 1080p test pattern by
NVENC, host, relay and client on one machine, runs of the two sides in
turn:

| Link | Runs a side | Frames shown, ADR 0037 | Frames shown, this one | Frames lost |
|---|---|---|---|---|
| 2.5 Mbit/s, 260 ms, one packet lost in 50 | 3 of 32 s | 1690 to 1725 | 1691 to 1702 | 0 and 0 |
| 2.5 Mbit/s, 30 ms, bursts of five | 3 of 32 s | 1839 to 1860 | 1806 to 1849 | 0 and 0 |
| the same | 5 of 12 s | 644 to 667 | 655 to 669 | 0 and 0 |
| 20 Mbit/s, 260 ms, bursts of five | 3 of 32 s | 1773 to 1825 | 1805 to 1819 | 2 to 10, 2 to 15 |
| 20 Mbit/s, 260 ms, no loss | 3 of 32 s | 1856 | 1856 | 0 and 0 |

Over the narrow link with bursts the host sent 24 to 37 frames in the first
second on the one side and 24 to 32 on the other, eight runs each.

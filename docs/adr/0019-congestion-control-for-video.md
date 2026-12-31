# 0019. Congestion control for video

- Status: accepted; refined by 0023 (the relay of the tests becomes a
  program too), 0024 (a run of the tests that the machine paused is measured
  again), 0026 (what a lost packet costs the frames after it), 0027 (the
  rate grows while the sender uses half of it, and is what the connection
  says it carries), 0030 (a lost packet is not sent again, and parity takes
  some of the rate), 0037 (a queue brings the rate down to what came through
  it, the start included), 0041 (what the rate falls to when the start
  ends), 0072 (a rate that a relay names is one it does not go above) and
  0086 (the window of a short path)
- Date: 2026-12-21
- Refines: 0006 (real-time flow)

## Context

Over the link from the Fedora host to the laptop, a 1080p60 stream
showed 27 frames a second, and the host left out 31 a second for want of
room ([ADR 0018](0018-the-way-split-in-two.md)). The round trip is 260 ms,
and the path loses about two packets in a thousand without being full.

QUIC's default controller, Cubic, takes every lost packet for a full queue:
it cut its window by a third 14 times in 45 seconds, and grows it back by the
round trip, which here is long. The window stayed below what a 2 Mbit/s
stream needs in flight. BBR, the other controller the QUIC library ships,
was tried before and overdrove the link
([ADR 0006](0006-real-time-flow.md)).

The congestion controller was a step of M3. The user moved it ahead of the
exit check of M1 on 2026-12-21, while the laptop is on another network than
the host.

## Decision

**A controller of the transport's own**, given to QUIC for both ends of
every connection. It holds a rate, and allows in flight twice what that rate
carries in the shortest round trip, and never less than four packets. The
shortest round trip is the least of the last 10 to 20 seconds, as the check
of whether a connection is congested already keeps it.

**It goes by delay, and by losses only in numbers.** Once a round trip, at
least 50 ms, it looks at what happened:

- The smoothed round trip more than 30 ms above the shortest: packets queue.
- A tenth of the bytes lost, and at least three packets: a queue overflows.
  One lost now and then is the path.
- A packet marked by a router as having met a queue.

On any of these the rate goes down by 15%. Without them it goes up by 5%,
but only if the window was full when acknowledgements came: a window with
room to spare is not what holds the stream back, and growing it anyway is
how BBR came to allow 14 MB in flight.

**It starts at 1 Mbit/s and doubles** each round trip in which the window
was full, until the first sign of a queue. Then the rate falls to what came
through in that round trip, if the window was full, which is what the path
carries; otherwise by 15%. After a while in which everything sent was lost,
it starts again from 128 kbit/s.

**The type QUIC gives its controllers comes from `quinn-proto`**, which
`quinn` uses and does not export. It is a direct dependency, of the same
version.

**The relay of the transport's tests delays and loses packets.** Two tests
stream a 3.8 Mbit/s source with a keyframe at its start, skipping frames while
the connection is congested, over 270 ms of round trip that loses one packet
in 200:

| | Cubic | This controller | Required |
|---|---|---|---|
| A 4.8 Mbit/s link: frames sent after 3 s | 33% | 100% | 90% |
| A 2.4 Mbit/s link: frames sent after 3 s | 40% | 55% | 45% |
| The same: median age of a frame | 171 to 180 ms | 171 ms | 250 ms |

The second link has room for 62% of the frames. One packet in 200 is more
than the real link lost: with two in a thousand the relay costs Cubic
little, and five bring it to what it did on the real link.

## Consequences

- The host still skips frames while the connection is congested
  ([ADR 0006](0006-real-time-flow.md)). With this window it rarely has to.
- A lost packet still costs frames: its frame waits a round trip for the
  packet again, and the client counts the frames that overtook it as lost
  and asks for a keyframe. At 60 frames a second, a second with one lost
  packet shows 40 frames. That is the step of M3 in which a frame waits for
  the one it depends on.
- The limits are set by one path. A path whose round trip jitters by more
  than 30 ms is taken for a queue, and one that loses a tenth of its packets
  without being full, a bad wireless link, is taken for a full one.
- A link narrower than the stream was measured on the relay only: the real
  one carried all of 12 Mbit/s.
- On a local network the round trip is a millisecond and a round lasts
  50 ms, so the rate doubles twenty times a second at the start. The exit
  check of M1 measures it there.

## Measurements

From the Fedora host to the laptop over the internet, 1080p60 test pattern,
HEVC decoded on the card. Medians over 45 seconds after a minute:

| `--bitrate 2` | Cubic | This controller |
|---|---|---|
| frames shown a second | 27 | 59.8 |
| frames the host left out a second | 31 | 0.1 |
| `queue` | 25.8 ms | 10.9 ms |
| capture to presentation | 164.3 ms | 144.8 ms |
| from the first frame to 60 a second | never | 2 s |

- The encoder spends more than it is asked to at 60 frames a second: 3.6
  Mbit/s for 2. It spent the same per frame at 27, which is the rate control
  of M3.
- `--bitrate 8` gave 8.2 Mbit/s at 60 frames a second with 8.7 ms of
  `queue`; `--bitrate 25` gave 12 Mbit/s, all the encoder made of the test
  pattern, with 7.3 ms. The link was taken to carry about 2 Mbit/s (ADRs
  0006, 0015 and 0018): it was Cubic that did.

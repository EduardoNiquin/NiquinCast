# 0086. A rate that holds

- Status: accepted
- Date: 2026-12-31
- Refines: 0019 and 0037 (what a queue is, how far it brings the rate down,
  and what may be in flight), 0024 (a machine that pauses), 0027 (what a
  connection says it carries), 0041 (a start that meets a late round trip),
  0072 (the window of a short path)

## Context

In a real trial at 1440p, over a direct path of 5 to 7 ms there and back that
carries more than 100 Mbit/s, the host left frames out and asked its encoder
for less, on a path that had lost nothing. Its log has a line a second of what
the path is like and one of what the stream did. It shows three things that
have nothing to do with each other.

**Frames were held back because one large frame was on its way.** Of the
seconds of a film and a desktop, by how the largest frame of the second
compares with the congestion window, from 13:01 to 13:15:

| Largest frame, in windows | Seconds | with a frame left out |
|---|---|---|
| less than 0.5 | 509 | none |
| 0.5 to 1 | 133 | 4% |
| 1 to 2 | 106 | 30% |
| more than 2 | 40 | 62% |

The window allowed twice what the rate carries in the shortest round trip.
That is the time nothing held a packet up. As a rule it took two to four times
as long, for the radio, two machines and what a peer lets pass before it
acknowledges, so the window let through a fraction of the rate it was made of.
And a frame counted as in flight for the round trip and the 25 ms a peer may
wait. With a shortest round trip of 2 ms the stream was held to 4 ms of its
rate in every 27.

The worst seconds seen, with a browser that took ten of the host's sixteen
threads, are this and not the threads. The shortest round trip, remembered for
ten to twenty seconds, was 2 ms, and at the same load it became 5:

| Shortest round trip | Window, about | Left out, a second |
|---|---|---|
| 2 ms, 17 seconds | 29 to 87 kB | 11.6 |
| 5 ms, the 5 seconds after them | 182 kB | 1.0 |
| 5 ms, the 5 after those, once packets were lost | 89 to 114 kB | 5 |

**The rate fell to a tenth within a second.** What the connection said it
carries went from 96 to 22 Mbit/s, and twelve seconds later from 112 to 8.9,
with no packet lost. The stream was asked for 5.9 and took nine seconds to be
back at 20. Since
[ADR 0037](0037-a-connection-that-keeps-to-its-path.md) a queue brings the rate
down to what came through it. Four packets were enough to say what that is, and
on a short path a round lasts 50 ms. So a path that carries little for a
moment, or acknowledgements that somebody hands over slowly, were taken for a
path that had become ten times narrower. It happened with and without load on
the host. What it was each time the log does not say.

**The rate of a screen that stood still faded away.** In 33 minutes of a
desktop on which little moved it went from more than 80 Mbit/s to 0.3, over a
path of 7 ms there and back, and the encoder was asked for 0.9. A still
picture is a few packets a second. Each time some of them came back more than 30 ms
late, the rate came down by 15% for every 50 ms until the smoothed round trip
had recovered. A rate only grows while a sender uses half of it, so nothing
brought it up again.

## Decision

**The window holds what the rate carries in the round trip there is.** It is
what it was, or that where it is more, up to the shortest round trip and 25 ms.
A window that is full then makes a queue of less than the 30 ms that count as
one. On a path of more than 25 ms nothing changes.

**What is in flight is compared with what may be**, over the same time: the
rate over the shortest round trip and the 25 ms for which a frame is counted.

**What leaves within 8 ms does not hold a frame back.** The host looks again
at a congested connection every 5 ms and then encodes for some more, so the
frame it lets go finds the way free.

**What came through a queue can halve the rate for each 25 ms that it took.**
Two halvings need 50 ms and four 100. A path far away says it in one round
trip, as before. A short one that is slow for a moment loses half.

**A sender that uses less than half the rate did not make a queue by it.** Its
rate stays, unless enough came through a queue to say what the path carries, or
many packets were lost. The start goes on too.

**The controller is tested on a clock of its own.** Both ends of QUIC, the
controller and the judgement that holds frames back are the real ones; time,
the path and the machines are made up (`tests/simulated.rs`). A minute of a
stream takes some 50 ms, comes out the same however busy the machine is, and can
have radios that stutter and machines that pause. One test over `cast-impair`
checks the window and what may be in flight on real sockets.

**A fall of the rate is written to the log** with what it was and became, so
that the next trial says what this one could not.

**Alternatives ruled out**, in the simulation, most as the mean of four or
five runs with other sizes and pauses:

- *A window for all that may be unacknowledged*, on every short path. QUIC
  paces its packets by the window over the round trip, so large frames left at
  once: over 50 Mbit/s with room for 32 kB, the stream was asked for less than
  its most in 59 seconds of 60, against 5 before and 6 now.
- *A window as it was, and only frames held back less.* A link of 2.5 Mbit/s
  and 5 ms left out 1494 frames of 3571, against 507.
- *Judging a queue by the newest packet instead of the smoothed round trip*,
  which would end the slowing down as soon as a queue has drained. Over
  2.5 Mbit/s it left out 82 frames instead of 67 at 30 ms, and 287 instead of
  86 at 5, the mean of eight runs each. The shortest of a round lost the queue
  of a narrow link too
  ([ADR 0024](0024-a-link-on-time-and-a-machine-that-pauses.md)).
- *Asking for 60 or 100 ms of a queue before it says anything.* It keeps the
  rate as well, and costs a desktop over 2.5 Mbit/s and 30 ms 35 to 58 frames
  of 3000 where it was 8.
- *Counting gaps between acknowledgements of up to 25 ms* where the round trip
  is shorter. Narrow links near by are found sooner, and a host whose
  processors are taken looks like one: its rate fell to 1.4 Mbit/s.
- *A higher priority for the threads that encode and send.* Not needed for
  what is above, by the table of the shortest round trip. A host that is held
  up for longer than a frame lasts still loses that frame. In the roadmap.

## Consequences

- A short path holds up to 25 ms of a queue where it held 5, when a frame is
  larger than that. What is behind it waits as long.
- A short path that really becomes ten times narrower is followed in two or
  three rounds of 50 ms instead of one.
- A path that is slow for 200 ms still lowers the rate, and the host goes up
  by a step a second from there.
- A screen that stands still keeps a rate that may be old. If the path has
  become narrower meanwhile, its first large frame finds out, with a queue.
- After a real fall, the rate of a stream that uses less than half of it still
  does not grow.
- The rate control of the host is copied into the simulation in a few lines,
  since `cast-transport` cannot use `cast-session`.

## Measurements

**In the simulation**, 60 seconds each, the first ten left out: 1200 frames of
a film, 3000 of the others. The stream is asked for 20 Mbit/s at the most. Each
path is slow once at the start, so that a limit has been found. "Near" is
150 Mbit/s, 2 ms and up to 12 more each way. Each cell has the frames left out,
the seconds in which less than the most was asked for, the least asked for in
Mbit/s, and how old 19 frames in 20 were at the most on arrival, in ms.

| Path | Stream | Before | After |
|---|---|---|---|
| Near | a film | 0, 0 s, 20.0, 22 | 0, 0 s, 20.0, 21 |
| Near | a desktop | 64, 6 s, 8.6, 15 | 0, 0 s, 20.0, 15 |
| Near | frames of one size | 0, 0 s, 20.0, 17 | 0, 0 s, 20.0, 17 |
| Near, a host held up for 15 ms every 25 | a film | 0, 0 s, 20.0, 32 | 0, 0 s, 20.0, 28 |
| Near, a host held up for 15 ms every 25 | a desktop | 47, 0 s, 20.0, 23 | 0, 0 s, 20.0, 22 |
| Near, a host held up for 15 ms every 25 | frames of one size | 0, 0 s, 20.0, 26 | 0, 0 s, 20.0, 24 |
| Near, 8 Mbit/s for 80 ms every 4 s | a film | 39, 43 s, 5.2, 52 | 0, 0 s, 20.0, 23 |
| Near, 8 Mbit/s for 80 ms every 4 s | a desktop | 107, 11 s, 6.2, 17 | 0, 0 s, 20.0, 17 |
| Near, 8 Mbit/s for 80 ms every 4 s | frames of one size | 239, 47 s, 5.2, 30 | 2, 5 s, 14.0, 20 |
| Near, 8 Mbit/s for 200 ms every 5 s | a film | 42, 44 s, 4.4, 60 | 16, 40 s, 5.8, 61 |
| Near, 8 Mbit/s for 200 ms every 5 s | a desktop | 188, 35 s, 6.0, 18 | 102, 41 s, 6.1, 22 |
| Near, 8 Mbit/s for 200 ms every 5 s | frames of one size | 226, 46 s, 5.7, 33 | 51, 44 s, 5.8, 26 |
| 50 Mbit/s, 4 ms, room for 32 kB | a film | 28, 0 s, 20.0, 49 | 0, 0 s, 20.0, 36 |
| 50 Mbit/s, 4 ms, room for 32 kB | a desktop | 104, 4 s, 13.7, 9 | 0, 0 s, 20.0, 9 |
| 50 Mbit/s, 4 ms, room for 32 kB | frames of one size | 258, 0 s, 20.0, 28 | 0, 0 s, 20.0, 15 |
| 10 Mbit/s, 5 ms | a film | 169, 50 s, 7.8, 109 | 21, 50 s, 6.6, 106 |
| 10 Mbit/s, 5 ms | a desktop | 278, 50 s, 7.8, 15 | 138, 50 s, 7.8, 49 |
| 10 Mbit/s, 5 ms | frames of one size | 431, 50 s, 7.8, 58 | 40, 50 s, 6.6, 51 |
| 2.5 Mbit/s, 5 ms | a film | 148, 50 s, 1.4, 160 | 13, 50 s, 1.6, 117 |
| 2.5 Mbit/s, 5 ms | a desktop | 169, 50 s, 1.4, 52 | 114, 50 s, 2.0, 71 |
| 2.5 Mbit/s, 5 ms | frames of one size | 525, 50 s, 1.4, 105 | 26, 50 s, 1.7, 69 |
| 2.5 Mbit/s, 30 ms | a film | 55, 50 s, 1.4, 107 | 53, 50 s, 1.4, 106 |
| 2.5 Mbit/s, 30 ms | a desktop | 8, 50 s, 2.0, 66 | 9, 50 s, 2.0, 66 |
| 2.5 Mbit/s, 30 ms | frames of one size | 60, 50 s, 1.7, 63 | 60, 50 s, 1.7, 62 |
| 2.5 Mbit/s, 260 ms | a film | 4, 50 s, 1.0, 234 | 4, 50 s, 1.0, 234 |
| 2.5 Mbit/s, 260 ms | a desktop | 0, 50 s, 1.5, 150 | 0, 50 s, 1.5, 150 |
| 2.5 Mbit/s, 260 ms | frames of one size | 123, 50 s, 1.2, 248 | 78, 50 s, 1.2, 245 |

A film that is stopped after ten seconds, on a host that pauses for 400 ms
every one or two seconds: 278 left out, 24 s, 0.2 Mbit/s before; 0 seconds and
20 Mbit/s after.

The differences of a few frames between two sides on a narrow link are what
runs of one side differ by when a detail changes.

**On real sockets**, a link of 20 Mbit/s and 5 ms by `cast-impair`, and a stream
of three fifths of what the connection says it carries: 33% of its frames were
sent before, and more than 90% now. With the window alone as it was, 56%, and
with what may be in flight alone as it was, 67%.

Each rule was taken out in turn, and tests failed for each.

**Not measured yet**: a host with NVENC, `cast-link` and a client end to end,
as in [ADR 0039](0039-an-encoder-that-keeps-to-its-rate.md). The two tests of
[ADR 0019](0019-congestion-control-for-video.md) over a distant link and a
narrow one pass as they did.

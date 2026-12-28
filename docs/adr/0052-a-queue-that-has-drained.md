# 0052. A queue that has drained

- Status: accepted
- Date: 2026-12-28
- Refines: 0037 (what the newest round trip says, and what counts as time a
  path was busy)

## Context

`a_connection_whose_queue_drained_carries_every_frame_again_within_a_second`
failed on the Windows runner of CI in two runs of 2026-12-28. The machine
had not paused, and the numbers were nearly the same both times: 67% of the
frames sent and 522,670 bits a second found, and 63% and 526,536.

**One lost acknowledgement held a stream back for as long as the queue had
been.** Whether a connection is congested goes by the round trip of the
packet sent last of those acknowledged
([ADR 0037](0037-a-connection-that-keeps-to-its-path.md)). After a burst
that is what its last packet waited, 1.2 s in this test, and it stood until
a packet sent after the queue was acknowledged. A source that heeds it sends
one frame and waits for that answer. The answer is one datagram of 33
bytes. If the path loses it, nothing else is on its way to say that the
queue is gone: the source waited 1.2 s, until the frame no longer counted
as in flight, sent one more, and waited a round trip for that one. A real
path loses two packets in a thousand.

Losing that one datagram on purpose, on Linux, gave 60% to 67% of the
frames sent and 523,324 to 529,674 bits a second in each of the 35 runs, of
42, whose start had doubled its rate once: the two failures of CI, to the
percent. That one was lost on CI is inferred from this: nothing there says
so, nor what lost it. The relay of the tests gives up its receive every
50 ms, which was suspected of losing datagrams on Windows before, and lost
none of 1,920 sent about then.

**Time in which the path stood idle was counted as time it was busy.** The
same test failed on Linux too, with nothing to do beside twelve runs of it:
in 2 runs of 48, and in 3 of 48 with the timers of QUIC as coarse as those
of Windows. 57% to 83% of the frames were sent, at a fourth of the link's
rate or less. The rate that comes
through a queue is taken from the bytes of each batch of acknowledgements
whose newest packet met a queue, over the time since the batch before. ADR
0037 took such a packet to have found the path busy since then. Two kinds
had not:

- what sets a connection up, 200 bytes that a peer answers when it is ready
  to, 180 ms after the answer before;
- a packet sent after a silence and acknowledged a few milliseconds more
  than 30 late, because it was alone and its peer waited for a second one.

One of them among the first batches of a round trip made a link of 125 kB a
second look like one of 28.

## Decision

**A queue is gone once less is in flight than the path holds without one.**
When acknowledgements come, the controller is told what is still in flight.
If the path carries that in half its shortest round trip, or in 25 ms if
that is longer, the newest round trip is taken to be the shortest. Half,
because the rate may be up to twice what the path carries. While the rate
still doubles it may be more, and then only the 25 ms count.

**A path was busy with a batch only from when its first packet came.** If
that packet would have come back, without a queue, after the batch before
it did, the path stood idle until then: the time counts from there, without
the bytes of that packet. A batch of no more than one packet's bytes counts
for nothing.

**Alternatives ruled out**

- A longer patience in the test, or a run made again: the stream did stand
  still for more than a second.
- Letting a frame go every shortest round trip while no answer comes: with
  a queue that is still there it adds to it, and it still costs a round
  trip for each answer lost.
- Forgetting the queue when nothing at all is in flight: a source that
  streams always has a frame or two on their way when the last of the
  queue is acknowledged. It was the first form of this fix, with 25 ms on
  every path, and 19 runs of 24 still held frames back for a round trip.

## Consequences

- A stream goes on as soon as the last packets of a queue are acknowledged,
  and no longer waits a round trip for the first one after them.
- A queue that others fill on the same path no longer holds a source back
  once its own packets are acknowledged: it sends for a round trip before
  it sees that queue again. The rate still comes down by it.
- On a path so narrow that its packets are acknowledged one at a time, below
  some 400 kbit/s, a queue brings the rate down by 15% a round trip and not
  at once to what came through.

## Measured

On 2026-12-28. The two tests of a drained queue, on Linux beside 32 busy
loops:

| Test | Before | After |
| --- | --- | --- |
| `a_connection_whose_queue_drained_...` | 2 of 60 failed (57% and 63% sent) | 0 of 60, and 0 of 20 on the final code |
| `a_queue_that_drained_holds_no_frame_back_...` | 24 of 24 failed (no busy loops) | 0 of 24, and 0 of 20 on the final code |

A stream of 32 s through `cast-link --rate 2.5 --delay 130`, the test
pattern at 1080p with `--bitrate 20`, before and after in turn on one
machine. Frames shown, frames lost, and the median of the latency the
client reports each second, from its sixth:

| Lost | | Shown | Lost | Latency, ms | Worst second, frames |
| --- | --- | --- | --- | --- | --- |
| 1 in 500 | before | 1702, 1710, 1631 | 3, 0, 0 | 218, 190, 204 | 14, 13, 13 |
| | after | 1689, 1686, 1673 | 0, 1, 0 | 217, 183, 215 | 17, 17, 13 |
| 1 in 50 | before | 1646, 1669, 1751, 1704 | 0, 0, 0, 0 | 162, 162, 164, 162 | 12, 13, 12, 14 |
| | after | 1689, 1731, 1703 | 0, 0, 0 | 162, 164, 162 | 13, 10, 10 |

No difference shows beyond that between runs: what ADR 0037 brought is
kept, and a stream like this one gains nothing that can be seen. A fourth
run of the last row was stopped twice over by the script that ran it, and
its client did not say its totals.

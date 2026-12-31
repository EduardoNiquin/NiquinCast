# 0024. A link on time, and a machine that pauses

- Status: accepted; refined by 0037 (acknowledgements that a pause held up
  say nothing of what the path carries) and 0086 (late packets of a sender
  that uses little of its rate)
- Date: 2026-12-21
- Refines: 0019 (the two tests of the rate a stream finds) and 0023 (how
  the link of the relay keeps time)

## Context

The two tests of [ADR 0019](0019-congestion-control-for-video.md) that
stream through the relay failed together in 2 of the first 7 runs of CI on
Windows, and never on Linux. Two runs of CI with diagnostics in the tests,
on the runner of Windows (2 processors) and of Linux, found two causes and
ruled out others.

**The link of the relay lost time on Windows.** Its thread sleeps for as
long as a datagram holds the link, 2.08 ms for a full packet at 600 KB/s,
and the next datagram started when the thread woke. On the runner such a
sleep lasted 2.5 ms; on Linux 2.14. The link of 600 KB/s carried at most
495 KB/s there, while the stream of the test needs 480 and the overhead of
QUIC; whenever the machine paused it carried less (340 KB/s in one run).

**The machine paused the test.** In episodes of several seconds, every
thread of the test was held up for 40 to 430 ms, several times a second,
and once a timer of 1 ms took 987 ms. Every failure came in such an
episode, and no run without one failed:

| Windows, as it was | runs | failed | longest the sender was held up, in each failing run |
|---|---|---|---|
| beside the other tests of the crate | 6 | 0 | |
| the two tests alone | 4 | 2 | 41 ms (with the link short of its rate), 195 ms |
| one test at a time | 2 | 1 | 371 ms |

A packet the machine holds up comes back late. The controller takes a
smoothed round trip more than 30 ms above the shortest for a queue, backs
off by 15%, and a back-off ends its start: one pause of 371 ms in the first
second left a stream at 101 KB/s, growing by 5% a round trip, and it sent
71% of its frames. On Linux, the runner never held a test up for more than
3 ms.

Ruled out:

- **The tests beside them.** The failures came with the two tests alone and
  with one alone; none in the six runs beside the whole crate. On Linux the
  crate passed on one core, 5 runs of 5, and on two cores shared with four
  busy loops, 2 of 2.
- **The coarse timers of Windows.** A condition variable, a channel and
  tokio wait at least 15.6 ms there for 1 ms, but the link of the relay and
  the sender of the test wait on `thread::sleep`, which Rust's standard
  library makes precise on Windows (1.5 ms for 1). Outside the episodes the
  sender woke within a few milliseconds of its time.

**Reproduced on Linux** by freezing the process of the tests with
`SIGSTOP` and `SIGCONT`, on two cores, as the runner did. The tests failed
as they did there, with 9% to 88% of the frames sent.

## Decision

**The link of the relay keeps its own time.** A datagram starts when it
came, or when the one before it was through if that is later, and not when
the thread of the link gets to it. It arrives its delay after that start.
A thread that wakes late sends at once what the link would have carried
meanwhile, so the link carries its rate however late its thread runs.

**A run of these tests that the machine paused is measured again.** A
thread of the test wakes every millisecond and notes the longest it was
held up. A run that fails its bounds, and that the machine held up for
longer than the controller takes for a queue, 30 ms, is measured again, in
three runs at most. A run that fails without such a pause fails at once.
The bounds are unchanged, and a run that meets them under a pause passes.
The message of a failure says, for each run, what was wrong and how long
the machine paused it.

**The controller is unchanged.** It takes a machine that pauses for longer
than 30 ms for a queue, as ADR 0019 says it takes a path whose round trip
jitters by more. Taking the shortest round trip of a round for the queue,
instead of the smoothed one, was tried: under pauses on Linux it found the
rate of the distant link more often, in 5 runs of 10 against 2, and let the
frames of the narrow link wait 314 to 381 ms in 7 of 10, where the test
allows 250. Left for later in the roadmap.

## Consequences

- On Windows the relay carries the rate it is given, in the tests and in
  `cast-link`.
- While the thread of the link is behind, the queue holds what the link
  would have carried meanwhile. A pause longer than the queue takes to fill
  drops datagrams that a link would have carried.
- A test takes up to three runs of 8 seconds while the machine pauses it.
  Through a longer episode it fails, and says that the machine paused it.
- A host or a client that pauses for more than 30 ms, often, slows its
  stream down. A real machine under load does. Left for later.
- A relay whose delay varies ([ADR 0029](0029-losses-both-ways-and-a-delay-that-varies.md))
  waits for the next datagram due on a channel, with a timeout, and such a
  wait lasts at least 15.6 ms on Windows: a datagram may leave that much
  after it is due there. No test of the transport uses that relay yet. Left
  for later.

## Measurements

The two tests, each line a run of the test binary. Linux: Fedora 45 on 16
threads, the tests held to cores 0 and 1 with `taskset`, while other builds
ran on the machine. A pause is the whole process frozen.

| Linux | as it was | the link on time | both changes |
|---|---|---|---|
| the whole crate, one core, no pause | 5 of 5 | | 5 of 5 |
| the whole crate, two cores, no pause | 5 of 5 | | 5 of 5 |
| two cores, 40 ms every 0.3 to 1 s | 7 of 8 | 8 of 8 | |
| two cores, 80 ms every 0.3 to 1 s | 1 of 5 | 7 of 8 | |
| two cores, pauses as the runner's, without end | 0 of 10 | 0 of 10 | 1 of 10 |
| the same in episodes of 5 to 15 s, 10 to 30 s apart | 10 of 15 | | 15 of 15 |

In the last line, a test failed 10 times under a pause of 173 to 391 ms,
and passed each time when measured again.

| Windows runner | runs | passed |
|---|---|---|
| as it was (run 50886038747) | 12 | 9 |
| the link on time (the same run) | 12 | 11 |
| both changes (run 50892828777) | 21 | 21 |

In run 50892828777 one run of the two tests failed under a pause of
429 ms, with 35% and 82% of the frames sent, and passed when measured
again, under one of 112 ms.

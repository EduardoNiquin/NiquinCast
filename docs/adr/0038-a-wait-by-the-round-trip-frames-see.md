# 0038. A wait by the round trip frames see

- Status: accepted
- Date: 2026-12-22
- Refines: 0026 (how long a frame waits for the one before it), 0033 (the
  longer wait it left for video on datagrams) and 0036 (when Missing is
  sent, beside repair)

## Context

A frame that arrives before the one it depends on waits for it
([ADR 0026](0026-frames-wait-their-turn.md)). Once it has waited a round
trip and a half and 30 ms, at most 500 ms, the client asks its host for a
frame independent of the one awaited, and waits on for whichever comes
first ([ADR 0033](0033-recovery-from-a-lost-frame.md),
[ADR 0036](0036-nvenc-by-its-own-interface.md)). The round trip is the
shortest of the client's last 16 answers to a ping, some 8 seconds of
them.

Since video travels on datagrams ([ADR 0030](0030-video-on-datagrams.md)),
a frame that parity cannot rebuild is asked for again by the transport an
eighth of a round trip and 10 ms after it is known short, about when the
frame after it arrives, and again after each retry time, a round trip,
25 ms and as much as before, five times in all, by QUIC's smoothed round
trip. The host keeps the last 64 frames to send again, a second of a
stream of 60 frames a second.

An ask that was not needed costs a frame made from an older picture where
NVENC still has one, and a keyframe beyond: on a link of 2.5 Mbit/s and
260 ms, a keyframe. On QUIC's streams, on a path that queued, 39 of 45
keyframes asked for at 1080p were for frames that came 18 to 21 ms after
the ask. On datagrams, ADR 0036 measured 15 of 23 reports of missing
frames for frames still on their way.

## Decision

### When the frame awaited arrives

Measured first, with a client that logged every frame it was handed (a
build for measuring only): host, link and client on the development
machine, `cast-host --test-pattern` at 1080p, `--bitrate 8` over 20 Mbit/s
and `--bitrate 20` over 2.5, the link losing one packet in 50 of those the
host sends, in bursts of five, scattered. From the arrival of the first
frame that waits to the arrival of the frame awaited, one run a link; the
transport's own log says how many requests each took, and in brackets are
times from the moment the transport knew the frame short, from its log,
in the runs below and in ADR 0036's:

| Link | Shortest round trip | Queue the frames found | Came at the first request | At the second | At the third | Asked at |
|---|---|---|---|---|---|---|
| 20 Mbit/s, 30 ms | 30 ms | 3 to 7 ms | 24 to 44 ms, 73 frames | (116 to 117 ms, 3) | | 75 ms |
| 20 Mbit/s, 100 ms | 100 ms | 3 to 7 ms | 92 to 123 ms, 67 frames | 270 ms, 1; (272 ms, 2) | | 180 ms |
| 20 Mbit/s, 260 ms | 260 ms | 2 to 6 ms | 283 to 306 ms, 56 frames | (631 to 638 ms, 7) | | 420 ms |
| 2.5 Mbit/s, 30 ms | 30 ms; 42 in the first second | 3 to 33 ms; 84 to 162 in the first 1.5 s | 30 to 86 ms, 25 frames | 94 ms, 1 | 127 ms at the start, 1 | 75 ms; 93 at the start |
| 2.5 Mbit/s, 260 ms | 260 ms | 2 to 17 ms; 287 to 440 in its stalls | 287 to 306 ms; 172 in a stall | (487 to 648 ms, 3) | (873 and 1,156 ms, in stalls) | 420 ms |

- Losses one in 50 that fall apart are rebuilt by parity at 20 Mbit/s: one
  repair in a run at most, and no frame waits.
- A first repair comes an eighth of a round trip and 10 ms, and a round
  trip of the path then, after the frame is known short: within the wait
  on every clean link. On a path that queues it comes later by the queue,
  which the shortest round trip does not know.
- A second repair comes two round trips and a quarter and 45 ms after the
  frame is known short, and 0 to 5 ms more: 270 ms at 100 ms, 116 at 30,
  631 to 638 at 260. In bursts, one frame in 30 to 100 that the transport
  repairs takes two requests.
- **The round trip frames see is the shortest and the queue the frames
  find on their way**: the time a frame took beyond half the shortest
  round trip, `queue` of the report
  ([ADR 0018](0018-the-way-split-in-two.md)). The client waited by the
  shortest. The last answer to a ping doubles whenever its pong is lost
  and sent again: 65 ms on a link of 30, 207 to 209 on one of 100. QUIC's
  smoothed round trip, on the host, read 450 to 630 ms in the stalls of
  the narrow link of 260 ms.

Of the 15 reports for frames still on their way in ADR 0036's logs, 2 came
with a first repair on a path that queued, 7 with a second repair, and 6
with a third: three at the start of a stream over 2.5 Mbit/s and 30 ms,
three in the stalls of 2.5 Mbit/s and 260 ms. A wait of a round trip and a
half by the round trip frames see would have spared the two, and some of
those at the start; waiting for a second repair spares the others outside the
stalls.

### How long a frame waits

**Until a second repair would have come, by the round trip frames see
then, and 20 ms: two of those round trips and a quarter and 65 ms, at most
a second.**

- The round trip frames see is the shortest the client knows and the
  least queue that the frames which wait found on their way. The least: a
  frame that was itself sent again, or one large enough to take long at
  the rate of the link, took longer than the queue. Until the clocks are
  related the queue is taken to be none, and until the first answer to a
  ping the round trip is 100 ms, as before.
- 20 ms of slack: the timers of both sides; a second repair came up to
  5 ms after the sum of its round trips.
- The wait counts from the arrival of the first frame that waits, as
  before: about when the transport knows that the one before it is short.
- **At most a second:** the host keeps the last 64 frames to send again, a
  second of a stream of 60 frames a second; a frame not here by then is not
  coming. At 260 ms the wait is 650 ms, and it reaches the second beyond
  415 ms of round trip frames see.
- The rest of ADR 0026, 0033 and 0036 holds: the frame waits on for
  whichever comes first, the ask is Missing or a keyframe request as
  before, and again every 500 ms while the client is stuck.

### What a frame lost for good costs then

A frame that the transport gives up is asked for later by as much as the
wait grew: three quarters of a round trip and 35 ms, and two and a quarter
times the queue. 57 ms at 30 ms, 110 at 100, 230 at 260. The picture
stands still that much longer, and the frames that waited for it are
dropped when the answer comes: about seven frames more at 100 ms, at 60
frames a second, and fourteen at 260.

The answer can change too: NVENC refers to a picture before the lost one
while it has made fewer than 15 frames since. A report reaches the host
about three round trips and a quarter, 65 ms and a frame after the loss:
within that reach on round trips up to about 45 ms, where it was about 75
by the same count before. Between them, a frame lost for good costs a
keyframe where it cost a frame made from an older picture.

Measured: over 2.5 Mbit/s and 260 ms, at the start of every stream, where
the link's queue overflows and the transport gives up frame 28, the picture
went on 1,105 to 1,131 ms after the frames that waited began to wait,
where it went on 832 to 866 ms after before: 265 to 275 ms later, and 10
to 13 frames more lost in each run. The transport had given frame 28 up
230 to 300 ms before even the client of before asked. Mid-run, over
20 Mbit/s and 100 ms, a frame given up cost 26 frames where one cost 19,
and over 260 ms one cost 57 frames after; before, one cost 700 ms from the
start of the wait to the picture going on, in a run of the measuring
client.

### Alternatives ruled out

- *A round trip and a half and 30 ms by the round trip frames see*, as the
  roadmap first put it: it spares the asks of a path that queues, and not
  those of a second repair, which are most of them on a clean link.
- *At most 500 ms, as before.* Measured too, on the rows it changes (below):
  at 260 ms a second repair comes at 631 to 648 ms, and 4 asks in the 12
  runs at 260 ms were for such frames, where 3 were before; a frame lost
  for good costs 80 ms more where the bound of a second costs 230, and the
  start of the narrow link lost about 4 frames more in a run where frame 28
  was given up, where the bound of a second loses 10 to 13. The asks are what this
  step is for, and the frames lost at the start belong to a stall that is
  being dealt with apart.
- *The last answer to a ping, or a mean of the answers:* a lost pong
  doubles one, a ping goes every half a second and a round trip, and a
  queue changes within a frame or two. The frames that wait are the latest
  word on the path.
- *QUIC's round trip:* the transport does not expose it
  ([ADR 0026](0026-frames-wait-their-turn.md)), and in the stalls it lags
  the queue.
- *Waiting for a third repair*, three round trips and a half and 100 ms:
  outside the stalls no frame of these runs needed one, and a frame lost
  for good would cost a round trip and 35 ms more again.
- *Being told by the transport that a frame is still being repaired, or
  given up:* the transport gives a frame up after five requests, five
  round trips and three quarters and 185 ms, later than the client asks in
  every case of these runs but the start of a stream over the narrow link,
  where the frames after the lost one came a second late. That stall of
  the connection's rate is being dealt with in the transport and the
  host's rate control; nothing else measured pays for a change of the
  transport's contract, as [ADR 0036](0036-nvenc-by-its-own-interface.md)
  found.

## Consequences

- The client no longer asks for frames that a repair brings: none of the
  27 runs below did, where 10 asks of the 27 runs before were for such
  frames, one of which an answer overtook, so that 14 frames were dropped
  for a frame that came. The host sent 4 keyframes and 6 frames made from
  an older picture fewer.
- A frame lost for good stands the picture still longer, as above, and a
  stream at 45 to 75 ms of round trip recovers from one with a keyframe
  where it recovered with a frame made from an older picture. In the runs
  below these are frames whose repairs the host could not send, grown too
  large for the path; once that is mended in the transport, they are
  rarer.
- Frames that wait hold up to a second of the stream, within the bounds of
  128 frames and 32 MiB, which do not change.
- The wait follows the transport's schedule of requests, which the QUIC
  mapping of the protocol gives. A change of that schedule is a change of
  this wait.

## Measurements

Host, link and client on the development machine, 30 seconds a run, three
runs a link and a side, the three separated by commas; before is the head
of `feat/nvenc-by-its-own-interface` (4698ad9), after is this step. The
host and the link are the same binaries on both sides. 1080p, `--bitrate 8`
over 20 Mbit/s and `--bitrate 20` over 2.5, losses scattered. Totals over
each run, and the worst second of the client's report:

| Link | Client | Asks (for frames that came anyway; given up) | Keyframes, recoveries on the host | Frames shown, lost | Fewest shown, most lost in a second | `queue`: median, worst second | Latency: median, worst second |
|---|---|---|---|---|---|---|---|
| 20 Mbit/s, 30 ms, 1 in 50 | before | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1906, 0, 1906, 0, 1907, 0 | 52, 0, 51, 0, 52, 0 | 3.9, 6, 3.9, 4, 3.9, 5 ms | 46, 49, 45, 47, 45, 47 ms |
|  | **after** | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1907, 0, 1906, 0, 1906, 0 | 52, 0, 52, 0, 52, 0 | 3.9, 4, 3.9, 6, 3.9, 4 ms | 46, 48, 47, 49, 46, 48 ms |
| 20 Mbit/s, 100 ms, 1 in 50 | before | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1894, 0, 1894, 0, 1894, 0 | 48, 0, 48, 0, 48, 0 | 4.0, 5, 4.0, 4, 4.0, 5 ms | 81, 102, 80, 94, 81, 118 ms |
|  | **after** | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1894, 0, 1847, 0, 1892, 0 | 48, 0, 48, 0, 46, 0 | 3.9, 4, 3.9, 4, 3.9, 4 ms | 81, 83, 82, 83, 82, 83 ms |
| 20 Mbit/s, 260 ms, 1 in 50 | before | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1858, 0, 1819, 0, 1858, 0 | 31, 0, 17, 0, 31, 0 | 4.0, 24, 3.9, 53, 4.0, 24 ms | 161, 185, 161, 278, 161, 184 ms |
|  | **after** | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1858, 0, 1858, 0, 1830, 0 | 31, 0, 31, 0, 31, 0 | 3.9, 28, 3.9, 28, 4.0, 28 ms | 161, 188, 161, 186, 161, 188 ms |
| 20 Mbit/s, 30 ms, 1 in 50 in bursts of 5 | before | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1850, 0, 1906, 0, 1906, 0 | 47, 0, 50, 0, 49, 0 | 7.8, 11, 7.9, 12, 8.0, 11 ms | 50, 53, 51, 55, 51, 55 ms |
|  | **after** | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1906, 0, 1851, 0, 1905, 0 | 50, 0, 50, 0, 50, 0 | 8.3, 13, 8.3, 11, 8.2, 11 ms | 52, 59, 53, 56, 52, 55 ms |
| 20 Mbit/s, 100 ms, in bursts | before | 2 (1; 1), 0 (0; 0), 2 (1; 1) | 3, 0, 1, 0, 3, 0 | 1875, 19, 1894, 0, 1875, 19 | 40, 19, 46, 0, 40, 19 | 26.3, 60, 25.1, 36, 26.6, 60 ms | 115, 180, 110, 122, 111, 152 ms |
|  | **after** | 1 (0; 1), 0 (0; 0), 0 (0; 0) | 2, 0, 1, 0, 1, 0 | 1866, 26, 1894, 0, 1894, 0 | 44, 26, 46, 0, 46, 0 | 25.3, 58, 25.8, 36, 25.8, 35 ms | 109, 155, 115, 135, 112, 126 ms |
| 20 Mbit/s, 260 ms, in bursts | before | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1847, 0, 1840, 0, 1845, 0 | 17, 0, 17, 0, 18, 0 | 120.2, 164, 120.8, 164, 115.4, 151 ms | 308, 358, 312, 359, 312, 350 ms |
|  | **after** | 0 (0; 0), 0 (0; 0), 1 (0; 1) | 1, 0, 1, 0, 2, 0 | 1841, 0, 1841, 0, 1783, 57 | 17, 0, 17, 0, 17, 57 | 118.3, 157, 120.0, 166, 127.6, 258 ms | 311, 366, 330, 371, 329, 504 ms |
| 2.5 Mbit/s, 30 ms, in bursts | before | 1 (1; 0), 3 (2; 0), 1 (1; 0) | 1, 1, 1, 3, 1, 1 | 1805, 0, 1791, 0, 1764, 0 | 18, 0, 18, 0, 15, 0 | 11.0, 103, 11.0, 103, 16.0, 82 ms | 51, 187, 51, 186, 62, 322 ms |
|  | **after** | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1747, 0, 1808, 0, 1767, 0 | 17, 0, 18, 0, 18, 0 | 15.0, 109, 13.1, 101, 14.4, 101 ms | 56, 194, 54, 188, 56, 185 ms |
| 2.5 Mbit/s, 260 ms, 1 in 50 | before | 1 (0; 1), 2 (1; 1), 1 (0; 1) | 2, 0, 2, 1, 2, 0 | 1449, 20, 1446, 31, 1536, 19 | 4, 20, 8, 17, 4, 19 | 9.4, 388, 8.7, 377, 8.2, 287 ms | 168, 706, 163, 654, 164, 1044 ms |
|  | **after** | 1 (0; 1), 1 (0; 1), 1 (0; 1) | 2, 0, 2, 0, 2, 0 | 1521, 29, 1459, 32, 1441, 32 | 0, 29, 0, 32, 0, 32 | 8.5, 324, 8.0, 441, 7.6, 680 ms | 166, 527, 163, 626, 164, 899 ms |
| 2.5 Mbit/s, 260 ms, 1 in 500 | before | 1 (0; 1), 2 (1; 1), 2 (1; 1) | 2, 0, 3, 0, 3, 0 | 1480, 19, 1494, 24, 1415, 18 | 5, 19, 7, 24, 9, 18 | 38.4, 378, 37.5, 642, 56.0, 590 ms | 199, 692, 198, 909, 223, 824 ms |
|  | **after** | 1 (0; 1), 1 (0; 1), 1 (0; 1) | 2, 0, 2, 0, 2, 0 | 1528, 31, 1538, 31, 1452, 36 | 0, 31, 0, 31, 0, 36 | 22.5, 301, 39.8, 363, 26.4, 329 ms | 183, 647, 212, 549, 221, 514 ms |

- Over the whole of the 27 runs: 18 asks before, of which 10 for frames
  that came anyway (one at the very moment of its ask), and 8 after, all
  for frames that the transport gave up; 39 keyframes and 6 frames made
  from an older picture before, 35 and none after. Frames shown, 47,954
  and 47,940.
- Frames lost, 169 before and 274 after: 117 and 191 in the first five
  seconds of the narrow link of 260 ms, where the connection overshoots
  the link and the host sends nothing for a second (the roadmap), and
  where frame 28 is given up in every run, as above. After the first five
  seconds, 52 and 83: frames given up mid-run, 38 at 100 ms in two runs
  before and 26 in one after, and 57 at 260 ms in one run after; and 14
  frames before that an answer overtook. The runs a frame is given up in
  differ from side to side.
- The frames given up mid-run, at 100 and 260 ms, had been asked for five
  times, three at 260 ms where the host no longer kept them for the last
  two, and the host's log counts every request answered in full, with no
  datagram dropped by the link's queue and 2% of them lost on it. The
  answers never left the host: each fell at the same millisecond as
  datagrams dropped because they had grown too large for the path, 1,309
  to 1,401 bytes, in every run that gave a frame up and in no other. It
  is the fault [ADR 0036](0036-nvenc-by-its-own-interface.md) saw cost 43
  frames, and the transport's to mend.
- The fewest frames shown and the highest latency in a second over the
  narrow link of 260 ms are those of its stalls, at the start and every
  ten seconds or so, on both sides. Over 2.5 Mbit/s and 30 ms the host
  left out 103 to 165 frames on both sides, which is why frames shown
  vary; the client showed all it was sent but six or seven.

The bound of 500 ms, on the links where it makes a difference:

| Link | Client | Asks (for frames that came anyway; given up) | Keyframes, recoveries on the host | Frames shown, lost | Fewest shown, most lost in a second | `queue`: median, worst second | Latency: median, worst second |
|---|---|---|---|---|---|---|---|
| 20 Mbit/s, 260 ms, 1 in 50 | at most 500 ms | 0 (0; 0), 0 (0; 0), 0 (0; 0) | 1, 0, 1, 0, 1, 0 | 1829, 0, 1858, 0, 1858, 0 | 29, 0, 31, 0, 31, 0 | 3.9, 11, 3.9, 28, 5.7, 25 ms | 163, 166, 162, 188, 168, 196 ms |
| 20 Mbit/s, 260 ms, in bursts | at most 500 ms | 3 (2; 1), 0 (0; 0), 0 (0; 0) | 4, 0, 1, 0, 1, 0 | 1768, 49, 1818, 0, 1840, 0 | 16, 48, 18, 0, 17, 0 | 118.7, 326, 113.4, 150, 119.3, 161 ms | 330, 554, 345, 442, 366, 429 ms |
| 2.5 Mbit/s, 30 ms, in bursts | at most 500 ms | 0 (0; 0), 0 (0; 0), 0 (0; 0) +2 | 1, 0, 1, 0, 1, 2 | 1819, 0, 1760, 0, 1696, 0 | 22, 0, 18, 0, 23, 0 | 13.4, 67, 11.8, 52, 14.7, 44 ms | 55, 140, 58, 147, 63, 195 ms |
| 2.5 Mbit/s, 260 ms, 1 in 50 | at most 500 ms | 1 (0; 1), 2 (0; 2), 1 (0; 1) | 2, 0, 2, 1, 2, 0 | 1427, 25, 1554, 6, 1424, 26 | 0, 25, 7, 6, 5, 26 | 9.0, 676, 8.6, 191, 8.8, 394 ms | 165, 904, 169, 568, 167, 832 ms |
| 2.5 Mbit/s, 260 ms, 1 in 500 | at most 500 ms | 2 (1; 1), 1 (1; 0), 1 (0; 1) | 3, 0, 2, 0, 2, 0 | 1479, 27, 1462, 10, 1430, 27 | 6, 27, 5, 10, 1, 27 | 59.2, 505, 18.6, 531, 56.3, 716 ms | 227, 743, 185, 763, 238, 3172 ms |

- The two asks marked `+2` came from a decoder that fell behind while the
  machine was loaded by others' builds, a load average of 13: frames left
  out to catch up, not the wait. The run was made again, and so were they.

### On the transport of ADR 0037

Both sources of frames lost for good in the runs above were faults of the
transport, which [ADR 0037](0037-a-connection-that-keeps-to-its-path.md)
mends: the connection no longer overshoots a narrow link at the start of a
stream, and no datagram is refused. Measured again on that transport, the
same host and link on both sides, runs interleaved, 32 seconds a run, three
runs a link and a side; before is the wait of a round trip and a half and
30 ms:

| Link | Client | Asks | Keyframes, recoveries on the host | Frames shown, lost | Latency: median, worst second |
|---|---|---|---|---|---|
| 20 Mbit/s, 100 ms, in bursts | before | 0, 1, 1 | 1, 0, 2, 0, 2, 0 | 1888, 0, 1889, 0, 1890, 0 | 120, 134, 117, 156, 116, 152 ms |
|  | **after** | 0, 0, 0 | 1, 0, 1, 0, 1, 0 | 1887, 0, 1885, 0, 1886, 0 | 118, 155, 118, 155, 118, 154 ms |
| 20 Mbit/s, 260 ms, in bursts | before | 1, 2, 1 | 2, 0, 3, 0, 2, 0 | 1821, 7, 1800, 13, 1823, 2 | 333, 444, 325, 447, 322, 435 ms |
|  | **after** | 0, 0, 0 | 1, 0, 1, 0, 1, 0 | 1845, 0, 1845, 0, 1844, 0 | 335, 538, 332, 513, 336, 638 ms |
| 2.5 Mbit/s, 30 ms, in bursts | before | 2, 0, 2 | 1, 2, 1, 0, 1, 2 | 1831, 0, 1826, 0, 1833, 0 | 53, 120, 52, 103, 52, 116 ms |
|  | **after** | 0, 0, 0 | 1, 0, 1, 0, 1, 0 | 1826, 0, 1845, 0, 1828, 0 | 53, 120, 52, 108, 54, 117 ms |
| 2.5 Mbit/s, 260 ms, 1 in 50 | before | 0, 0, 0 | 1, 0, 1, 0, 1, 0 | 1745, 0, 1652, 0, 1632, 0 | 163, 604, 162, 365, 162, 546 ms |
|  | **after** | 0, 0, 0 | 1, 0, 1, 0, 1, 0 | 1727, 0, 1731, 0, 1680, 0 | 162, 567, 162, 566, 162, 577 ms |

- No frame was given up by the transport and no datagram refused, on
  either side.
- With the wait of before the client asked for 10 frames in 12 runs, every
  one for a frame that then came, and lost 22 frames to the answers; the
  host sent 5 keyframes and 4 frames made from an older picture for them.
  With this wait it asked for none and lost none.
- Over 260 ms in bursts the worst second is later, 513 to 638 ms where
  435 to 447: the frames that waited for a second repair are shown late,
  where they were left out for the frame that answered the ask.

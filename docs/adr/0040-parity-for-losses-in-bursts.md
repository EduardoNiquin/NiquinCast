# 0040. Parity for losses in bursts

- Status: accepted
- Date: 2026-12-23; measured again on 2026-12-28
- Refines: 0030 (how much parity a message gets, and what the sender
  knows of bursts), 0037 (what datagrams of 1,200 bytes cost in bursts)

## Context

Parity was sized for losses that fall apart
([ADR 0030](0030-video-on-datagrams.md)): the least that leaves a message
short once in a hundred times, were its fragments lost independently at
the share the connection saw lost over the last second or two. With
datagrams of 1,200 bytes ([ADR 0037](0037-a-connection-that-keeps-to-its-path.md))
a frame of 1080p is 7 to 14 of them with 2 of parity at 2% of losses, and
one of 720p 4 to 6 with 1. A burst of five takes more of such a frame than
its parity covers, and the frame is asked for again: a round trip or two,
for it and the frames after it.

**What the bursts cost.** On `main` as it was when this step began (5594031), host, `cast-link` and
client on the loopback interface, a 1080p test pattern at `--bitrate 8`
over 20 Mbit/s that loses one packet in 50
(`--lose-one-in 50 --scatter-losses`) needed no repair at all in 32 s, at
30, 100 or 260 ms there and back. In bursts of five
(`--in-bursts-of 5`), the same share, it needed 89 to 95 a run, and its
median from capture to presentation was 331 to 344 ms at 260 ms where
scattered it was 161; 115 to 119 at 100 ms where 80 to 82; 52 to 54 at
30 ms where 46. The link loses the same datagrams in every run, so the
counts barely move. The first request for each frame says how many
fragments it lacked: 3 for 168 of 267 frames in three runs at 260 ms, a
run of five against 2 of parity; 1 or 2 for 91, a run that two frames
shared; 4 for 8, frames with 1 of parity. At 720p (`--bitrate 4`) 55 to 64
frames a run were repaired in bursts, 0 or 1 scattered, and the median was
237 to 244 ms where 153 to 155.

A run with the client's every fragment in the log (a diagnostic build,
not kept) showed what a burst does to messages: of 1,891 frames at
260 ms, its start left out, 121 lost something and 90 more than their
parity (the client put 89 together from what was sent again); the runs
of lost fragments in the order sent were 82 of five, 3 of four, 1 of
three and 1 of two. Scattered, 429 frames lost something, 424 of them
one fragment, and none was short.

**What the sender can know.** Two things reach the host without a change
of the wire.

- *The requests.* A first request names as many places as the frame
  lacks, so its parity and those places are what it lost. But only frames
  that lost more than their parity are asked for: 90 of the 121 hit, and
  none of those whose parity held. Once parity covers the bursts the
  requests stop, and what they said fades; sized by them, parity would
  come and go.
- *QUIC's acknowledgements.* QUIC finds every lost packet, whether parity
  covered it or not, and tells the congestion controller the bytes lost
  and when the newest of them was sent, a few packets at a time. A burst
  of five came as two such events, of two packets and three (89 and 85 of
  them in the run above); a scattered loss came alone (436 of 436).
  Grouped by when they came, within 5 ms, the events made 69 runs of
  five of 93 at 1080p but 14 of 54 at 720p, whose frames are further
  apart; within 20 ms, 78 of 81 and 22 of 43, and scattered losses began
  to pair up (29 of 380 at 20 ms, 81 of 328 at 40 ms), more so the more
  packets a stream sends. What tells a run without a window is the order:
  the packets of a burst are lost with no packet acknowledged that was
  sent between them, and QUIC passes every acknowledged packet to the
  controller, with when it was sent, before it looks for losses.

So the QUIC mapping does not need to change: the acknowledgements already
carry what a receiver would report.

## Decision

**The controller counts runs.** A lost packet belongs to the run before it
if neither of these tells them apart:

- *A packet sent between them was acknowledged.* The order of packets is
  that of the times they were sent, which QUIC gives with each
  acknowledgement and each loss. The controller remembers the last 64 such
  times, because what lies between two losses is acknowledged before the
  first of them is found lost.
- *The acknowledgements had reached further more than once since the run was
  last added to.* QUIC finds a packet lost when one sent three or more
  after it is acknowledged, so the rest of a run is found lost with the
  next acknowledgements that reach further. This is what tells losses apart
  among packets that left together, which share one time: often a whole
  frame.

It keeps the bytes lost in each run and adds up their squares. A mark of a
queue, which QUIC reports as a loss of no bytes, is none.

**The sender measures how long the runs are**, over the same one to two
seconds as the share of losses: the bytes of the run each lost byte was in,
on average, over the bytes of the packet each acknowledged byte was in, on
average. Losses that fall apart make it 1, bursts of five 5. Both averages
are over bytes, so that a stream of small and large packets that loses them
apart makes 1 too: over the bytes of the average lost packet, as this step
first had it, one large packet to each small one made it nearly 2. A burst
the path no longer has stops counting two periods later, as losses that
stopped do.

**Parity covers whole runs.** Runs of that length, rounded to a whole
number, are taken to begin at independent places, with the chance that
makes the share lost; one that begins in a message, or up to a run's
length before it, costs the message a run's length of fragments. A
message gets the fewest whole runs of parity with which more runs reach
it no more than once in a hundred times, and no more parity than data,
as before. In runs of one this is the sizing of ADR 0030, to the
fragment. At 2% in runs of five:

| Fragments of data | 1 | 2 | 4 | 8 | 20 | 100 | 600 |
|---|---|---|---|---|---|---|---|
| Parity, losses apart | 1 | 1 | 1 | 2 | 2 | 6 | 21 |
| Parity, runs of five | 1 | 1 | 1 | 5 | 5 | 15 | 35 |

**A message too small to cover a run gets the parity of losses apart.**
One of fewer data than a run's length could have parity as large as
itself and still lose a run that falls inside it. Its frames are those
of a narrow link: over 2.5 Mbit/s and 30 ms in bursts, with the 1080p
test pattern at `--bitrate 20`, frames are of two or three datagrams, and
parity as large as each frame took half of what the host sent; it held
frames back and showed 987 to 1037 in 24 s where this step shows 1316 to
1358 (below).

**What stays.** The wire, its version and the receiver; the target of one
frame in a hundred asked for again; the share of losses and its periods;
the least share until 500 packets have been sent.

**Alternatives ruled out**

- *The receiver reporting its runs*, as a new version of the mapping. It
  would say no more than the acknowledgements say already.
- *Sizing by the requests.* They see only the frames parity did not
  cover (90 of 121), and none once it does: parity would rise and fall.
- *Grouping the losses QUIC reports by when they came.* By the numbers
  above, a window short enough for a stream of many packets splits the
  bursts of a stream of few.
- *A stricter target with losses taken to fall apart.* At 2%, one frame
  in ten thousand gives a frame of 8 to 14 fragments 3 or 4 of parity,
  still short of a run of five, and costs every link that loses packets
  apart; ADR 0030 found that it kept no frame sooner there.
- *Parity as large as the data for messages smaller than a run*, whatever
  the link has room for: this step with that one choice, in two of the rows
  below ("full"). At 720p over 20 Mbit/s and 260 ms, a link
  with room to spare, it is better: 157, 211 and 157 ms from capture to
  presentation where this step takes 215 to 220, for 4.6 Mbit/s on the wire
  instead of 3.9. Over 2.5 Mbit/s and 30 ms, which the stream fills, it
  costs almost a quarter of the frames. Which of the two a link is, the sender
  would have to judge by what the connection carries; that is in the
  roadmap.
- *Runs told by the order of the times of sending alone*, and measured in
  the bytes of the average lost packet, as this step first had it. Packets
  that left together have one time, and what was acknowledged before a loss
  was found was forgotten: with one packet in 12 lost at scattered places
  it measured runs of 2.5 where QUIC's own list of lost packets had 1.01,
  and the stream took 1.68 times its video on the wire instead of 1.40.
- *More parity than data.* A receiver of this mapping refuses it; it
  would be a new version, for frames of 720p and smaller over a link with
  room to spare.

## Consequences

- Bursts no longer cost a 1080p stream over a link with room for it: it
  takes the same time as with losses that fall apart, within a few
  milliseconds, and needs one or two repairs in 24 s instead of 65 to 73.
  At 260 ms it no longer loses the 10 to 21 frames it lost. A second with
  a repair still shows there: the worst took 176 to 244 ms on average,
  where scattered losses made it 167 to 176.
- It pays for that with a quarter more on the wire, 7.8 Mbit/s where it
  took 6.2, for as long as the bursts last and two seconds more. Where
  losses fall apart nothing changes.
- At 720p and `--bitrate 4` the gain is partial: frames are of four to six
  datagrams, and those of four have no parity for a run. Latency over
  260 ms falls from 239 to 255 ms to 215 to 220, where scattered losses
  take 156 to 162, for a third more on the wire.
- Over 2.5 Mbit/s and 30 ms it does not pay for itself. Few frames are long
  enough to cover a run, and what theirs takes comes from the others: 28 to
  35 repairs in 24 s instead of 33 to 39, the same latency, and one frame
  in a hundred fewer, 1333 on average where 1350, which is about as much as
  runs differ among themselves.
- The length is an average over the packets lost. Where long and short runs
  mix, the longest exceed it, and frames hit by them are asked for again.
- Losses that fall apart are now and then taken for a pair, where one batch
  of acknowledgements says both: at 40 Mbit/s and one packet in 50 the
  length measured was 1.06, and 1.24 at most. It is rounded to 1 below 1.5.
- Bursts so rare that fewer than one message in a hundred meets one get no
  parity, where losses taken to fall apart at the same share gave one
  fragment.
- Each message asks the connection for a copy of its controller, as the two
  other questions a host asks for each frame do. A copy takes about 0.13 µs.

## Measurements

All on the development machine, host with NVENC, `cast-link` and
`cast-client --no-window` on the loopback interface, `cast-host
--test-pattern`, 24 s a run, one run at a time. "Before" is `main` with
[ADR 0041](0041-a-start-judged-by-what-came-through.md) (5dfcecc),
"after" this step; "full" is the variant ruled out above. The sides took
turns, and which went first changed from round to round. Every link loses
one packet in 50 (`--lose-one-in 50 --scatter-losses`), one at a time or
five in a row (`--in-bursts-of 5`), the same ones in every run; times are
there and back, and bitrates megabits a second.

Each cell lists the runs. Frames and repairs are the client's. Latency is
from capture to presentation: the median, and the worst, of the client's
averages of each second, the first two left out. "Path and wait" is the
part of it that the network makes, the way and the wait for frames before,
as the median of the same seconds. "Sent over video" is what the host
sends, parity, headers and repairs included, over the video in it.

| Stream and link | | Frames shown | Lost | Repaired | Latency, ms | Worst second, ms | Path and wait, ms | Sent over video | On the wire, Mbit/s |
|---|---|---|---|---|---|---|---|---|---|
| 1080p at 8, 20 Mbit/s, 30 ms, in fives | before | 1425, 1425, 1425 | 0, 0, 0 | 71, 68, 67 | 59, 60, 61 | 70, 72, 75 | 24, 25, 25 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
|  | after | 1425, 1425, 1425 | 0, 0, 0 | 1, 1, 2 | 52, 51, 52 | 53, 51, 56 | 20, 20, 19 | 1.54, 1.54, 1.54 | 7.9, 7.8, 7.8 |
| The same, 100 ms, in fives | before | 1405, 1404, 1404 | 0, 0, 0 | 69, 67, 73 | 130, 133, 130 | 154, 165, 152 | 81, 82, 82 | 1.22, 1.23, 1.22 | 6.2, 6.3, 6.2 |
|  | after | 1409, 1411, 1411 | 0, 0, 0 | 1, 1, 2 | 90, 87, 85 | 92, 88, 105 | 55, 54, 54 | 1.54, 1.54, 1.54 | 7.8, 7.9, 7.8 |
| The same, 260 ms, in fives | before | 1303, 1279, 1310 | 10, 10, 21 | 65, 65, 65 | 414, 368, 385 | 530, 441, 573 | 263, 259, 259 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
|  | after | 1378, 1373, 1373 | 0, 0, 0 | 1, 2, 2 | 172, 167, 167 | 176, 244, 241 | 135, 134, 135 | 1.54, 1.54, 1.54 | 7.8, 7.9, 7.8 |
| 720p at 4, 20 Mbit/s, 260 ms, in fives | before | 1370, 1371, 1370 | 0, 0, 0 | 37, 43, 39 | 239, 243, 255 | 421, 417, 456 | 197, 200, 204 | 1.27, 1.27, 1.27 | 2.9, 3.0, 2.9 |
|  | after | 1388, 1385, 1368 | 0, 0, 0 | 16, 22, 24 | 215, 220, 215 | 304, 267, 301 | 179, 184, 182 | 1.67, 1.68, 1.68 | 3.9, 3.9, 3.9 |
|  | full | 1376, 1385, 1385 | 0, 0, 0 | 12, 19, 13 | 157, 211, 157 | 250, 262, 263 | 133, 178, 132 | 1.98, 1.98, 1.98 | 4.6, 4.6, 4.6 |
| 1080p at 20, 2.5 Mbit/s, 30 ms, in fives | before | 1327, 1367, 1343, 1349, 1355, 1356 | 0, 0, 0, 0, 0, 0 | 35, 35, 33, 39, 37, 36 | 62, 60, 60, 60, 60, 60 | 107, 82, 85, 79, 72, 81 | 30, 27, 28, 30, 30, 30 | 1.35, 1.35, 1.36, 1.34, 1.34, 1.34 | 1.9, 2.0, 2.0, 2.0, 2.1, 2.1 |
|  | after | 1358, 1328, 1316, 1319, 1324, 1351 | 0, 0, 0, 0, 0, 0 | 28, 33, 34, 29, 35, 33 | 73, 61, 63, 57, 59, 56 | 84, 81, 133, 72, 72, 70 | 32, 30, 29, 26, 28, 28 | 1.42, 1.45, 1.43, 1.41, 1.42, 1.42 | 2.1, 2.0, 2.0, 1.9, 1.9, 1.9 |
|  | full | 987, 1037, 1033 | 0, 0, 0 | 19, 19, 22 | 87, 78, 83 | 98, 93, 101 | 37, 37, 40 | 1.98, 2.02, 2.00 | 2.1, 2.2, 2.2 |
| 1080p at 8, 20 Mbit/s, 30 ms, scattered | before | 1425, 1425, 1425 | 0, 0, 0 | 0, 0, 0 | 51, 51, 51 | 52, 52, 52 | 19, 19, 19 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
|  | after | 1425, 1425, 1407 | 0, 0, 0 | 0, 0, 0 | 51, 50, 57 | 52, 50, 105 | 20, 19, 20 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
| The same, 100 ms, scattered | before | 1409, 1412, 1411 | 0, 0, 0 | 0, 0, 0 | 88, 88, 86 | 90, 89, 87 | 54, 54, 54 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
|  | after | 1408, 1410, 1411 | 0, 0, 0 | 0, 0, 0 | 88, 88, 87 | 90, 89, 87 | 55, 54, 54 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
| The same, 260 ms, scattered | before | 1371, 1374, 1375 | 0, 0, 0 | 0, 0, 0 | 175, 166, 168 | 181, 168, 172 | 135, 134, 134 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
|  | after | 1377, 1373, 1375 | 0, 0, 0 | 0, 0, 0 | 172, 167, 166 | 176, 167, 172 | 135, 134, 135 | 1.22, 1.22, 1.22 | 6.2, 6.2, 6.2 |
| 720p at 4, 20 Mbit/s, 260 ms, scattered | before | 1383, 1375, 1385 | 0, 0, 0 | 1, 1, 0 | 157, 162, 156 | 227, 227, 157 | 132, 133, 132 | 1.24, 1.24, 1.24 | 2.9, 2.9, 2.9 |
|  | after | 1384, 1384, 1385 | 0, 0, 0 | 1, 0, 0 | 156, 156, 156 | 222, 166, 157 | 132, 132, 132 | 1.24, 1.24, 1.24 | 2.9, 2.9, 2.9 |
| 1080p at 20, 2.5 Mbit/s, 30 ms, scattered | before | 1377, 1290, 1329 | 0, 0, 0 | 0, 0, 0 | 51, 56, 56 | 64, 115, 71 | 22, 25, 25 | 1.34, 1.32, 1.32 | 1.9, 1.9, 2.0 |
|  | after | 1363, 1336, 1354 | 0, 0, 0 | 1, 0, 0 | 54, 55, 57 | 68, 71, 72 | 24, 24, 24 | 1.33, 1.32, 1.32 | 2.0, 2.0, 2.0 |

Other agents compiled on the machine between runs and at times during
them, which shows in the time to encode and decode and not in "path and
wait": the third run after, at 30 ms and scattered, took 107 ms to decode a
frame in its first second and 26 at its end.

**Measured again on 2026-12-28**, since what is around this step changed:
how the congestion controller hears of a queue
([ADR 0052](0052-a-queue-that-has-drained.md)), how long a client waits
for a frame before the others
([ADR 0038](0038-a-wait-by-the-round-trip-frames-see.md)), and the buffer
of NVENC and the steps of its rate
([ADR 0039](0039-an-encoder-that-keeps-to-its-rate.md)). "Before" is `main`
at e997dba, "after" the same with this step, on the same machine, whose
load after each round was 4.1, 1.7 and 1.3 of 16 processors. The runs are
of 24 s, in turn, with the side that goes first changing, and the columns
are those above. Every link loses one packet in 50, five in a row.

| Stream and link | | Frames shown | Lost | Repaired | Latency, ms | Worst second, ms | Path and wait, ms | Sent over video | On the wire, Mbit/s |
|---|---|---|---|---|---|---|---|---|---|
| 1080p at 8, 20 Mbit/s, 100 ms | before | 1403, 1405, 1406 | 0, 0, 0 | 70, 68, 69 | 122, 115, 116 | 156, 153, 131 | 81, 80, 81 | 1.23, 1.23, 1.23 | 6.2, 6.2, 6.2 |
|  | after | 1411, 1411, 1411 | 0, 0, 0 | 2, 2, 2 | 82, 81, 81 | 83, 81, 81 | 54, 54, 54 | 1.54, 1.54, 1.54 | 7.8, 7.8, 7.8 |
| The same, 260 ms | before | 1362, 1361, 1361 | 0, 0, 0 | 65, 64, 66 | 332, 331, 330 | 479, 606, 469 | 261, 261, 257 | 1.21, 1.21, 1.21 | 6.3, 6.2, 6.3 |
|  | after | 1375, 1375, 1375 | 0, 0, 0 | 2, 1, 2 | 161, 161, 161 | 219, 161, 221 | 134, 134, 134 | 1.54, 1.54, 1.54 | 7.9, 7.9, 7.9 |
| 1080p at 20, 2.5 Mbit/s, 30 ms | before | 1399, 1397, 1395 | 0, 0, 0 | 35, 39, 36 | 56, 57, 57 | 68, 70, 69 | 28, 29, 29 | 1.38, 1.32, 1.29 | 2.1, 2.2, 2.1 |
|  | after | 1391, 1394, 1400 | 0, 0, 0 | 36, 35, 38 | 54, 54, 54 | 72, 64, 64 | 26, 29, 28 | 1.46, 1.42, 1.38 | 2.0, 2.0, 2.0 |

What this step brings is what it brought: the latency of losses that fall
apart, for a quarter more on the wire. "Before" no longer loses frames at
260 ms, which is ADR 0038's. Over 2.5 Mbit/s it neither gains nor costs
anything that shows beside the difference between runs.

**The length of runs measured**, against the numbers of the packets QUIC
found lost, from its log, in runs of 12 s with this step:

| Stream and link | Packets lost | Length of runs, from their numbers | Length measured: median, least and most of each second |
|---|---|---|---|
| 1080p at 8, 20 Mbit/s, 260 ms, in fives | 195 | 5.00 | 4.97, 4.78 to 5.10 |
| 720p at 4, 20 Mbit/s, 260 ms, in fives | 105 | 5.00 | 4.91, 4.70 to 5.15 |
| 1080p at 20, 2.5 Mbit/s, 30 ms, in fives | 65 | 5.00 | 4.90, 4.39 to 5.33 |
| 1080p at 8, 20 Mbit/s, 260 ms, scattered | 155 | 1.00 | 1.00, 1.00 to 1.00 |
| 720p at 4, 20 Mbit/s, 260 ms, scattered | 78 | 1.00 | 1.01, 1.00 to 1.16 |
| 1080p at 20, 2.5 Mbit/s, 30 ms, scattered | 58 | 1.00 | 1.00, 1.00 to 1.00 |
| 1080p at 40, 200 Mbit/s, 40 ms, scattered | 166 | 1.00 | 1.06, 1.00 to 1.24 |
| 1080p at 8, 20 Mbit/s, 100 ms, one in 12 scattered | 777 | 1.01 | 1.11, 1.04 to 1.17 |
| The same, as this step first measured it | 933 | 1.01 | 2.46, 2.28 to 2.61 |

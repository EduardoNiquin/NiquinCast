# 0040. Parity for losses in bursts

- Status: accepted
- Date: 2026-12-22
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

**What the bursts cost.** On `main` (5594031), host, `cast-link` and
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
parity as large as each frame took half of the stream from the encoder,
which was at its least; the host held frames back and showed 1,378 in
32 s where 1,852 (one run; below).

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
- *Parity as large as the data for messages smaller than a run.* It is
  the first version of this step, measured in the same rows (below): at
  720p over 20 Mbit/s and 260 ms it made the median TBD where this step
  makes TBD, and over 2.5 Mbit/s and 30 ms it cost a quarter of the
  frames.
- *More parity than data.* A receiver of this mapping refuses it; it
  would be a new version, for frames of 720p and smaller over a link with
  room to spare. In the roadmap.

## Consequences

- TBD

## Measurements

TBD

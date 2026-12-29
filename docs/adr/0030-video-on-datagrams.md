# 0030. Video on datagrams

- Status: accepted; refined by 0037 (a message is cut for datagrams of QUIC's
  least size, which every path carries), 0042 (when a message is given up, and
  what is sent again), 0055 (datagrams of prompt messages) and 0076 (what
  waits for the receiver is bounded by its bytes)
- Date: 2026-12-21
- Refines: 0004 (unreliable messages in datagrams), 0006 (what is
  congested, and what a close waits for), 0008 (what a peer can make a
  side hold, and the stall of a sender of datagrams), 0019 (a lost packet
  is not sent again), 0020 (a message joined from its datagrams), 0026 (a
  frame that never comes), 0027 (what a connection carries, and a link
  narrowed by its rate), 0029 (losses at scattered places)

## Context

Each unreliable message travelled on a QUIC stream of its own, which QUIC
sends again packet by packet when one is lost. A frame that lost a packet
arrived a round trip later, and the client's frames waited their turn for
it ([ADR 0026](0026-frames-wait-their-turn.md)): over a link of 100 ms
that loses one packet in 50, `queue` went from 2 to 36 ms, and to 156 ms
over a link of 260 ms, as long as the user's (see the measurements). The user asked on 2026-12-21 for
a stream that behaves on a bad link as Parsec's does: video over UDP that
is never sent again, where what is old is dropped instead of waited for,
and where forward error correction rebuilds a frame that lost packets at
once, without asking the host for anything. The exit criterion of M3 is
"holds 2% packet loss without visible artifacts".

A first version of this step sent nothing again: at 2% of losses that fell
apart it showed every frame at the latency of a clean link, but at 2% in
bursts of five it lost 617 frames in 32 seconds where the stream before
it lost none. Real links, Wi-Fi above all, lose in bursts, and a frame lost
for good costs a keyframe and every frame until it. The user's wish of
nothing asked of the host describes what makes a stream feel immediate;
it does not outrank the picture, and the orchestrator of the milestone
decided on 2026-12-21 that a message parity cannot rebuild is asked for
again.

[ADR 0004](0004-transport-contract.md) had deferred datagrams for this:
they need fragmentation, reassembly and a code. The transport moves opaque
messages, so all of it is the QUIC mapping's, and the session, whose
frames wait for each other by their numbers and arrival times only, is not
to change.

## Decision

**Version 3 of the QUIC mapping** (`niquincast/3`), as
[protocol.md](../protocol.md#quic-mapping) lays it out. Reliable messages
keep their stream. An unreliable message is cut into fragments of a
datagram each (RFC 9221, which `quinn` 0.11 implements): `k` of data, of
equal size, and `m` of parity. A header of 14 bytes says which message a
fragment belongs to, its length, `k`, `m` and the fragment's place. The
size of a fragment is read from the connection for every message, since
the path's packets grow as QUIC learns how large they may be.

**The code: Reed-Solomon over all the fragments of a message**, through
`reed-solomon-simd` 3 (MIT and BSD-3-Clause, pure Rust, which picks the
processor's vector instructions at run time and needs no native library).
Its Leopard-RS code works in GF(2^16) in O(n log n), so one code covers a
message of up to tens of thousands of fragments: any `k` of them rebuild
it, and a message survives any `m` losses, in a row or apart. Parity goes
after the data, so a message that loses nothing is whole with its last
data fragment and pays nothing to decode.

- *XOR parity* rebuilds one loss in a group, and loses to every burst.
- *Reed-Solomon over GF(2^8) of our own*: blocks of at most 255
  fragments, so a 4K keyframe would need several, interleaved, and a burst
  could still exceed one of them. Written scalar it would cost tens of
  milliseconds a keyframe; fast, it needs the vector code the crate has.
- *Parity across messages*, which costs a small frame less: a frame that
  lost a datagram would wait for the next frame's parity, a frame
  interval, and the step was for a frame rebuilt at once.
- *Fountain codes (RaptorQ)*: built for large objects, with overhead and
  set-up that small frames pay most.

**How much parity follows the losses.** The sender takes the share of its
packets that QUIC found lost over the last one to two seconds, and gives a
message the least parity with which it is left short no more than once in
a hundred times, were its fragments lost independently at that share; the
receiver asks for the rest. Until the connection has sent 500 packets the
share is taken to be at least 1%, so that the first keyframe and the
frames after it do not go without. On a clean path there is no parity at
all: a fixed share would take from the encoder
([ADR 0027](0027-rate-control.md)) on every link, for losses that do not
come. Parity is never more than the data, so that it takes at most half of
what a connection carries.

| Fragments of data | 1 | 2 | 4 | 8 | 20 | 100 | 600 |
|---|---|---|---|---|---|---|---|
| Parity at 0.2% lost | 0 | 0 | 0 | 1 | 1 | 2 | 4 |
| Parity at 1% | 1 | 1 | 1 | 1 | 2 | 4 | 12 |
| Parity at 2% | 1 | 1 | 1 | 2 | 2 | 6 | 21 |

A 720p frame of the test pattern at 2.3 Mbit/s is four datagrams: at 2%
it gets one of parity. **One in a hundred was chosen by measurement**
(below): with the request behind it, parity is there to keep most frames
from waiting a round trip, not every frame from being lost. One in ten
thousand cost twice the parity and kept no frame sooner; no parity at all
made every frame that lost a packet wait a round trip, as on a stream.

**What parity cannot rebuild is asked for.** A receiver asks the sender of
a message for fragments in a datagram of its own (first byte `0x01`): the
number of the message and the places of up to 512 fragments, or no place
for a message of which nothing came, which asks for its data. The code is
MDS, so any fragments the receiver lacks complete a message: it asks for
as many as it lacks, the data first, which a sender sends again as they
were. Parity beyond the first `m` would need the encoder to run again for
a larger `m`, whose first shards are not the same in the high-rate form of
the code; fragments kept cost a copy of nothing.

- *When:* once a fragment of a later message, or the last fragment of this
  one, has arrived, an eighth of a round trip and 10 ms later, for what
  the path reordered: the sender sends messages whole and in order, so
  what is missing then was sent. A later message that skips numbers makes
  the messages in between known, and nothing of them having come, they
  are asked for whole. A message nothing more of which comes is asked for
  after a retry time: a round trip, 25 ms, and the same allowance.
- *Again:* after each retry time while it is still short, as many again
  each time as it lacks, five requests in all; the next retry time after
  the fifth, it is given up. A request lost on the way to the host is made again in
  the same way. A message is thus asked for well within the round trip
  and a half and 30 ms that a client waits before it asks for a keyframe
  ([ADR 0026](0026-frames-wait-their-turn.md)), and a repair that comes
  after that still mends the stream
  ([ADR 0033](0033-recovery-from-a-lost-frame.md)).
- *What the sender keeps:* the datagrams of its last 64 messages, 8 MiB at
  the most, each for seven retry times. It answers a message at most six
  times, with no more than the request names, ahead of the messages that
  wait to leave and within the congestion window; what it sends again
  counts among what parity and headers take of the connection, so
  `capacity` says the truth.
- *A stranger's requests:* a request for a message no longer kept, or asked
  for too often, costs nothing; one for a message never sent, for a place
  past the last fragment, or that does not add up, closes the connection
  as the mapping's other violations do
  ([ADR 0008](0008-clients-the-host-does-not-trust.md)). What a client can
  make its host hold is what the host keeps anyway, and what it can make
  it send is bounded by message, by request and by the window.

**What the sender knows of bursts is not used.** QUIC tells the
controller what was lost at each loss event, in which a run shows; with
the request behind parity, bursts of five cost what they cost a stream
sent again (below), and nothing was left to gain.

**The sender drops nothing it was handed.** QUIC holds datagrams the
congestion window keeps back in a buffer that, when full, drops the oldest
to make room: the start of a message would go to make room for the rest
of it, or for the next. So the transport gives QUIC no more than its
buffer of 64 KiB, and the rest of a message waits whole in a queue of the
connection, with the messages after it, in order. A `send` waits only
while eight messages wait there, and gives up on a peer that acknowledges
nothing for the stall time, as a send on a stream does
([ADR 0008](0008-clients-the-host-does-not-trust.md)). Dropping a message
that waited too long was ruled out: the transport cannot tell a keyframe
from a frame that depends on the one before it, and dropping a frame that
others depend on costs a keyframe. The host already leaves frames out
before encoding them while the connection is congested
([ADR 0006](0006-real-time-flow.md)), where it costs nothing; what it
hands over arrives whole or not at all, which is what it is told.

**Congested, and what a connection carries.** A connection is congested
while a message waits in that queue, while the messages that left in the
last round trip and a delayed acknowledgement are more than the congestion
window, or while packets queue on the path
([ADR 0006](0006-real-time-flow.md)). What QUIC holds back for a moment
to pace its packets is not counted: counting it held frames back that the
window had room for, and a stream over a narrowed link came down a step
too far. `capacity` is the rate of the controller
([ADR 0019](0019-congestion-control-for-video.md),
[ADR 0027](0027-rate-control.md)) less what parity and headers took of
the bytes of the last messages, a second or so of a stream: what a source
can send of messages. The host is unchanged: it asks four fifths of it of its
encoder, and the parity comes out of the stream instead of on top of it.

**The receiver** reads every stream and datagram in one task, as before.
It hands a message on as soon as `k` different fragments have arrived,
joined once into memory with the room after it that the limits ask for
([ADR 0020](0020-a-frame-where-it-arrived.md)); it arrived when the last
of them did ([ADR 0015](0015-measured-latency.md)). The reliable stream is
read before datagrams: a host's greeting and its first frame may come in
one packet, and a frame that overtakes the greeting is discarded by the
client. A message is given up after the requests above, or when the
bounds below call for it.

**What a peer can make a side hold stays bounded.** At most 64 messages
are put together at once, holding at most twice the largest unreliable
message the side accepts, the oldest given up first; a fragment that is
no fragment a sender of this mapping makes, or that disagrees with the
rest of its message, closes the connection; a side that accepts no
unreliable message closes it on any datagram. Its flow-control windows now
hold a reliable message, the only kind on a stream, and a side lets one
stream be open. A host can have its client hold about 640 MiB, where it
was about 1 GiB: eight messages of up to 64 MiB that wait to be taken,
128 MiB being put together and 1.5 MiB of datagrams in QUIC.

**A close** lets every datagram leave, then ends the reliable stream, and
closes once the peer has acknowledged that end: what left before it had
its chance to arrive. A receiver that falls behind loses unreliable
messages instead of slowing its sender: datagrams have no flow control,
and QUIC drops the oldest beyond its buffer.

**The link of `cast-impair` scatters its losses on request.** Losses at
the end of each period fall in step with a stream whose frames are all
the same number of datagrams, which a code would meet as one pattern
([ADR 0029](0029-losses-both-ways-and-a-delay-that-varies.md)).
`Loss::scattered`, and `--scatter-losses` of `cast-link`, put the burst of
each period at a place chosen by the mixing function that varies the
delay, still the same every run.

**The session does not change.** Its limits stay those of the protocol,
and the client's frames wait for each other as before: its tests pass
unchanged over the new mapping. A frame that is asked for again comes a
round trip later, and the frames after it wait for it as they waited for
one sent again on a stream. A client is not told when the transport gave
a frame up: with the request, that is a frame lost through six tries,
and the client has asked for a keyframe by then.

## Consequences

- At 2% of losses that fall apart a stream shows every frame at the
  latency of a clean link, and parity takes about a fifth of what a 720p
  stream sends; the encoder is asked for less in proportion where the
  link is full.
- A frame that loses more than its parity waits a round trip and a little
  more for what it lacks, and the frames after it wait with it, as a frame
  sent again on a stream did. At 2% in bursts of five that is what
  happens about once a second.
- Losses that start on a path that was clean meet frames without parity,
  and are asked for; the first second of every stream has parity.
- A link that drops what goes beyond a rate, a policer, makes the stream
  spend on parity what it loses there, where a link that queues makes
  the controller slow down first.
- On the receiving end, a message that needs its parity costs 0.1 to
  0.7 ms on this machine, in the task that reads the connection; the
  first one of a process would cost 8 ms more, for the tables of the
  code, which the receiver computes as a connection starts.
- Spurious losses, which QUIC declares when the path reorders packets,
  count as losses and cost parity; a path that reorders more than an
  eighth of a round trip and 10 ms makes fragments be asked for that were
  on their way.
- Tests of the transport that streamed fixed messages through a lossy
  link send smaller ones, so that with their parity they take what they
  took on streams; the keyframe that starts them keeps its size. Tests
  that took unreliable delivery for reliable on the loopback interface
  now check what is true of datagrams: a receiver that falls behind loses
  messages, and a peer that stops reading no longer congests its sender.
- The window of the reliable stream is pinned by the test of a client
  nobody has accepted, which fails when the window is unbounded; one of a
  slow receiver cannot pin it, because QUIC's own send buffer stops the
  sender at 10 MB whatever the window.
- The test of the session in which a link widens narrowed it with a
  policer, whose drops now cost parity, and the stream came out of it a
  step short now and then. The relay of `cast-impair` changes its rate
  while it runs instead, and the link queues as a real one does.

## Measurements

On the development machine: an RTX 3060 Ti and sixteen threads, Fedora's
FFmpeg, the client decoding H.264 with OpenH264. `cast-host --test-pattern`
at 60 frames a second, through `cast-link` and to `cast-client
--no-window`, all on this machine, with the data and state of the three
programs in a directory of their own. The link of this step in every run,
with the host and client of the commit this step started from (before) or
of this step (after). 32 seconds a run; medians of the client's report of
each second, the first two left out, and in brackets the least and the
most. Frames lost are those of the whole run. "Wire" is what the link
carried to the client over the bitrate of the frames: QUIC's own bytes,
packets sent again, parity and repairs. Scattered losses fall at places
that do not repeat with the stream (`--scatter-losses`).

**The target of the parity**, 720p at `--bitrate 4` (2.3 Mbit/s of frames),
20 Mbit/s, scattered losses; the median of `queue` and the wire:

| Parity leaves short | 1 in 100, 100 ms | 1 in 50, 100 ms | 1 in 50 in fives, 100 ms | 1 in 50, 260 ms |
|---|---|---|---|---|
| Every message (no parity) | 21.6 ms, 1.04 | 42.6 ms, 1.04 | 13.2 ms, 1.09 | 194.8 ms, 1.04, 31 lost |
| **1 in 100** | **1.7 ms, 1.30** | **1.7 ms, 1.30** | **13.3 ms, 1.30** | **1.7 ms, 1.30** |
| 1 in 1,000 | 1.7 ms, 1.38 | 1.7 ms, 1.55 | 12.8 ms, 1.55 | 1.6 ms, 1.55 |
| 1 in 10,000 | 1.7 ms, 1.57 | 1.7 ms, 1.70 | 12.7 ms, 1.73 | 1.7 ms, 1.70 |

Every frame was shown in all but the first row's last cell. One in a
hundred keeps the latency of a clean link at 2% for three tenths more on
the wire, where one in ten thousand took seven tenths; with no parity,
each frame that loses a packet waits for a repair, as on a stream.

**Before and after**, the final code but for the two rows of the user's
link at the end, measured before the receiver asked five times instead of
three; a run differs from another of the same by a few frames lost:

| Link | Client | Frames shown a second | Frames lost | `queue` | Capture to client | Wire |
|---|---|---|---|---|---|---|
| 720p, 20 Mbit/s, 100 ms, nothing lost | before | 60.0 (59.4 to 60.7) | 0 | 1.8 ms | 72.9 ms | 1.04 |
| | **after** | **60.0 (58.8 to 60.8)** | **0** | **1.5 ms** | **75.4 ms** | **1.04** |
| 1 in 100 | before | 60.0 (52.8 to 66.5) | 0 | 17.3 ms | 89.9 ms | 1.04 |
| | **after** | **60.0 (58.8 to 61.0)** | **0** | **1.5 ms** | **75.6 ms** | **1.30** |
| 1 in 50 | before | 60.5 (53.9 to 64.9) | 0 | 36.1 ms | 110.6 ms | 1.04 |
| | **after** | **60.0 (59.4 to 60.9)** | **0** | **1.5 ms** | **75.1 ms** | **1.26** |
| 1 in 50, scattered | before | 59.9 (44.6 to 67.8) | 38 | 34.1 ms | 107.7 ms | 1.00 |
| | **after** | **60.0 (59.4 to 60.8)** | **0** | **1.5 ms** | **74.2 ms** | **1.30** |
| 1 in 50, scattered, in pairs | before | 60.0 (41.0 to 66.5) | 19 | 18.6 ms | 91.1 ms | 1.00 |
| | **after** | **60.0 (52.9 to 67.8)** | **0** | **23.8 ms** | **98.6 ms** | **1.30** |
| 1 in 50, scattered, in fives | before | 60.0 (54.7 to 64.7) | 0 | 11.3 ms | 83.1 ms | 1.00 |
| | **after** | **60.0 (53.9 to 66.7)** | **0** | **12.9 ms** | **87.6 ms** | **1.30** |
| 1 in 50, scattered, 20 ms of jitter that reorders | before | 59.4 (48.6 to 65.5) | 17 | 34.5 ms | 110.3 ms | 1.00 |
| | **after** | **59.9 (58.6 to 60.8)** | **0** | **6.8 ms** | **80.1 ms** | **1.86** |
| 1 in 50 scattered each way | before | 59.6 (41.7 to 66.5) | 38 | 34.8 ms | 112.5 ms | 1.00 |
| | **after** | **60.0 (59.4 to 60.7)** | **0** | **1.5 ms** | **74.1 ms** | **1.26** |
| 720p, 260 ms, 1 in 50 scattered | before | 58.5 (27.9 to 67.4) | 128 | 155.8 ms | 318.1 ms | 1.02 |
| | **after** | **60.0 (59.4 to 60.8)** | **0** | **1.5 ms** | **152.8 ms** | **1.26** |
| 720p, 260 ms, 1 in 50 scattered, in fives | before | 60.0 (22.0 to 66.6) | 43 | 46.6 ms | 201.9 ms | 1.00 |
| | **after** | **60.4 (42.9 to 76.4)** | **0** | **60.4 ms** | **216.5 ms** | **1.30** |
| 1080p `--bitrate 20`, 2.5 Mbit/s, 260 ms, nothing lost | before | 59.7 (11.9 to 62.8) | 2 | 9.9 ms | 165.3 ms | 1.00 |
| | **after** | **59.6 (2.0 to 61.4)** | **3** | **7.9 ms** | **169.8 ms** | **1.07** |
| The same, 1 in 50 scattered | before | 55.5 (8.0 to 73.3) | 197 | 137.1 ms | 321.8 ms | 1.07 |
| | **after** | **59.7 (25.8 to 63.0)** | **0** | **9.3 ms** | **166.9 ms** | **1.36** |
| The same, 1 in 500 scattered, as the user's link | before, two runs | 59.5, 58.9 | 8, 9 | 21.1, 14.3 ms | 177.6, 187.5 ms | 1.00, 1.07 |
| | after, three requests | 57.7, 59.5 | 18, 32 | 11.6, 10.9 ms | 170.9, 170.0 ms | 1.10, 1.14 |
| | **after, five requests** | **58.9, 53.9** | **10, 17** | **11.0, 16.1 ms** | **167.2, 182.8 ms** | **1.13, 1.21** |

- With jitter the controller takes the varying delay for a queue
  ([ADR 0019](0019-congestion-control-for-video.md)): frames of 1.1 Mbit/s
  before, 0.7 after, where the parity, at its most, took half.
**The user's link, run by run.** 1080p at `--bitrate 20`, 2.5 Mbit/s,
130 ms each way, one packet in 500 lost at scattered places, the same
places every run. "Main" is the client and host of `main` without this
step, which ask for a keyframe and wait on as ADR 0033 says; "before" is
the commit this step started from. The debug lines this step adds count
what was asked for again, how many requests it took, how long from the
moment a message was known short to the moment it was whole, and what
was given up:

| Run | Frames lost | Frames shown a second | `queue` | Capture to client | Rate changes, keyframes | Repairs: messages, requests each, time | Given up |
|---|---|---|---|---|---|---|---|
| before 1 to 5 | 8, 9, 21, 45, 26 | 59.5, 58.9, 59.7, 59.6, 59.4 | 21.1, 14.3, 18.8, 16.1, 22.7 ms | 177.6, 187.5, 175.5, 172.6, 187.6 ms | 17 to 22 | packets sent again by QUIC | |
| main 1 to 3 | 28, 12, 24 | 58.8, 58.7, 59.7 | 19.4, 35.7, 12.8 ms | 183.1, 195.3, 169.5 ms | 17 to 20; 18 to 21 | packets sent again by QUIC | |
| **after 1 to 3** | **7, 5, 22** | **59.4, 58.6, 59.5** | **23.8, 20.9, 19.5 ms** | **185.0, 187.6, 176.6 ms** | **17 to 18; 18 to 19** | **12, 11 and 16 messages; 1 request, 2 for two of them; 305 to 353 ms, 541 once** | **1, 1, 0** |
| after, without the field renamed in the log | 26, 17, 22 | 59.6, 58.9, 59.5 | 14.6, 13.8, 10.8 ms | 170.5, 170.3, 166.5 ms | 18 to 22 | 9, 7 and 9; 305 to 462 ms, 653 once | 0 |

**Where the frames are lost there, both sides.** The host changes its
rate every second or two between about 1 and 2 Mbit/s
([ADR 0027](0027-rate-control.md)), as many times before this step as
after it, and every change is a keyframe through FFmpeg. A frame that lost
a packet waits for it, a round trip and a little more: sent again by QUIC
before, asked for and sent again now, in one request almost always, 305
to 350 ms after it was known short, within the round trip and a half and
30 ms after which the client asks for a keyframe. When a keyframe of a
change of rate comes in that time, it waits for nothing, and the frames
that waited are dropped and counted lost
([ADR 0026](0026-frames-wait-their-turn.md)): each of the six episodes of
loss of the three runs without the renamed field came within a second and
a half after a change of rate and with a repair that completed in it.
Repairs that met no change cost nothing. No message took more than two
requests, so repairs were not lost to an overflow they made. The client's wait
is not what loses frames: it asked for a keyframe on its own once or not
at all in a run. So the loss is the rate control's and FFmpeg's, as
before this step: a change of NVENC's rate without a keyframe, in the
roadmap, is what would remove it, and the rate control is not retuned
here.

**The exit criterion.** At 2% of losses that fall apart, regularly,
scattered or in pairs, each way or towards the client alone, over 100 and
260 ms and with a delay that varies, every frame is shown at the latency
of a clean link, and at 2% in bursts of five every frame is shown as well,
waiting for its repair as a stream waited for a packet sent again: that is
"holds 2% packet loss without visible artifacts", for a fifth to three
tenths more on the wire. Rerun with the last code, clean, one in 50
scattered and in fives at 100 and 260 ms, and the 2.5 Mbit/s link at one
in 50, held: no frame lost, 60 frames a second, `queue` 1.5 ms but in
fives (12.8 and 56.1 ms) and on the narrow link (7.8 ms). On the user's
link the stream loses no more frames than before or than `main`, within
what runs of one side differ by, at the same rate of frames and latency;
the frames lost there are not this step's.

**What the code costs**, on this machine, in one thread, release build,
datagrams of 1,424 bytes of payload, parity for 2%:

| Message | Fragments | Encode | Rebuild, nothing lost | Rebuild, some lost |
|---|---|---|---|---|
| A frame of 5 kB | 4 + 3 | 0.7 µs | | 0.24 ms, 3 lost |
| A 1080p frame of 40 kB | 29 + 5 | 5.8 µs | 0.8 µs | 0.15 ms, 3 lost |
| A 1080p keyframe of 160 kB | 113 + 10 | 27 µs | | 0.24 ms, 8 lost |
| A 4K keyframe of 761 kB | 535 + 25 | 0.14 to 0.28 ms | 17 µs | 0.67 ms, 20 lost |

The first use of the code in a process computes its tables, 7.9 ms; the
receiver does it as its connection starts. Rebuilding is mostly the
set-up of the decoder, whatever the size. The laptop was not measured; it
runs the same vector code (AVX2).

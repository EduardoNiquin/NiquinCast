# 0030. Video on datagrams

- Status: accepted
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
message the least parity with which it is lost no more than once in 10,000
times, were its fragments lost independently at that share. Until the
connection has sent 500 packets the share is taken to be at least 1%, so
that the first keyframe and the frames after it do not go without. On a
clean path there is no parity at all: a fixed share would take from the
encoder ([ADR 0027](0027-rate-control.md)) on every link, for losses that
do not come. Parity is never more than the data, so that it takes at most
half of what a connection carries; a message of one datagram is sent twice
at most.

| Fragments of data | 1 | 2 | 4 | 8 | 20 | 100 | 600 |
|---|---|---|---|---|---|---|---|
| Parity at 0.2% lost | 1 | 1 | 1 | 2 | 2 | 3 | 7 |
| Parity at 1% | 1 | 2 | 2 | 3 | 3 | 7 | 17 |
| Parity at 2% | 1 | 2 | 3 | 3 | 4 | 9 | 27 |

A 720p frame of the test pattern at 2.3 Mbit/s is four datagrams: at 2%
it gets three of parity. A 4K keyframe of 761 kB is 535 fragments, and
gets 25.

**A burst is survived as long as it is no longer than the parity of the
message it falls in.** The parity is sized for losses that are
independent, so a frame of four datagrams survives a burst of three, and a
keyframe of 535 one of 25. Sizing for bursts would need their length,
which the sender does not see: QUIC tells it of losses in batches that
split a burst. A link that loses in bursts of five loses a frame at nearly
every burst; see the measurements. What would help is left for later.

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
client. A message is given up when nothing of it has arrived for three
times a round trip and 25 ms, and 50 ms more: a sender stops between two
fragments of one message for a probe timeout at the most, when every
packet in flight was lost, twice if the probe is lost too. Giving up only
frees memory; delivery never waits for it.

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
unchanged over the new mapping. A frame that lost more datagrams than its
parity never comes, and the frames after it wait for it a round trip and
a half before the client asks for a keyframe, as they waited for one that
was late; the transport does not tell the session it gave a message up.

## Consequences

- At 2% of independent losses a stream shows every frame, without the
  wait for a packet sent again: `queue` and latency are what they are on a
  clean link. The parity takes two fifths of what a 720p stream sends, and
  the encoder is asked for less in proportion where the link is full.
- A burst longer than a frame's parity loses the frame, and a keyframe's
  worth after it. Bursts were better served by retransmission, which only
  delays the frame it hits.
- Losses that start on a path that was clean meet frames without parity,
  for a second or two; the first second of every stream has parity.
- A link that drops what goes beyond a rate, a policer, makes the stream
  spend on parity what it loses there, where a link that queues makes
  the controller slow down first.
- On the receiving end, a message that needs its parity costs 0.1 to
  0.7 ms on this machine, in the task that reads the connection; the
  first one of a process would cost 8 ms more, for the tables of the
  code, which the receiver computes as a connection starts.
- Spurious losses, which QUIC declares when the path reorders packets,
  count as losses and cost parity.
- Tests of the transport that streamed fixed messages through a lossy
  link send smaller ones, so that with their parity they take what they
  took on streams; the keyframe that starts them keeps its size. Tests
  that took unreliable delivery for reliable on the loopback interface
  now check what is true of datagrams: a receiver that falls behind loses
  messages, and a peer that stops reading no longer congests its sender.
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
most. Frames lost are those of the whole run. "On the wire" is what the
link carried to the client over the bitrate of the frames: QUIC's own
bytes, packets sent again, and parity.

**720p at `--bitrate 4`**, which the encoder makes 2.3 Mbit/s of; a link of
20 Mbit/s and 50 ms each way, as in
[ADR 0026](0026-frames-wait-their-turn.md):

| Lost by the link | Client | Frames shown a second | Frames lost | `queue` | Capture to client | On the wire |
|---|---|---|---|---|---|---|
| Nothing | before | 60.0 (59.4 to 60.7) | 0 | 1.8 ms | 72.9 ms | 1.04 |
| | **after** | **60.0 (59.4 to 60.7)** | **0** | **1.6 ms** | **72.7 ms** | **1.04** |
| 1 in 100 | before | 60.0 (52.8 to 66.5) | 0 | 17.3 ms | 89.9 ms | 1.04 |
| | **after** | **60.0 (59.4 to 60.7)** | **0** | **1.6 ms** | **72.7 ms** | **1.57** |
| 1 in 50 | before | 60.5 (53.9 to 64.9) | 0 | 36.1 ms | 110.6 ms | 1.04 |
| | **after** | **60.0 (59.4 to 60.7)** | **0** | **1.8 ms** | **72.8 ms** | **1.65** |
| 1 in 50, scattered | before | 59.9 (44.6 to 67.8) | 38 | 34.1 ms | 107.7 ms | 1.00 |
| | **after** | **60.0 (59.4 to 60.7)** | **0** | **1.7 ms** | **72.8 ms** | **1.70** |
| 1 in 50, scattered, in pairs | before | 60.0 (41.0 to 66.5) | 19 | 18.6 ms | 91.1 ms | 1.00 |
| | **after** | **60.0 (59.4 to 60.7)** | **0** | **1.7 ms** | **72.7 ms** | **1.70** |
| 1 in 50, scattered, in fives | before | 60.0 (54.7 to 64.7) | 0 | 11.3 ms | 83.1 ms | 1.00 |
| | **after** | **41.0 (22.9 to 60.0)** | **617** | **1.5 ms** | **80.3 ms** | **1.73** |
| 1 in 50, scattered, 20 ms of jitter that reorders | before | 59.4 (48.6 to 65.5) | 17 | 34.5 ms | 110.3 ms | 1.00 |
| | **after** | **59.8 (50.7 to 61.0)** | **0** | **5.7 ms** | **79.2 ms** | **1.86** |

- With jitter the controller takes the varying delay for a queue
  ([ADR 0019](0019-congestion-control-for-video.md)): frames of 1.1 Mbit/s
  before, 0.7 after, where the parity, at its most, took half. The path
  reorders, which QUIC counts as losses.
- In fives, a burst longer than the three of parity of a frame of four
  loses the frame, and the frames until a keyframe after it, about once a
  second; a stream sent again lost none.

**Over the 260 ms of the user's link:**

| | Client | Frames shown a second | Frames lost | `queue` | Capture to client | Frames | On the wire |
|---|---|---|---|---|---|---|---|
| 720p, 20 Mbit/s, 1 in 50 scattered | before | 58.5 (27.9 to 67.4) | 128 | 155.8 ms | 318.1 ms | 2.3 Mbit/s | 1.02 |
| | **after** | **60.0 (59.4 to 60.8)** | **0** | **1.7 ms** | **152.8 ms** | **2.3 Mbit/s** | **1.70** |
| 1080p at `--bitrate 20`, 2.5 Mbit/s, nothing lost | before | 59.7 (11.9 to 62.8) | 2 | 9.9 ms | 165.3 ms | 1.6 Mbit/s | 1.00 |
| | **after** | **59.5 (4.0 to 65.9)** | **12** | **13.1 ms** | **170.6 ms** | **1.5 Mbit/s** | **1.07** |
| The same, 1 in 50 scattered | before | 55.5 (8.0 to 73.3) | 197 | 137.1 ms | 321.8 ms | 1.5 Mbit/s | 1.07 |
| | **after** | **57.0 (49.8 to 61.0)** | **0** | **13.4 ms** | **172.3 ms** | **1.3 Mbit/s** | **1.77** |

- On the narrow link that loses nothing, the start of the controller
  overfills the link's queue, as before; what it drops is no longer sent
  again, and 12 frames were lost in the first seconds, where 2 were.
- On the narrow link that loses, the parity comes out of the frames: 1.3
  Mbit/s of them instead of 1.5, and every frame that was sent arrived.

**The exit criterion.** At 2% of losses that fall apart from each other,
regularly, scattered or in pairs, over 100 and 260 ms and with a delay
that varies, a stream shows every frame it is sent, at the latency of a
clean link: no frame was lost after the first two seconds, nor in them
but on the narrow link that loses nothing. That is "holds 2% packet loss
without visible artifacts" for such losses, at a cost of about two fifths
of what the stream sends, which a full link takes from the encoder. It
does not hold 2% that comes in bursts of five: there the stream is worse
than before.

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

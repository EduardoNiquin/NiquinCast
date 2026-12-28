# 0026. Frames wait their turn

- Status: accepted; refined by 0030 (a frame is not sent again on its
  own: one that parity cannot rebuild is asked for), 0033 (a frame
  that has waited its time asks for a keyframe and waits on, for
  whichever comes first) and 0038 (how long: two repairs by the round trip
  frames see, at most a second)
- Date: 2026-12-21
- Refines: 0014 (a frame that arrives out of order), 0018 (what `queue`
  holds), 0019 (what a lost packet costs), 0025 (when a frame that waited
  arrived)

## Context

Each video message travels on a QUIC stream of its own
([protocol](../protocol.md#quic-mapping)). A frame that loses a packet
waits for the packet to be sent again, a round trip, and the frames sent
after it arrive first. The client took each of those for a frame that
depends on a missing one: it counted them as lost, discarded them and
asked for a keyframe
([ADR 0014](0014-decoding-and-keyframes-on-request.md)), which the host
sends no sooner than 250 ms after the last. At 60 frames a second, a second
with one lost packet showed 40 frames
([ADR 0019](0019-congestion-control-for-video.md)), and every such second
cost a keyframe: many times the size of a frame, at a rate the link was
already full at.

The frames that overtook the lost one are not lost. They need the frame
before them, which comes a round trip later.

Later steps of M3 move video to QUIC datagrams with error correction. What
a frame does while one before it is missing must not depend on how the
transport carries it.

## Decision

**A frame that arrives with frames missing before it waits for them**,
in a stage between the transport and the backlog of the decoder
([ADR 0025](0025-a-bound-on-how-late-a-client-falls.md)), by the numbers
of the frames. When the missing one comes, it and those that waited go on
in order. Only the number of a frame and the moment it arrived are used.

- **A keyframe waits for nothing.** It depends on no frame, and the frames
  before it that wait are of no use once it has come: they are dropped,
  and count as lost with those that never came. Every frame of the raw
  codec is a keyframe, so a raw stream never waits.
- **How long: a round trip and a half, and 30 ms**, counted from when each
  frame arrived, and no more than 500 ms. A lost packet is sent again once
  the packets after it are acknowledged, and arrives about a round trip
  after them. The round trip is the shortest the client knows from its
  pings, the one its clocks are related by
  ([ADR 0018](0018-the-way-split-in-two.md)); a path that queues takes
  longer, which the half covers, and the 30 ms are what QUIC lets a peer
  wait before it acknowledges, and jitter. Until the first answer to a ping,
  the round trip is taken to be 100 ms. Beyond 500 ms a keyframe asked for
  comes about as soon as a frame sent again would.
- **What has arrived is taken before the wait is judged.** A missing frame
  that is already here fills its gap, however long the frames after it
  waited for it.
- **How many: 128 frames or 32 MiB.** Beyond either, the wait is given up
  at once. That is two seconds at 60 frames a second, and more than 500 ms
  of any stream up to 256 frames a second; the bytes are for a host that
  sends large frames that are no keyframes. A client trusts the host it
  names by its fingerprint, but what it holds for it stays bounded.
- **When the wait runs out, the frames go on without the ones before
  them.** Those count as lost, the frames that depended on them too, and the
  client asks for a keyframe: then, and not before. A frame that comes after
  that is late, and is discarded, as one that arrives after a newer one
  always was.
- **When the stream ends, nothing waits any longer.** The frames that waited
  are counted, and a host that has closed the connection is asked for
  nothing.

**With the bound of ADR 0025.** A frame that waited arrived, for the decoder,
when its wait ended: what it waited is part of its way here, and leaving it
out would not make the picture any newer. The frames that waited go to the
decoder at once, and a client asks for a keyframe to catch up only when it
is later than the bound by a round trip, so a decoder that clears them in
less is not taken for one that fell behind.

**In the report**, the wait is in `queue`, the time a frame took on its way
beyond the fastest, which already held a packet sent again where it was
lost. Frames that waited in vain are in `lost`. Nothing is added to the
report: a lost packet now shows as a `queue` that rises for a moment, where
it showed as frames lost.

Ruled out:

- *A fixed time.* The round trip is a millisecond on a local network and
  260 ms to the laptop: one time would either wait for nothing on one or
  give up too early on the other.
- *The round trip of QUIC.* The transport does not expose it, and the
  client relates its clocks by its own
  ([ADR 0015](0015-measured-latency.md)).
- *Counting the wait in `decode`.* The decoder had nothing to do with it,
  and the bound of ADR 0025 would take a frame that waited for one before it
  for a decoder that fell behind.
- *Waiting for a frame that a keyframe makes needless.* A keyframe can be
  shown at once.
- *Deciding in the transport.* It knows nothing of frames, and a later
  transport of datagrams would have to decide again.

## Consequences

- A lost packet costs the picture a round trip and a half at most, instead
  of a keyframe and the frames until it. Over a link with a round trip of
  100 ms that loses one packet in 50, a client shows 60 frames a second
  where it showed 16, with a `queue` of 36 ms.
- What a frame waits for the ones before it adds to its latency. A stream
  that loses many packets shows them as a `queue` that rises, and a
  picture that stands still for a moment.
- Until a client has heard its first answer to a ping, a frame waits by a
  round trip of 100 ms: on a long way, those frames give up early and cost a
  keyframe, as before.
- A client holds up to 128 frames or 32 MiB more, besides its backlog and
  its transport.
- A frame that comes after its wait was given up is discarded. Frames that
  depend on it cannot be decoded either, and a keyframe was already asked
  for.

## Measurements

Host, link and client on the development machine: a 720p60 test pattern in
H.264 at `--bitrate 4`, encoded by NVENC and decoded by Fedora's OpenH264,
through `cast-link` at 20 Mbit/s with 50 ms of delay each way, losing one
packet of what the host sends in 100 and then one in 50. The client without
a window, over 30 seconds, built before ADR 0025, with ADR 0025, and with
this step; the host and the link the same. Medians of the client's reports
of each second, the first two left out, and in brackets the least and the
most:

| Lost by the link | Client | Frames shown a second | Frames lost a second | `queue` | Capture to presentation |
|---|---|---|---|---|---|
| 1 in 100: 71 to 73 packets of 7,100 | before ADR 0025 | 43.6 (34.8 to 51.9) | 16.0 | 1.7 ms | 79.5 ms |
| | with ADR 0025 | 43.8 (35.7 to 44.8) | 16.0 | 1.7 ms | 79.4 ms |
| | **with this step** | **60.0 (54.0 to 66.6)** | **0** | **16.8 ms (9.9 to 24.3)** | **89.8 ms** |
| 1 in 50: 143 to 148 packets of 7,100 | before ADR 0025 | 16.4 (5.0 to 26.0) | 44.3 | 1.8 ms | 111.0 ms (90.8 to 329.8) |
| | with ADR 0025 | 12.9 (0.0 to 23.9) | 47.6 | 1.7 ms | 134.0 ms (91.5 to 390.2) |
| | **with this step** | **61.1 (52.9 to 65.4)** | **0** | **35.8 ms (32.5 to 40.3)** | **110.2 ms (106.7 to 115.3)** |

- No frame waited in vain: the round trip was 100 ms, and a frame waited
  180 ms at most.
- Before this step, the latency was that of the frames that were shown,
  which had lost nothing. Now it holds those that waited, which is why it is
  higher at one loss in 100 and steadier at one in 50.
- `decode` is a frame longer than the decoder takes: OpenH264 gives the
  picture of each frame when it is given the next. Before this step it rose
  to 275 ms in the worst seconds at one loss in 50: such a decoder gives the
  picture of the last frame before a loss only once it is given the next
  one that can be decoded, which is likely why.
- The two clients before this step do not differ by more than one run
  differs from another.

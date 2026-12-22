# 0029. Losses both ways, and a delay that varies

- Status: accepted; refined by 0030 (losses at scattered places)
- Date: 2026-12-21
- Refines: 0023 (the link of `cast-impair`: what it loses, and how long
  it delays)

## Context

The link of `cast-impair` ([ADR 0023](0023-a-link-made-worse-on-purpose.md))
lost only what the host sends, and delayed every datagram alike, so that
they arrived in the order they were taken. The steps of M3 that come next
need a link that is bad the way real ones are:

- Recovery without a keyframe depends on what the client sends: a request
  for a keyframe, acknowledgements and pings get lost on a real link too.
- On a real path the delay varies from one packet to the next, and a packet
  may overtake one sent before it. A frame that arrives before the one it
  depends on is what a later step has to cope with; video on QUIC datagrams
  meets packets out of order directly.

The tests of the transport set the link with a literal of `Conditions`, and
their bounds hold on the link as it is. They must not move.

## Decision

**A `Link` is `Conditions` and what else makes them worse**: losses of what
the client sends, and a delay that varies. A relay starts from either
(`impl Into<Link>`), so that `Conditions` alone make the link they made,
datagram for datagram, and the literals in the transport's tests stay as
they are. Adding the fields to `Conditions` would have changed every one of
them.

**Losses on the way to the host are chosen apart** from those on the way to
the client, as a `Loss` of their own, at fixed places counted among what
the client sends. Each way counts its own datagrams, so the losses of one
way fall where they would without the other.

**A varying delay is the link's delay and less than a bound more.** The
fixed delay is the least a datagram takes, so `--delay` keeps its meaning
and a datagram is never early; on average it takes half the bound more. A
real path adds queueing to a fixed propagation delay, never subtracts from
it.

**How much more is fixed by the datagram's place** among those the link
took that way, as the losses are: the mixing function of SplitMix64 spreads
the places over all 64-bit numbers, and the share of the bound is in
proportion. The same datagrams of a run take the same delays every time,
with no state to seed and nothing that depends on the clock. A crate for
random numbers was ruled out: it is a dependency for what a dozen lines
do, and a generator that keeps a state gives the n-th datagram the n-th
number only for as long as nothing else draws from it.

**Order is kept unless the link is told to reorder.** By default a datagram
that is due before one taken earlier waits for it, as behind a queue: the
variation then delays without reordering, which is what most links do most
of the time. The far end does that by sending datagrams on in the order
they were taken, each once it is due, as it always did: a link that does
not vary runs the code it ran before. With `reorders`, a far end of its own
keeps those in transit in the order they are due, those due together in
the order they were taken, and each arrives at its own time.

**The report counts losses each way**, once a second and at the end, in
the log as it already did in the metrics.

## Consequences

- A test can lose a client's request, and see datagrams overtake one
  another, the same way every run. Asserting the order they arrive in is
  safe where the delays of the datagrams compared differ by far more than
  the time between taking them.
- The variation of the two ways follows the same sequence, place for place:
  the n-th datagram of each way takes the same amount more. A real link's
  ways vary apart; nothing measured needs it yet.
- The delay varies from one datagram to the next, with no memory: a link
  whose delay climbs and falls over seconds, as a busy Wi-Fi does, is not
  copied, nor are conditions that change while it runs.
- Losses at fixed places fall in step with a stream that is itself
  regular. A host that sends each frame in the same number of packets, k,
  loses the same packet of every frame when one in N is lost and N is a
  multiple of k, and never the others: forward error correction would be
  tried on one pattern only. The same mixing of places could choose where
  losses fall, still the same every run; it is left for the step of video
  on datagrams, which is the first to need it.
- With `reorders`, the far end waits for the next datagram with a timed
  receive rather than a sleep, and may send a little later than it is due
  on a system whose timers are coarse. It is never early.

# 0018. The way of a frame, split in two

- Status: accepted; refined by 0026 (`queue` holds the wait of a frame for
  one before it)
- Date: 2026-12-21
- Refines: 0015 (measured latency)

## Context

On the laptop, a 1080p60 test pattern from the Fedora host took 161 ms from
capture to presentation, and 152 ms of it were `network`. That one number
does not say whether the time is the distance between the machines, which
no change to the code shortens, or frames waiting their turn, which the
congestion controller and rate control of M3 are for. The user asked for
the split on 2026-12-21, before the exit check of M1.

## Decision

**`network` becomes `path` and `queue`**

- `path` is what the way from the host takes at its fastest: half the
  shortest round trip of the last 16 pings, the one the clocks are related
  by.
- `queue` is the rest: a frame waiting in the sender behind the congestion
  window, being sent at the rate of the link, waiting in a buffer on the
  way, and being sent again where a packet was lost.
- A frame that seems to have gone faster than `path` spent all its time on
  it, and `queue` is nothing. That happens when the shortest round trip is
  of an older ping than the frame, and the way has since become shorter.

**`queue` does not depend on the way being as long in each direction**

- A client relates the clocks by taking the answer to its fastest ping to
  have been on its way back for half its round trip. If the way back is
  shorter, by `d`, every frame seems `d` older, and `path` is `d` longer
  than the true way back.
- Both are wrong by the same `d`, so `queue`, the time a frame took beyond
  the fastest answer from the same host, is exact. What is unknown is how
  the round trip is shared between the two directions, and it falls into
  `path` alone.

**The client reports five stages instead of four**

- Metrics `client.latency.path` and `client.latency.queue` replace
  `client.latency.network`; the log line has `path_ms` and `queue_ms`; the
  caption reads `host 9 + path 130 + queue 22 + decode 1 + show 0`.
- `host` stays one stage on the client: it is capture and encoding, and the
  host's own report already splits it into `capture`, `encode` and `send`.
  The wire format does not change.

**The round trip of QUIC stays unused**, as in ADR 0015: the pings are
what the clocks are related by, so `path` and the age of a frame come from
the same answer.

## Consequences

- There is no jitter buffer: a client shows a frame as soon as it is
  decoded. Time spent waiting before the client has a frame is in `queue`;
  after, in `decode` and `present`.
- `queue` is the number that a congestion controller and rate control are
  measured by. `path` only changes with the network.
- `queue` does not say where on the way a frame waited. The host's log says
  every second whether its sender was held back by the congestion window
  (`backed_up`).

## Measurements

From the Fedora host to the laptop over the internet, 1080p60 test pattern,
HEVC, `--bitrate 2`, decoding on the card. Medians over 45 seconds:

| Stage | ms | Measured by |
|---|---|---|
| host: until the pipeline has the frame | 3.9 | host |
| host: encode | 3.0 | host |
| host: send | 0.0 | host |
| host | 6.8 | client |
| path | 130.2 | client |
| queue | 25.8 (11.7 to 38.6) | client |
| decode, on the card | 0.6 | client |
| present | 0.2 | client |
| **capture to presentation** | **164.3** | client |

In brackets, the tenth and ninetieth percentile of the seconds.

- The pings gave a round trip of 260 ms, QUIC's own estimate 267 ms. The
  path from the host to the laptop goes a long way round.
  Tailscale's part of it is about 1 ms: the two machines reach each other
  directly, without a relay.
- The link carried 1.7 Mbit/s and 27 frames a second; the host left out
  about 31 of the 60 a second for want of room. Its sender was held back
  by the congestion window in 27 of the 45 seconds, and 18 packets were
  lost.
- So 130 ms is the distance and only a shorter way changes it, and 26 ms
  is the queue that the congestion controller and rate control of M3 are
  for.

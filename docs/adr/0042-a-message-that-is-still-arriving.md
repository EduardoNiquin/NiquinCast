# 0042. A message that is still arriving

- Status: accepted
- Date: 2026-12-23
- Refines: 0030 (when a receiver asks for a message and gives it up, and
  what a sender keeps and sends again)

## Context

A receiver asks for a message nothing more of which has come for a retry
time, a round trip, 25 ms and a little more, and again after each retry
time, five times in all; after the next one it gives the message up
([ADR 0030](0030-video-on-datagrams.md)). That rule is for a message whose
end was lost. It was applied as well to one that had not all been sent.

A message takes as long to arrive as its link takes to carry it: a
keyframe of 200 kB over 2.5 Mbit/s, two thirds of a second. If nothing of
it came for one retry time, 69 ms at 30 ms of round trip, because the path
or either machine stood still for a moment, three things followed:

- The receiver took the message for one that had been sent whole, and
  counted its five requests to the end whatever came of it meanwhile. The
  message was given up six retry times after the pause, 0.4 s, while its
  fragments went on arriving.
- It asked for all the fragments it lacked, up to 512, and those were for
  the most part fragments that waited to leave. The sender sent them ahead
  of the message they belong to, and then the message: the rest of it
  crossed the link twice, and the second time looked like silence to the
  receiver, which counts only what is new.
- The sender kept a message for seven retry times from when it was handed
  over, so one that took longer than that to leave could not be repaired
  at all by the time its end was lost.

`a_delivery_that_takes_long_is_waited_for_at_the_close`, a message of
750 kB over a link of 250 kB a second, showed it: it failed on CI's Windows
runner in three runs of two days, with nothing received. On Linux, with
the process stopped for 150 ms one second in, it failed 5 times of 5, and
0 of 5 without the pause.

## Decision

**A sender sends again only what has left.** It knows how many fragments of
each message it has given to QUIC, which leave in order. Of the places a
request names, those that have not left are passed over: they are on their
way. A request that finds nothing to send again is not one of the six it
answers.

**A sender keeps a message for seven retry times from when the last of its
fragments left**, and for as long as it is leaving. The bounds of 64
messages and 8 MiB hold as before.

**A receiver does not give up a message that goes on arriving.** While no
later message, nor the last fragment of this one, has come, what it lacks
may not have been sent. Until then:

- any fragment of it that comes, one it has included, starts the retry
  time again;
- one that is new starts the five requests again.

Once a later message or its last fragment has come, all of it was sent, and
the rule is that of ADR 0030. If it was asked for in a pause just before,
with nothing new since, it is not asked for again until that request has
had its retry time.

The wire does not change, nor its version: a receiver of before is served
as well by this sender, and the reverse.

### Alternatives ruled out

- *Only the receiver's half.* It was the first form of this fix. With a
  pause of 150 ms, or three, 6 runs of 24 still failed: the link carried
  1.4 MB for a message of 0.75, and while it carried what the receiver
  had, the requests ran out.
- *Asking in a pause only for what is missing before the newest fragment
  that came.* The end of a message would then never be asked for until a
  later one came, and the last frame before a screen goes still has none.
- *A longer retry time.* It would put off every repair to spare a pause.

## Consequences

- A pause costs a message its length, and what was in flight when it was
  asked for, which is sent twice: what QUIC and the path hold cannot be
  told from what was lost.
- A message is given up later if its peer sends a new fragment of it just
  often enough: for as long as it has fragments that did not come. What it
  holds meanwhile is bounded as before.
- What the log says of a message put together from what was sent again
  counts the requests since something new of it came.

## Measurements

**A long message held up.** The test above on Linux, its process stopped as
the row says from 0.8 to 1 s in. What the link carried is for a message of
750 kB, 765 kB with its parity:

| Pauses | Before | Only the receiver's half | This |
|---|---|---|---|
| none | 5 of 5 arrived | | 18 of 18, link carried 0.80 to 0.87 MB |
| one of 150 ms | 0 of 5 | 8 of 12; 1.4 MB where it was lost | 18 of 18, 0.80 to 0.89 MB |
| three of 150 ms | | 10 of 12 | 18 of 18, 0.89 to 0.93 MB |
| eight of 60 ms | | | 18 of 18, 0.80 to 1.04 MB |

**A stream.** A 1080p test pattern by NVENC, host, `cast-link` and client
on one machine, 12 seconds a run, sides in turn:

| Link | Runs a side | Frames shown, before | Frames shown, this | Frames lost | Latency: median, before and this |
|---|---|---|---|---|---|
| 2.5 Mbit/s, 30 ms, standing still for 150 ms every 1.25 s | 3 | 661 to 672 | 668 to 677 | 0 and 0 | 76 to 86, 77 ms |
| 2.5 Mbit/s, 30 ms, one packet lost in 50, in bursts of five | 5 | 647 to 665 | 642 to 666 | 0 and 0 | 63 to 70, 61 to 69 ms |
| 20 Mbit/s, 260 ms, in bursts of five | 5 | 609 to 653 | 603 to 654 | 0 to 13, 0 to 14 | 367 to 391, 367 to 409 ms |
| the same, 30 seconds a run | 4 | 1624 to 1728 | 1650 to 1723 | 0 to 28, 0 to 14 | 367 to 373, 369 to 389 ms |

- No stream lost a frame to a pause on either side: the frames of the
  pattern are of 18 kB at the most, and cross this link in 60 ms. The rule
  is for those that take longer than six retry times, 0.4 s here: a
  keyframe of a busy desktop, of 125 kB or more at this rate.
- Over the link that stands still the latency of the worst second, the first
  two left out, was 116 to 121 ms before and 97 to 103 with this.
- Over the distant link the median may be a few milliseconds later with
  this: 7 ms between the middle runs of 30 seconds, less than runs of one
  side differ by. No cause was found: a frame there is followed by the next
  within 17 ms, which makes it known to be short, and from then on nothing
  is asked for or given up at another moment than before.

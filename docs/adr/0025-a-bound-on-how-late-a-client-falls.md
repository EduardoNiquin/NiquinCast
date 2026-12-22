# 0025. A bound on how late a client falls

- Status: accepted; refined by 0026 (a frame that waited for one before it
  arrived when its wait ended), 0035 (a client whose decoder is why it
  falls behind tells its host how many frames it decodes, and catches up
  anew) and 0036 (a client that caught up asks for a frame independent of
  those it left out)
- Date: 2026-12-21
- Refines: 0010 (what the thread that receives does), 0014 (when a client
  asks for a keyframe), 0015 (where a frame waits for the decoder)

## Context

A client decodes every frame in order
([ADR 0010](0010-client-threads.md)). One whose decoder takes longer over a
frame than its host takes to send the next falls behind, and nothing made
it catch up: frames waited in the transport until its limits slowed the
host down. Over QUIC that is 64 streams and a queue of 8 messages, about 70
frames, more than a second at 60 frames a second, and the delay stayed
there for as long as the stream lasted
([audit 0002](../audits/0002-after-the-first-stream.md)).

The `decode` stage of the report ([ADR 0015](0015-measured-latency.md))
showed only part of it. A message arrives when the transport has read it,
and the QUIC backend reads one only once it has a place in its queue, so a
frame that waited unread in a stream was counted in `queue` instead.

Two things shape the answer. The frames of a video codec depend on the
ones before them: leaving one out costs a keyframe, which the client has
to ask for and the host spaces 250 ms apart
([ADR 0014](0014-decoding-and-keyframes-on-request.md)). The raw codec's
frames are all keyframes. And a client cannot tell its host to send fewer
frames without a new message, which this step does not add.

## Decision

**A client takes everything that has arrived before it decodes a frame.**
The frames wait in a backlog of its own, oldest first, where the moment
each one arrived is known, instead of in the transport. The backlog holds
64 frames or 64 MiB at most, and always one; beyond that frames wait in the
transport as before, which slows the host down.

**The measure is how long the frame about to be decoded has waited, but
no more than how far ahead of it in the stream the newest frame that
waits is.** The first is how late the picture is; the second, measured
by the timestamps of the frames, is what leaving frames out could gain. A
frame that waited long with nothing newer behind it is decoded: a screen
that stands still, or a keyframe that took long. Once the backlog is full,
the wait alone counts, since the newest frame there is not the newest
there is.

**The bound is 100 ms**, about what a person notices between doing
something and seeing it done. A client later than that catches up:

- **For free, when a keyframe waits** behind the frame it is about to
  decode: it leaves out every frame before the newest such keyframe and
  goes on from it. Every frame of the raw codec is one, so a raw stream
  always goes on from its newest frame.
- **For a keyframe, when none waits**: it leaves out every frame that waits,
  discards those that arrive until a keyframe, and asks for one. That costs
  a round trip before the picture moves again, so the client does it only
  once it is later than the bound by the round trip it knows of, the one
  its clocks are related by. A burst of frames that a fast decoder clears
  in a few milliseconds more is no reason to ask.

**A client that keeps falling behind asks ever more rarely.** After a
catch-up that cost a keyframe, the next may come once the stream has moved
on by a second, by the timestamps of its frames. When the client falls
behind again before then, it decodes in order meanwhile, and the next wait
is twice as long, up to 8 seconds. One that kept up until its wait was over
starts again from a second.

So a client that is permanently too slow, say one that decodes 40 frames a
second of a stream of 60, catches up once, again a second later, then two,
four and eight seconds later, and every eight seconds from then on. Between the
catch-ups it decodes the frames in order and falls behind as it did before,
up to the limits of the backlog and the transport, and the host is slowed
down by them. The cure for such a client is a host that sends it fewer
frames, which needs it to say how many it decodes: left in the roadmap.

**Frames left out count as skipped**, with those that cannot be decoded for
want of one: in `frames_skipped` and in `skipped` of the report, where the
frames replaced in the slot before the renderer was free already were. A
frame lost on the way stays lost: `lost` is about the network, `skipped`
about this machine.

**A client asks a host that has closed the connection for nothing.** It
now sees the end of the stream before it has decoded the frames that came
before it, and neither a keyframe nor a ping would be answered.

Ruled out:

- *A bound by the number of messages that wait.* Frames arrive in bursts:
  after one that waited for a lost packet, or a keyframe that took several
  frames' time to arrive. A count says nothing of how late the picture is,
  and depends on the frame rate.
- *The age of a frame by the clock of its host.* It includes the way here,
  where waiting is the network's and leaving frames out does not help, and
  it is not known before the first answer to a ping.
- *Asking for a keyframe every time, as soon as the host gives one.* A
  client that is too slow would turn the stream into keyframes, which are
  larger and slower to decode: it would fall behind sooner each time.
- *Never asking again once a client has fallen behind twice.* It would keep
  such a client more than a second behind for the rest of the stream.
- *A client that tells its host how many frames it decodes.* It is what
  would cure a slow decoder, and it is a new message: rate control may
  bring one.

## Consequences

- A client whose decoder falls behind for a moment, on a keyframe that
  takes long or on a machine that is busy, shows a current picture again
  as soon as it is 100 ms late, if a keyframe waits, and with a raw stream
  always; otherwise once the keyframe it asks for has come.
- `decode` holds the whole wait of a frame for the decoder while the
  backlog has room: the client takes each frame from the transport as soon
  as it arrives, so the QUIC backend has a place for it at once.
- A slow decoder of a raw stream at 60 frames a second, measured in one
  process over the loopback transport with room for 72 messages: a
  synthetic host and a decoder that takes 20 ms over each frame, the
  client's report over six seconds. Before, `decode` grew by 170 ms a
  second, from 103 to 786 ms, on its way to the limits of the transport;
  now it stays between 69 and 85 ms, and 56 of 362 frames are left out.
- A client holds up to 64 frames more than before, besides what the
  transport holds.
- Frames that were left out and frames replaced in the slot are counted
  together: the report does not say which.
- A test that queues frames and the end of the stream before its client
  starts sees its client ask for no keyframe: the client has seen the end.

# 0035. A client says how many frames it decodes

- Status: accepted; refined by 0087 (a client says what its display shows as
  well, and the lower counts)
- Date: 2026-12-21
- Refines: 0008 (one more thing a client may say, which only ever makes
  its host send less), 0025 (a client whose decoder is why it falls behind
  tells its host, and catches up anew when it does) and 0027 (the frames a
  second the encoder is told: no more than the client is sent)

## Context

A client whose decoder takes longer over a frame than its host takes to
send the next falls behind. Since
[ADR 0025](0025-a-bound-on-how-late-a-client-falls.md) it notices, leaves
frames out and asks for a keyframe, ever more rarely while it keeps
falling behind, up to every 8 seconds of the stream. In between it falls
behind again by up to the limits of its backlog and its transport: more
than a second. The host goes on sending 60 frames a second to a decoder
that does 40, because all a client could say after its greeting was that
it needs a keyframe and ask what the clock reads.

The host already had two reasons to send fewer or smaller frames: a
connection that is congested, which holds a frame back before it is
encoded and leaves it out when a newer one comes
([ADR 0006](0006-real-time-flow.md),
[ADR 0016](0016-second-audit.md)), and the rate the connection carries,
which the encoder follows and which tells it how many frames a second it
is really given ([ADR 0027](0027-rate-control.md)). A slow decoder is a
third.

## Decision

**A new message, the decode rate (protocol version 8).** Tag `0x06`, and a
`u16`: the most frames a second the client is to be sent, 0 for every
frame there is. Delivered reliably: it holds until the client says
another, so it must arrive, and after what it said before. Three bytes,
and nothing else changes in the protocol.

- *Frames a second*, and not the time a frame takes the decoder: the host
  acts by the frame, a person reads frames a second in the report, and
  the client knows best what margin its decoder needs. The time a frame
  takes depends on the frames the host makes of the rate it is told, which
  the host would then have to guess back.
- *A number*, and not a plain "fewer" and "I keep up again": the host
  would have to find the rate by trying, a round trip and a catch-up at a
  time.

**What bounds it.** A client is a stranger
([ADR 0008](0008-clients-the-host-does-not-trust.md)), but this message
only ever makes its host send that client less, and encode less: it costs
the host nothing it would not spend anyway. Any number is taken as it is:
0 lifts the limit, one above what the source gives changes nothing, and
one a second costs the client its own frames. How often it may come: the
host takes the first at once and then no more than one change a second,
with the newest the client said meanwhile, because each change of the
frames a second costs an encoder of NVENC a keyframe
([ADR 0027](0027-rate-control.md)). The host takes one message a frame
from a client, as before, and holds at most eight.

**What the client measures** (`client/speed.rs`, with time handed in):

- How long its decoder took over each of its last 32 frames, keyframes
  aside: a keyframe is larger than the frames a decoder mostly gets, and
  comes when it was asked for. From that, the frames a second it decodes:
  32 over the time they took. The mean, because what waits is the sum of
  what each frame takes; a picture that changes changes it, and a window
  of 32 follows it within about a second.
- The timestamps of the last 32 frames that arrived, which say how many
  frames a second the stream brings, by the clock of the host.

**When it speaks:** when it is behind by more than 100 ms, the measure by
which it catches up ([ADR 0025](0025-a-bound-on-how-late-a-client-falls.md)),
and its decoder, by at least 8 frames, takes longer over a frame than there
is between the frames that arrive, and it would ask for fewer than it did
before. It asks for nine tenths of what its decoder decodes: a decoder
busy all the time falls behind at every frame that takes it longer than
most. A client that keeps up is not judged, and one that is behind while
its decoder keeps up with the stream says nothing:

- *Frames that waited for one before them*
  ([ADR 0026](0026-frames-wait-their-turn.md),
  [ADR 0033](0033-recovery-from-a-lost-frame.md)) are late for another
  reason. Their wait does not count towards how late the client is, as
  before, and it is not in the time the decoder takes either: a client
  that waited for a lost frame and has a decoder that keeps up asks for
  nothing.
- *A machine that paused*, or a burst of frames, is no reason either, by
  the same comparison.

Asking for fewer, the client catches up at the next chance, however soon
after its last catch-up: what waits was sent before the host knew, and the
spacing of ADR 0025 is for a client that nothing else helps.

**How the stream gets its frames back.** The client goes on timing its
decoder while it is sent fewer frames. Once its decoder has room for a
fifth more than it said, it asks for nine tenths of what it decodes; once
it has room for twice as many, it asks for every frame again. A decoder
that was slow for a second, or a machine that paused inside a decode,
holds the stream back until the client has timed 32 frames since, about
two seconds at 15 a second. The client says nothing within a second of
the last thing it said.

**The catch-up of ADR 0025 stays**, for what happens before the host has
adapted, for a decoder that gets slower than what it said, and for a host
that does not adapt.

**What the host does** (`host/pace.rs`, with time handed in):

- A frame waits until the client is due one, before it is encoded, and is
  left out when a newer one comes first: the door a congested connection
  holds frames at. The next frame is due a second divided by the rate
  after the last one was due, so that a frame that waited a few
  milliseconds for the host to look again does not slow the stream; and
  after the last one went if that was more than a frame's time later, so
  that a stream that stood still is not sent two frames at once to make
  up for it. Two frames may go close together, never more.
- **A picture sent again** while the screen stands still
  ([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)) **and a
  keyframe that is asked for wait their turn too.** The decoder decodes
  them as it does any frame, and the client said how many it decodes.
  Above 20 frames a second a picture sent again, 50 ms after the last
  frame, is never held; a keyframe waits a frame's time at the most,
  little next to the round trip of its request and the 250 ms between two
  keyframes.
- The encoder is told the frames a second it is then given at once: the
  lesser of what rate control would tell it and what the client said.
  The bitrate stays what the connection allows, so each frame gets a
  larger share of it: half the frames, twice as large. Fewer frames are
  finer frames and not a thinner stream. Rate control alone tells the
  encoder halves and doubles of what the source was asked for, and fewer
  only two seconds later ([ADR 0027](0027-rate-control.md)): 60 for 40
  frames, and each frame would get two thirds of what it may.
- The host's line of the second gains `client_fps`, what the client said,
  and the metric `host.client.fps`, so that a person sees why 40 frames a
  second are sent. The frames left out for it count as `skipped`, with
  those left out for the connection.

**Alternatives ruled out**

- *The host measuring the client.* It cannot see how long frames wait in
  the client's backlog, and a round trip says nothing of a decoder.
- *Asking for fewer before falling behind,* as soon as the decoder seems
  slower than the stream: a decoder close to its limit that keeps up
  would lose frames for nothing, on a measurement of a moment.
- *Forgetting the limit after a while* instead of measuring: a decoder
  that is still slow falls behind again each time, at the cost of a
  catch-up.
- *Letting keyframes and pictures sent again past the door:* they would
  put a frame more into a decoder that said it takes no more.
- *The median time of a frame,* which a pause or an odd frame moves less:
  a decoder whose frames alternate between fast and slow would be taken
  for faster than it is, and fall behind for good.

## Consequences

- A client whose decoder is too slow for its stream falls behind once, as
  before, says so, and is then sent what it decodes: its picture is a
  fraction of a second old instead of more than a second, and costs no
  more keyframes. On the machine below, 166 ms instead of 1.6 s, and 2 to
  3 catch-ups in 30 seconds instead of 6.
- It is shown fewer frames than its decoder could decode at full stretch:
  nine tenths at the most, and as little as three quarters, since it asks
  for more only once its decoder has room for a fifth more than it asked
  for. Below, 15 and 17 frames a second where it showed 19 and 20 that
  were late.
- A software decoder takes longer over the larger frames a lower rate
  brings, so a stream may settle below what the decoder would take of
  smaller ones. A client times its decoder by the clock, so a machine that
  pauses inside a decode makes it ask for less until it has timed enough
  frames since.
- With NVENC every change of what the client says costs a keyframe, as
  every change of the encoder's rate does
  ([ADR 0027](0027-rate-control.md)): at most one a second.
- A host whose source gives frames faster than it can encode them, as the
  test pattern does at 4K at 60 frames a second, still falls behind its
  source by itself; that is not this step.

## Measurements

On the development machine, while other agents built and streamed on it:
`cast-host --test-pattern` at 3840×2160 and 40 frames a second, H.264 from
NVENC at `--bitrate 20`, and `cast-client --no-window` over the loopback
interface, whose H.264 is Fedora's OpenH264. At 60 frames a second the
host itself makes fewer than 45 at this size, and OpenH264 alone decodes
about 38 a second of this picture, as many as the host sends at 40. So the
client was held to one core that a busy loop shared with it: its decoder
made 19 to 20 frames a second. 1,200 frames of the source a run, medians
of the client's reports of each second, the first two left out, and in
brackets the least and the most; before is the commit this step started
from.

| | Before, two runs | This step, two runs |
|---|---|---|
| Frames shown a second | 18.9, 19.9 (17.9 to 21.9) | 16.9, 14.9 (13.9 to 18.0) |
| `decode` | 1,722, 1,606 ms (409 to 3,803) | 137, 125 ms (102 to 189) |
| Capture to presentation | 1,745, 1,628 ms (432 to 5,044) | 168, 166 ms (136 to 220) |
| Catch-ups, and keyframes the host sent | 6 and 7, 6 and 7 | 2 and 3, 3 and 4 |
| Frames the host sent, and left out | 1,083 and 117, 1,052 and 148 | 515 and 685, 478 and 722 |
| What the client said | | 17; 15, then 18, then 15 |
| How the client ended | the host closed while it was seconds behind, and a request on the closed connection failed | in order |

- The client said what it decodes 0.9 and 1.1 s after the stream
  started, at its second catch-up: at the first it had not timed enough
  frames. In the second run it asked for more 23 seconds later, fell
  behind 5 seconds after that, and asked for 15 again: with the busy loop
  beside it, what its decoder made changed from one second to the next.
- A third run of each, with the busy loop stopped after 15 seconds: the
  client of this step asked for 19 and then 33 within two seconds of it,
  and was shown 32 to 35 frames a second from then on, 85 to 95 ms after
  their capture; its decoder makes 37 of these frames a second on a core
  of its own, so it did not ask for all 40. The client of before showed up
  to 39.8 frames a second, and caught up with a keyframe.

The session's tests show the same in one process, with a decoder that
takes 25 ms over a frame behind a host of 60 frames a second: the client
asks for 36 at the most, is then sent no more and decodes every frame it
is sent without asking for a keyframe, and once its decoder takes a
millisecond, asks for every frame and is sent 60 a second again.

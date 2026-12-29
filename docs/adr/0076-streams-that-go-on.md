# 0076. Streams that go on

- Status: accepted
- Date: 2026-12-29
- Refines: 0010 (the thread that presents stays while the others end with
  their connection), 0014 (a client that decodes a codec no more asks its host
  for another), 0020 and 0030 (what waits for a receiver is bounded by its
  bytes), 0036 (a picture larger than NVENC encodes is made smaller), 0051 (a
  client says that its connection was lost, and tries again), 0065 (the
  connection is made again once no way is left) and 0066 (a codec that a
  machine turns out not to encode or decode at this size)

## Context

A stream ended for reasons that pass. A connection that was gone for six
seconds closed the window of the client without a word. A frame that was not
encoded ended the stream of a host whose driver was back a moment later. A card
that was reset, one buffer of the desktop that did not add up, or a screen
wider than the card encodes in the codec agreed on, all did the same.

In the other direction, a hostile host could have its client hold some 830 MiB
of messages, and as much memory of its card as a few bytes of a stream
announce.

## Decision

### A client whose connection is lost connects again

**The client does it, and with no new message.** To its host it is a client like
any other that connects: it proves its identity, and the host looks up anew
whether it knows it and what it may do. It takes the place of its own older
connection, if the host has not noticed yet that that one is gone (ADR 0051).
What was held down there was let go of by then. The protocol keeps its version.

**The program says how to connect, and the session when.** `ClientPipeline`
takes a function that connects once. It is the one that made the first
connection, with the address, a direct path, a server and a relay as the user
asked for them. The name of the host is looked up each time, as the machine may
be on another network by then. Each attempt has a thread of its own, so that the
window goes on answering its user, and is left behind if they close it.

**It is for connections that were lost, and for no others.**

| The stream ended because | The client |
|---|---|
| nothing came any more, or the connection broke | connects again |
| its host refused it, also in the middle of a stream | says why, as before |
| its host closed in order, as when it stops | ends, as before |
| its user closed the window | ends, as before |
| another machine answers at the address | says so: its user has to pair the two anew |
| it had never been greeted | says so, as before |

A client that is refused when it is back, for having been forgotten meanwhile,
is told so and stops.

**For five minutes without a stream, in all.** The first attempt is made at
once, and the next ones after half a second, 1, 2, 4 and then 5 seconds each.
That outlasts a router or a host that starts again. The time without a stream
adds up over several losses until a stream has lasted a minute: a host that
loses each one after a second is not tried for ever.

**The window stays** with the last picture and says that the connection is made
again. It no longer controls anything: the pointer and the keys are those of
this machine. The first new picture takes the words away. What a client reports
at its end counts all its streams.

### A client that cannot decode what it asked for asks for something else

When no decoder takes a keyframe of a stream, the client leaves in order, and
connects again without that codec in its greeting. It does so if it has another
codec of video; uncompressed pixels are none, as they fit no network this is
for. This is what a card that gives up on HEVC needs on a machine whose
processor decodes H.264 alone. It takes a few hundred milliseconds more than a
message would, happens once in a stream if ever, and needs nothing of the host.

### A host goes on after its encoder failed

It is given the same frame again a quarter of a second later, for up to five
seconds, and the stream goes on with a keyframe. One that has never made a frame
ends the stream at once, as before: what is wrong there does not pass.

### A picture larger than NVENC encodes is made smaller

NVENC takes no H.264 wider or higher than 4,096 pixels. The card is asked for
its limit when a session is opened, and a larger picture is averaged down to
the largest of its shape with even sides. A screen of 5,120 by 1,440 is sent as
4,096 by 1,152.

*Agreeing on another codec* was the other way. It does not help: a client that
is sent H.264 is one that does not decode HEVC, or it would have been sent that,
and nothing else is left but uncompressed pixels.

It is done in memory, by four threads: 6.3 ms in the median for that screen on
the machine this was made on, 7.8 at the most. A picture on the card is read
back for it. It is only for those who would otherwise see nothing.

### A window goes on after its card was reset

SDL opens the device anew and says so. The window then makes its textures anew
too. A frame that fails in the five seconds after a reset is left out instead of
ending the stream: it may still be on the device as it was. The decoder there
fails at the next frame, and the one after it in turn goes on (ADR 0066).

### What does not add up is left out, and what is too large is refused

- A picture of odd width or height has a texture that is a column or a row
  larger, which repeats its last one: the bindings of SDL make no other.
- A decoder of video refuses pictures of more than 8,192 by 4,352 pixels, which
  is a display of 8K and a little more, before it makes room for any.
- One buffer of PipeWire that does not hold what it says is left out. The stream
  fails after 30 in a row.
- Messages that wait for the receiver take no more bytes together than the
  largest one may. Of the frames that wait for the decoder, no more come once
  32 MiB wait, where it was 64.

| Held for a hostile host, in MiB | Before | Now |
|---|---|---|
| waiting for the receiver | 8 × 64 | 64 |
| on its way there | 64 | 64 |
| being put together | 128 | 128 |
| waiting for the decoder | up to 128 | up to 96 |
| **together, at the most** | **832** | **352** |

A direct path beside the first connection has a task of its own that reads: it
can add 192 to either.

## Alternatives considered

- **A message to take a stream up where it was**, with a token. The host would
  have to keep a stream that nobody watches, and its client's rights with it. A
  keyframe costs less than what that could get wrong.
- **To connect again after a host closed in order.** Its user has stopped it, or
  shut the machine down.
- **A smaller limit for messages once a codec of video was agreed on.** It is the
  host that chooses, and a hostile one chooses uncompressed pixels.
- **To make a larger picture smaller on the card.** Less than a millisecond
  instead of six, and a program for CUDA to write and keep for a case that few
  have.

## Consequences

- A user who wants the stream to end when the network does has to close the
  window. `--help` says nothing of it, as there is nothing to choose.
- The pointer of the host, drawn over the picture, is as many times too large as
  the picture was made smaller.
- After a reset, a window over a screen that stands still is black until
  something changes there. SDL keeps the letters it draws the report and the
  notices with in a texture of its own, which it does not make anew as far as its
  source says.
- None of the reset was seen on Windows: the tests have SDL say that there was
  one.

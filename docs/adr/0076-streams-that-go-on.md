# 0076. Streams that go on

- Status: accepted; refined by 0079 (a window that is back sees the display that
  it had), 0080 (a client whose rights were changed comes back too, and says
  that there is no stream meanwhile) and 0082 (a picture that is too large for
  an encoder of Windows)
- Date: 2026-12-29
- Refines: 0010 (the thread that presents stays while the others end with
  their connection), 0014 (a client that decodes a codec no more asks its host
  for another), 0020 and 0030 (what waits for a receiver is bounded by its
  bytes), 0036 (a picture larger than NVENC encodes is made smaller), 0051 (a
  client says that its connection was lost, and tries again, and of its windows
  the last one opened has the stream), 0057 and 0058 (a host on Windows whose
  graphics card is lost opens both anew), 0065 (the connection is made again
  once no way is left) and 0066 (a codec that a machine turns out not to encode
  or decode at this size)

## Context

A stream ended for reasons that pass. A connection that was gone for six
seconds closed the window of the client without a word. A frame that was not
encoded ended the stream of a host whose driver was back a moment later. A card
that was reset, one buffer of the desktop that did not add up, or a screen
wider than the card encodes in the codec agreed on, all did the same.

In the other direction, a hostile host could have its client hold some 860 MiB
of messages, and as much memory of its card as a few bytes of a stream
announce.

## Decision

### A client whose connection is lost connects again

**The client does it, by a new connection.** To its host it is a client like
any other that connects: it proves its identity, and the host looks up anew
whether it knows it and what it may do. It takes the place of its own older
connection, if the host has not noticed yet that that one is gone (ADR 0051).
What was held down there was let go of by then.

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
| its host lost the graphics card of its screen | connects again, see below |
| its host broke the rules of the transport or of the protocol | ends: it would do so again |
| its host refused it, also in the middle of a stream | says why, as before |
| its host closed in order, as when it stops | ends, as before |
| its user closed the window | ends, as before |
| another machine answers at the address | says so: its user has to pair the two anew |
| it had never been greeted | says so, as before |

A client that is refused when it is back, for having been forgotten meanwhile,
is told so and stops.

**For five minutes, in all.** After a stream that lasted a minute the first
attempt is made at once, and the next ones after half a second, 1, 2, 4 and then
5 seconds each. That outlasts a router or a host that starts again. A stream
that lasted less counts as one more attempt that failed: the pauses go on
growing, and its time is part of the five minutes. Otherwise a host that greets
and goes was connected to a hundred times a second, and somebody on the way who
lets each greeting through and nothing more could keep that up for hours.

**The window stays** with the last picture and says that the connection is made
again. It no longer controls anything: the pointer and the keys are those of
this machine. The first new picture takes the words away. What a client reports
at its end counts all its streams. The decoders stay too, and are emptied when a
stream begins: one held the last picture of the stream before, and gave it as
the first of the new one.

**A user who closes the window is not made to wait.** In the five seconds before
the silence is noticed, the host is there as far as anybody knows. It has one
second to hear that its client leaves, and is hung up on. That is no error,
whatever the connection says.

### Of the windows of one machine, the last one opened has the stream

A user whose window waits for the network may open another one. When the network
is back, so is the first window, and it would take the stream from the one the
user looks at. Both prove the same identity.

So a client says which window it is when it greets: a number drawn by lot, the
same for as long as the window is open, and how long ago it was opened. This is
version 18 of the protocol. The host gives the stream to a connection of the
same client if it is of the same window as the one that has it, or of one opened
at the same time or later. Another one is told that it was replaced, says so to
its user, and does not try again.

The age says more than a mark for a return would. It also decides when both
windows had lost the connection, or the host was started again and remembers
neither. It is a length of time, as the clocks of two machines do not agree.

It gives nobody a right. It is compared among connections that have proved the
same identity and were let in for it, and one that lies takes the stream from
its own other window, as it could before. A client that says nothing counts as
opened just now.

### A client that cannot decode what it asked for asks for something else

When no decoder takes a keyframe of a stream, the client leaves in order, and
connects again without that codec in its greeting. It does so if its host sends
another codec of video that it has; uncompressed pixels are none, as they fit no
network this is for. Otherwise it ends, and says why. This is what a card that gives up on HEVC needs on a machine whose
processor decodes H.264 alone. It takes a few hundred milliseconds more than a
message would, happens once in a stream if ever, and needs nothing of the host.

### A host goes on after its encoder failed

It is given the same frame again a quarter of a second later, for up to five
seconds, and the stream goes on with a keyframe. One that has never made a frame
ends the stream at once, as before: what is wrong there does not pass.

### A host on Windows goes on after its graphics card was lost

When the driver of a card starts anew, all that was made on the card is of no use
any more: the capture, the encoder and the device both share. Asking for the
display again, as after a change of its mode, is asking the device that is gone.

**The host ends the stream and says that the card was lost**, a new reason for a
refusal, *screen lost*. **The client connects again**, by the same rules as after
a lost connection. The host opens the capture for it as for any client, and
before that looks whether the card of its encoders is gone. If so it looks for
its encoders anew. For five seconds after the loss, as long as it waits for an
encoder that fails, it tries again every quarter of a second. Then the client is
told that there is no screen. Encoders of other codecs than before count as none:
the clients were told of those.

Windows does not always say that a card is gone where it is asked for a display.
So each time the display is asked for, the device is asked first.

*To open both within the same connection* would spare the user about a second,
and have the numbers of the frames, the clock and the sound go over from one
capture to the next. It is left for later. NVENC on Linux has the same trouble
with its context of CUDA, and nothing there says that it is gone: it stays as it
was.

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
ending the stream: it may still be on the device as it was.

With Direct3D 11, SDL looks for a device that is gone only when it presents. A
frame in memory fails before that, when it is copied, and SDL says nothing. So
the window presents once, black, when drawing fails without a word, and asks
again.

The decoder on the card fails at the next frame. On Windows it has another one of
FFmpeg behind it, on the processor, and that one goes on (ADR 0066). It does so
for as long as the client runs: the decoder does not go back to the card.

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
| put back in order before it | 32 | 32 |
| **together, at the most** | **864** | **384** |

A direct path beside the first connection has a task of its own that reads: it
can add 192 to either.

## Alternatives considered

- **A message to take a stream up where it was**, with a token. The host would
  have to keep a stream that nobody watches, and its client's rights with it. A
  keyframe costs less than what that could get wrong.
- **A mark in the greeting that says that a window is back.** The host would have
  to know the window that has the stream to be the newer one, and would not when
  it was started again meanwhile.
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
- A window that died without a word keeps an older one of the same machine from
  coming back for up to five seconds, and that one stops for good. The user opens
  another.
- An encoder on another card than the screen, lost alone, ends the stream after
  five seconds as one that fails. The next client finds it anew.
- None of the reset was seen on Windows, on neither side: the tests have SDL, or
  a capture that is made up, say that there was one. That SDL finds it only when
  it presents was read in its source, version 3.4.22.

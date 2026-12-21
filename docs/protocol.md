# Protocol

Version: **8**. Implemented by `cast-proto`; its tests pin the layouts below.
`cast-session` implements the connection flow.

Host and client exchange messages over a transport that delivers each message
whole, so messages carry no length field. All integers are little-endian.

## Time

Every time in a message is a `u64` of microseconds.

A host has a **stream clock**, which counts from a moment the host fixes
before it sends its first frame and runs on evenly from there. What a host
says about time is a reading of that clock. The readings mean nothing on
another machine by themselves: a client relates them to its own clock with
[Ping and Pong](#ping-and-pong).

## Delivery

Every message is sent with one of two delivery classes, which the transport
provides:

| Class | Guarantee |
|---|---|
| Reliable | Arrives exactly once, after every reliable message sent before it |
| Unreliable | Arrives whole or not at all, in any order relative to other messages |

| Message | Class | Why |
|---|---|---|
| Hello | Reliable | The connection cannot start without it |
| Video | Unreliable | A frame that arrives late is worthless: a newer one replaces it |
| Keyframe request | Reliable | The stream cannot go on without its answer |
| Ping, Pong | Reliable | A client waits for the answer to one ping before it sends the next |
| Decode rate | Reliable | It holds until the client says otherwise, so it has to arrive, after what the client said before |

The class of a message also limits its size. A side ends the connection when
it receives a larger one:

| Class | Largest message | Accepted by |
|---|---|---|
| Reliable | 64 KiB | Both sides |
| Unreliable | 64 MiB | The client; a host accepts none |

## Message

| Field | Type | Meaning |
|---|---|---|
| tag | `u8` | Message type |
| body | bytes | Depends on the tag |

| Tag | Message |
|---|---|
| `0x01` | Hello |
| `0x02` | Video |
| `0x03` | Keyframe request |
| `0x04` | Ping |
| `0x05` | Pong |
| `0x06` | Decode rate |

Any other tag is an error.

## Hello

The first message each side sends.

| Field | Type | Meaning |
|---|---|---|
| magic | 4 bytes | ASCII `NQCT` |
| version | `u16` | Protocol version of the sender |
| count | `u8` | Number of codecs that follow |
| codecs | `count` × `u8` | Codec identifiers, see [Video](#video) |

A host lists the codecs it can send, the one it wants most first. A client
lists the codecs it can show.

A side ends the connection if the magic or the version differs from its own.
Versions must match exactly. What follows the version belongs to that
version: a side that reads another version reads no further, so that the
difference in versions is what it reports. Between sides of the same version,
a codec identifier that is not in the table and extra bytes are errors. A
codec listed twice counts once.

## Video

One encoded frame, sent by the host.

| Field | Type | Meaning |
|---|---|---|
| sequence | `u64` | Frame counter, starting at 0 |
| captured | time | What the stream clock read when the frame was captured |
| sent | time | What it read when the host handed the frame to the transport |
| flags | `u8` | Bit 0: keyframe. Other bits are reserved, sent as 0 and ignored |
| codec | `u8` | Codec identifier |
| payload | bytes | The codec's bitstream; runs to the end of the message |

| Codec | Identifier | Payload |
|---|---|---|
| Raw | `0x00` | See [Raw payload](#raw-payload) |
| H.264 | `0x01` | One access unit, as an Annex B byte stream |
| HEVC | `0x02` | One access unit, as an Annex B byte stream |

A keyframe can be decoded without any frame before it. In H.264 and HEVC it
carries the parameter sets it needs, so a stream can be picked up at any
keyframe. Every other frame depends on frames before it, and on none after.

H.264 and HEVC carry pictures of 8 bits a sample, with colour at half the
size in each direction (4:2:0), in the colours of BT.601 and in limited
range. The stream says so itself.

### Raw payload

Uncompressed pixels, for trying the rest without a codec.

| Field | Type | Meaning |
|---|---|---|
| width | `u32` | Width in pixels |
| height | `u32` | Height in pixels |
| format | `u8` | Pixel layout |
| pixels | bytes | Rows from top to bottom, without padding between them |

| Pixel layout | Identifier | Bytes of a pixel |
|---|---|---|
| BGRA | `0x00` | Blue, green, red, alpha |
| BGRX | `0x01` | Blue, green, red, and one that means nothing |

A payload whose pixels are not exactly what its width, height and layout
call for is an error.

## Connection flow

1. Both sides send Hello as soon as the connection exists, without waiting for
   the other.
2. Each side waits for the other's Hello, for at most 5 seconds. A Video
   message that arrives first has overtaken the greeting; it is discarded,
   and at most 64 are. A side whose wait runs out, or that receives one more
   such message, ends the connection.
3. The two greetings settle the codec of the stream: the first of the host's
   codecs that the client lists too. Each side works it out for itself. If
   there is none, both end the connection.
4. The host sends Video messages in that codec until the stream ends, then
   closes the connection in an orderly way. A client that leaves earlier
   closes the connection in an orderly way too, which ends the stream. A
   client ends the connection when it receives a frame of another codec.

A second Hello after the first is an error. After its Hello a client sends
requests for a keyframe, pings and decode rates and nothing else: a host
ends the connection when it receives anything else from it. A client ends
it when its host asks for a keyframe, sends a ping or a decode rate, or
sends a pong that answers no ping the client is waiting on.

## Sending video

While the transport reports that the connection is congested, the host holds
its newest captured frame back, before encoding it, and leaves it out when a
newer one comes first: a frame that would wait behind earlier ones is worth
less than the next one. `sequence` counts the frames that are sent, so a
frame left out is not a gap.

The first frame of a stream is a keyframe. After it the host sends one when
its client asks, in the next frame it sends, and no more often than every
250 ms: a client that asks more often is given fewer than it asks for.

A client that has said a [decode rate](#decode-rate) is sent no more
frames a second than it said. The host holds a frame back, before encoding
it, until the client is due one, and leaves it out when a newer one comes
first, as it does while the connection is congested. The next frame is due
a second divided by the rate after the last one was due, or after the last
one went if that was more than a frame's time later: two frames may go
close together, never more. Every frame waits its turn, the picture of a
screen that stands still sent again and a keyframe that was asked for
among them. What a client says takes effect at once, and after that no more
often than every second: what it says meanwhile takes effect, the newest of
it, a second after the last change.

## Receiving video

Unreliable delivery means frames can go missing or arrive out of order. The
client keeps the sequence number it expects next and, for each frame:

- **Lower than expected:** discards it. A newer frame arrived before it.
- **Higher, and no keyframe:** the frame arrived before frames it depends
  on, which may still come: a frame that lost a packet arrives after the
  frames sent after it. It waits for them, no more than 128 frames or
  32 MiB of them at once. When they come, they and the frames that waited
  are taken in order. Once the frame has waited a round trip and a half and
  30 ms, at most 500 ms, the client asks for a keyframe, and the frame
  waits on: the frames it depends on and the keyframe may each come first.
- **Equal, or a keyframe, or once the wait is given up:** the frames
  skipped in between count as lost. If any was skipped and the frame is no
  keyframe, it depends on a frame that is missing. The wait is given up
  when more frames would wait than may, and when the stream ends.

A frame that depends on a missing one cannot be decoded, and neither can
those after it, until a keyframe. The same holds from a frame that is no
keyframe and fails to decode. The client discards such frames and asks its
host for a keyframe. It asks again when another such frame arrives, or
while frames wait beyond their time, and no more often than every 500 ms: a
request is delivered reliably, and the host remembers it. A stream starts
the same way: nothing is decoded before its first keyframe.

A client that falls behind its host may also leave frames out, and then
asks for a keyframe in the same way.

A client whose decoder is why it falls behind says so with a
[decode rate](#decode-rate). It measures how long its decoder takes over
each of its last 32 frames that are no keyframes. It asks to be sent nine tenths of the frames a
second its decoder decodes by them, once it has measured 8 at least, when
it is more than 100 ms behind, the bound by which it leaves frames out, its
decoder takes longer over a frame than there is between the last frames
that arrived, and that is fewer than it asked for before. Then it may leave
out what waits at once, however soon after its last catch-up: those frames
were sent before its host knew. Once its decoder has room for a fifth more
than it asked for, it asks for that; for twice as many, it asks for every
frame again. It says nothing within a second of the last thing it said.

A keyframe that cannot be decoded is an error, and ends the connection.

## Keyframe request

Sent by a client that cannot decode what it receives, or that left frames
out to catch up. It has no body; extra bytes are an error.

## Decode rate

Sent by a client whose decoder decodes fewer frames a second than its host
sends: how many frames a second it is to be sent at the most.

| Field | Type | Meaning |
|---|---|---|
| most | `u16` | The most frames a second; 0 for every frame there is |

Extra bytes are an error. Any number is taken as it is: one above what the
host has changes nothing, and one below what the decoder decodes costs the
client its own frames. It holds until the client says another one.


How a client learns what the stream clock of its host reads, and how long the
way to the host and back takes.

**Ping**, sent by a client:

| Field | Type | Meaning |
|---|---|---|
| asked | time | What the client's own clock read when it asked |

**Pong**, the answer of a host:

| Field | Type | Meaning |
|---|---|---|
| asked | time | The `asked` of the ping it answers, unchanged |
| heard | time | What the stream clock read when the ping arrived |
| answered | time | What it read when the host handed the pong to the transport |

In both, extra bytes are an error.

A client sends its first ping when the greetings are done, and the next one
500 ms after the answer to the last arrived. It has at most one ping without
an answer. Its clock is its own: it may count from any moment, and `asked`
means nothing to the host.

A host answers every ping with one pong, in the order the pings arrived. It
answers when it gets to it, which may be a frame later: `heard` and
`answered` say how long that was.

### Measuring latency

With `received` for what the client's clock read when the pong arrived, one
exchange gives:

- **Round trip:** `(received − asked) − (answered − heard)`. The time the
  host took to answer is no part of the way.
- **How far the stream clock is ahead of the client's:**
  `((heard − asked) + (answered − received)) / 2`, which is exact when the
  way there is as long as the way back, and off by half the difference when
  it is not.

The shorter the round trip, the less that difference can be. A client
remembers its last 16 exchanges and goes by the one with the shortest round
trip.

A frame is then as old, when the client shows it, as the client's clock says
since the moment the stream clock read `captured`. Between `captured` and
`sent` the frame was with its host; between `sent` and its arrival, on the
way.

## End of a connection

- **Orderly close:** the stream is over. Everything sent before the close was
  given the chance to arrive.
- **Anything else** (silence, a vanished peer): the connection was lost, and
  the side that notices reports an error.

## QUIC mapping

Version: **2**. Implemented by the `quic` backend of `cast-transport`; its
tests pin what follows. See [ADR 0004](adr/0004-transport-contract.md),
[ADR 0006](adr/0006-real-time-flow.md) and
[ADR 0008](adr/0008-clients-the-host-does-not-trust.md).

The connection uses TLS 1.3 with the ALPN name `niquincast/2`, where the
number is the version of this mapping. The host proves an identity that the
client recognizes by its fingerprint
([ADR 0005](adr/0005-host-identity.md)).

Messages travel on unidirectional streams opened by their sender. The first
byte of a stream says what it carries:

| First byte | Stream | Content after the first byte |
|---|---|---|
| `0x00` | Reliable | Any number of messages, each preceded by its length as a `u32` |
| `0x01` | Single message | One unreliable message, which runs to the end of the stream |

- A side opens at most one reliable stream. It finishes that stream when it
  closes the connection, and at no other time.
- A stream that ends before its first byte, or a single-message stream that
  is reset, carries nothing and is ignored.
- No message is larger than 64 MiB. Below that, each side accepts what the
  protocol allows it to receive (see [Delivery](#delivery)).
- At most 64 streams may be open towards a side at once.
- A side keeps taking and acknowledging what it is sent. It has stalled
  when, for 10 seconds, it lets no stream open or takes nothing of a message
  that waits for it, or acknowledges nothing of what it was sent.

A side closes the connection when its peer does anything else: an unknown
first byte, a second reliable stream, a reliable stream that is reset or
ends inside a message, a message over the limit, or a stall.

| Close code | Meaning |
|---|---|
| 0 | Reserved: what QUIC sends when a connection is dropped |
| 1 | Orderly close, after delivering every message |
| 2 | The connection was dropped without being closed |
| 3 | The peer broke the rules above |

A host answers the first packet from an address with a QUIC Retry, and goes
on only with a client that proves it receives there. It lets a few clients
wait to be served and refuses the others before the handshake, as QUIC
refuses a connection. A host that stops listening closes the clients that
still wait with code 2.

The connection ended in an orderly way when the peer finished its reliable
stream or closed with code 1. Any other end means the connection was lost.

## Changing the protocol

Any change to the message layouts, to the connection flow or to what a
codec's payload may hold requires bumping `PROTOCOL_VERSION`, updating this
document and updating the tests in `cast-proto` and `cast-session`. Any change to the QUIC mapping requires
bumping the number in its ALPN name instead, with the tests of the backend.

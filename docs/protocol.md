# Protocol

Version: **6**. Implemented by `cast-proto`; its tests pin the layouts below.
`cast-session` implements the connection flow.

Host and client exchange messages over a transport that delivers each message
whole, so messages carry no length field. All integers are little-endian.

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
| timestamp | `u64` | Presentation time in microseconds since the stream started |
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
requests for a keyframe and nothing else: a host ends the connection when it
receives anything else from it, and a client when its host asks for a
keyframe.

## Sending video

The host leaves out a captured frame, before encoding it, while the transport
reports that the connection is congested: a frame that would wait behind
earlier ones is worth less than the next one. `sequence` counts the frames
that are sent, so a frame left out is not a gap.

The first frame of a stream is a keyframe. After it the host sends one when
its client asks, in the next frame it sends, and no more often than every
250 ms: a client that asks more often is given fewer than it asks for.

## Receiving video

Unreliable delivery means frames can go missing or arrive out of order. The
client keeps the sequence number it expects next and, for each frame:

- **Lower than expected:** discards it. A newer frame arrived before it.
- **Equal or higher:** the frames skipped in between count as lost. If any
  was skipped and the frame is no keyframe, it depends on a frame that is
  missing.

A frame that depends on a missing one cannot be decoded, and neither can
those after it, until a keyframe. The same holds from a frame that is no
keyframe and fails to decode. The client discards such frames and asks its
host for a keyframe, again every 500 ms until one arrives. A stream starts
the same way: nothing is decoded before its first keyframe.

A keyframe that cannot be decoded is an error, and ends the connection.

## Keyframe request

Sent by a client that cannot decode what it receives. It has no body; extra
bytes are an error.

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

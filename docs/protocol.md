# Protocol

Version: **2**. Implemented by `cast-proto`; its tests pin the layouts below.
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

## Message

| Field | Type | Meaning |
|---|---|---|
| tag | `u8` | Message type |
| body | bytes | Depends on the tag |

| Tag | Message |
|---|---|
| `0x01` | Hello |
| `0x02` | Video |

Any other tag is an error.

## Hello

The first message each side sends.

| Field | Type | Meaning |
|---|---|---|
| magic | 4 bytes | ASCII `NQCT` |
| version | `u16` | Protocol version of the sender |

A side ends the connection if the magic or the version differs from its own, or
if the message has extra bytes. Versions must match exactly.

## Video

One encoded frame, sent by the host.

| Field | Type | Meaning |
|---|---|---|
| sequence | `u64` | Frame counter, starting at 0 |
| timestamp | `u64` | Presentation time in microseconds since the stream started |
| flags | `u8` | Bit 0: keyframe. Other bits are reserved, sent as 0 and ignored |
| codec | `u8` | Codec identifier |
| payload | bytes | The codec's bitstream; runs to the end of the message |

| Codec | Identifier |
|---|---|
| Raw | `0x00` |

## Connection flow

1. Both sides send Hello as soon as the connection exists, without waiting for
   the other.
2. Each side waits for the other's Hello. A Video message that arrives first
   has overtaken the greeting; it is discarded.
3. The host sends Video messages until the stream ends, then closes the
   connection in an orderly way.

A second Hello after the first is an error.

## Receiving video

Unreliable delivery means frames can go missing or arrive out of order. The
client keeps the sequence number it expects next and, for each frame:

- **Lower than expected:** discards it. A newer frame was already presented.
- **Equal or higher:** presents it. The frames skipped in between count as
  lost.

## End of a connection

- **Orderly close:** the stream is over. Everything sent before the close was
  given the chance to arrive.
- **Anything else** (silence, a vanished peer): the connection was lost, and
  the side that notices reports an error.

## Changing the protocol

Any change to these layouts or to the connection flow requires bumping
`PROTOCOL_VERSION`, updating this document and updating the tests in
`cast-proto` and `cast-session`.

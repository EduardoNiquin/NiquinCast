# Protocol

Version: **1**. Implemented by `cast-proto`; its tests pin the layouts below.

Host and client exchange messages. The transport delivers each message whole,
so messages carry no length field. All integers are little-endian.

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

The first message of a connection. Today only the host sends it.

| Field | Type | Meaning |
|---|---|---|
| magic | 4 bytes | ASCII `NQCT` |
| version | `u16` | Protocol version of the sender |

The receiver closes the connection if the magic or the version differs from its
own, or if the message has extra bytes. Versions must match exactly.

## Video

One encoded frame.

| Field | Type | Meaning |
|---|---|---|
| sequence | `u64` | Frame counter, starting at 0 |
| timestamp | `u64` | Presentation time in microseconds since the stream started |
| flags | `u8` | Bit 0: keyframe. Other bits are reserved and sent as 0 |
| codec | `u8` | Codec identifier |
| payload | bytes | The codec's bitstream; runs to the end of the message |

| Codec | Identifier |
|---|---|
| Raw | `0x00` |

## Connection flow

1. The host sends Hello.
2. The host sends Video messages until the stream ends.
3. The host closes the connection.

## Changing the protocol

Any change to these layouts requires bumping `PROTOCOL_VERSION`, updating this
document and updating the layout tests in `cast-proto`.

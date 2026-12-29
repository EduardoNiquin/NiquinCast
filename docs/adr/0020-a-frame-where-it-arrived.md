# 0020. A frame where it arrived

- Status: accepted; refined by 0030 (a message joined from its datagrams, and
  a stream that holds a reliable message) and 0076 (what waits for the
  receiver is bounded by its bytes)
- Date: 2026-12-21
- Refines: 0008 (what a side accepts, and what it holds), 0017 (step 8,
  fewer copies per frame)

## Context

[ADR 0017](0017-decoding-on-the-graphics-card.md) moved fewer copies per
frame to M3 with four things left, all on the client. On its way from the
transport to the decoder an encoded frame was copied three times:

1. QUIC hands a message over in the parts its packets carried, and
   `read_to_end` joined them into memory of its own, filled with zeros
   first.
2. `Message::decode` copied the payload of a video message out of it.
3. The decoder copied the bitstream again: FFmpeg's into a packet with room
   after it, which FFmpeg's readers read a little past the end of; the raw
   one into the pixels of a frame.

And a stream took a message 1.25 MB at a time: what QUIC lets a stream
hold before its reader makes room is what it allows by default, whatever
the message.

Two rules shape the answer. `cast-transport` moves opaque messages and
knows nothing of FFmpeg or of the protocol. Layers do not know each other:
the codec and the transport meet only in `cast-session`.

## Decision

**A frame owns the memory it arrived in**

- `Decoder::decode` takes the frame instead of borrowing it.
- An `EncodedFrame` holds its bitstream as a `Payload`, from `cast-frame`:
  a buffer, and where in it the bytes start. The bytes lie at the end of
  the buffer, after a header that was read off them; nothing moves them.
  It reads as the bytes it holds, so a frame that an encoder made from
  memory of its own is the same as before.
- `Message::decode` takes the bytes of the message. It reads the header of
  a video message, and the frame keeps the rest where it lies.
- The raw decoder makes the frame of the pixels where they lie, after the
  header of the raw payload: a frame in packed pixels may hold a `Payload`
  too.
- FFmpeg's decoder gives FFmpeg the memory as a buffer of its own, with
  the frame inside it, and FFmpeg frees it when it is done with the frame.
  It used to be handed a copy.

**The room after a bitstream: asked for by the session, left by the
transport, used by the codec**

- `cast-codec` says how many bytes after a bitstream a decoder may read:
  `BITSTREAM_PADDING`, 64, what FFmpeg asks for. A test holds it to
  FFmpeg's number.
- `ReceiveLimits`, which already said what a connection accepts, says how
  much room the memory of every message it takes has after its end:
  `tailroom`. The transport leaves that room and knows nothing of what it
  is for, as it knows nothing of what its messages mean.
- `cast-session`, the one crate that knows both, asks for
  `BITSTREAM_PADDING` in what a client accepts. The programs pass that on
  to the transport as they did the limits.
- The decoder writes the zeros FFmpeg needs into that room. A frame that
  comes without it, from a transport that was not told or from a test, is
  moved to memory that has it: one copy, as before.
- QUIC's receiver joins the parts of a message into memory of the size of
  the message and the room after it, once and without filling it first.

**A stream holds a whole message**

- What a stream may hold before its reader takes it is the largest message
  the side accepts, where it was the smaller of that and 1.25 MB. A host
  sends a frame at once instead of a window at a time, a round trip apart.
- A host, which accepts 64 KiB from a client, is not changed. A client,
  which accepts 64 MiB from its host, is: see the consequences.

**Ruled out**

- *Splitting a message in the transport, the first bytes apart from the
  rest.* It would hand the decoder a bitstream at the start of its memory
  and leave `EncodedFrame` as it was, but a transport would then cut its
  messages where the protocol puts the end of a header.
- *A decoder that names the room it needs.* The connection is made before
  the greetings choose a decoder, so the room has to be known before any
  decoder is.
- *Moving the payload to the front of its memory.* It saves the
  allocation and copies all the same.
- *The `bytes` crate in `cast-frame`.* Its buffers say nothing of the room
  after their end, and a foundation crate would depend on it for one type.

## Consequences

- An encoded frame is copied once on the client, out of the packets it
  arrived in. A raw frame is shown from that copy.
- Measured with the two programs on one machine while other builds ran,
  a raw test pattern over QUIC on the loopback interface, medians of the
  client's report over 15 seconds:
  - 1080p: `decode` takes 0.01 to 0.02 ms a frame instead of 1.5 to
    1.7 ms. The
    stream window alone took the client from 10 frames a second to 52 to
    55, and `queue` from 73 ms to 13 ms: a build with the old window and
    everything else new was measured at 10 frames and 76 ms.
  - 4K: `decode` takes 0.02 ms instead of 12.7 ms. The host makes 3
    frames a second of that pattern, so the rest did not change.
  - An 8.3 MB message through the relay of the transport's tests, 100 ms
    of round trip, once the connection has started: about 490 ms instead
    of 790 ms. At 20 ms of round trip the relay is what limits it, 350 ms
    both ways.
- A video codec's frames are about 40 kB, and the copies that are gone
  took microseconds of them. What the window gives is for a frame larger
  than 1.25 MB, as every raw frame of 1080p is.
- What a host can make its client hold grows: its windows let the host
  have it keep about 512 MiB besides the eight messages of up to 64 MiB
  that may wait to be taken, where they let it keep 80 MB. A client trusts
  the host it names by its fingerprint, and the limits of a client follow
  the protocol, not the stream; limits that follow the size of the stream
  are left in the roadmap.
- A picture decoded on the processor is still copied out of FFmpeg's
  memory, 0.06 ms at 1080p, and the host still copies a frame twice on its
  way to the card. Neither is this step.
- A transport that is not given limits, the loopback one, leaves a message
  as it was sent. Its frames reach an FFmpeg decoder without the room, and
  are copied; it is used in tests, with the raw codec.

# 0003. Hand-written binary wire format over a message transport

- Status: accepted; refined by 0004 (delivery classes), 0012 (what a
  version covers) and 0013 (the codecs in a greeting) and 0014 (the request for a keyframe)
- Date: 2026-12-15

## Context

Host and client need a wire format from the first frame, and it will evolve:
negotiation, input, audio and loss recovery are still to come. Video dominates
the traffic and its payload is an opaque bitstream that must not be copied or
re-encoded more than necessary.

## Decision

- The transport moves whole, opaque messages; it preserves boundaries and knows
  nothing about their content.
- `cast-proto` encodes messages by hand: a one-byte tag followed by fixed
  little-endian fields, with the video payload running to the end of the
  message.
- The connection opens with a greeting carrying magic bytes and a protocol
  version; peers must match exactly.
- The format is specified in `docs/protocol.md` and pinned by layout tests.

## Consequences

- The video header is 19 bytes and the payload is written with a single copy;
  no schema compiler or serialization dependency is needed.
- Every new message costs hand-written encode and decode code with tests. If
  control messages multiply, a schema-based format for the control channel can
  be introduced under a new protocol version.
- Exact version matching means host and client must be updated together until
  capability negotiation exists.
- How messages map to packets (fragmentation, reliability classes, error
  correction) is left to the transport and decided with the first network
  backend.

# 0004. Transport contract and its QUIC mapping

- Status: accepted; refined by 0006 (flow, close and limits), 0007
  (receiving with a time limit), 0008 (limits by class, stalled peers
  and the listener), 0030 (unreliable messages in datagrams, with
  forward error correction), 0051 (a contract for what waits for
  clients), 0055 (prompt messages) and 0065 (a connection of more than one
  way, and a sender that says it was interrupted)
- Date: 2026-12-15
- Refines: 0001 (transport), 0003 (wire format)

## Context

The first transport contract moved messages one way with a single guarantee,
which was enough for an in-process test transport. A network transport needs
more: input and control must flow back to the host, a lost greeting must be
retransmitted while a late video frame must not hold back the next one, and
the receiver must be able to tell the end of a stream from a dead peer.

ADR 0001 planned QUIC datagrams for video. A frame is far larger than a
datagram, so that plan also needs fragmentation, reassembly and, to be useful
over lossy links, error correction.

## Decision

**Contract**

- A connection has a sending and a receiving half, usable from different
  threads.
- Every message is sent with a delivery class: *reliable* (exactly once, in
  order) or *unreliable* (whole or not at all, in any order). The session
  assigns the class of each message as the protocol specifies; the transport
  chooses the mechanism.
- A connection ends with an orderly close, which first lets sent messages
  arrive, or it is lost. Dropping a connection without closing it tells the
  peer it was lost.

**QUIC mapping**

- Every message travels on a unidirectional stream opened by its sender. One
  long-lived stream per direction carries all reliable messages; each
  unreliable message gets a stream of its own.
- Streams are sent in the order they were written, each one whole before the
  next (`send_fairness` off). QUIC's default, taking turns between streams,
  let small messages overtake a large one sent before them: the frames after
  a keyframe would arrive first and the keyframe would be discarded as late.
- One task reads every incoming stream, in the order their data arrives.
  Unreliable messages that reach the machine in order are therefore delivered
  in order; one overtakes another only while that other is incomplete. A task
  per stream let the scheduler reorder complete messages, which showed up as
  lost frames on a single-core machine.
- The host admits clients in the background. A few may wait for the
  application to take them; beyond that they are turned away.
- The backend owns a small async runtime and exposes the blocking traits, as
  ADR 0002 prescribes.

**Datagrams are deferred.** A stream per unreliable message already gives the
property that matters most, no frame waits for another, without fragmentation
or error-correction code. The cost is that a lost packet delays its own frame
by a retransmission. That is negligible on a local network and is the thing to
measure before building the datagram path.

## Consequences

- The session already treats video as lossy and unordered, so replacing the
  mechanism behind the unreliable class will not touch it.
- Every frame arrives over streams, which makes end-to-end tests exact.
- Sending blocks when the network or the client is slower than the source: the
  host falls behind instead of dropping frames. A real-time policy (drop or
  skip when late) is needed before real capture.
- An idle or slow client keeps a connection open; a peer that vanishes is
  noticed after five seconds of silence.
- A hostile peer can make the receiver hold up to eight messages of 64 MiB.
  The limits are constants in the backend and should tighten once real codecs
  define realistic message sizes.

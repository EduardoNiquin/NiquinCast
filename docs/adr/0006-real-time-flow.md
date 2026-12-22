# 0006. Real-time flow and the end of a connection

- Status: accepted; refined by 0008 (a close gives up on a peer that stops
  acknowledging), 0019 (congestion control for video), 0027 (rate
  control: frames get smaller before they are skipped) and 0030 (what is
  congested and what a close waits for, with datagrams)
- Date: 2026-12-15
- Refines: 0004 (transport contract and its QUIC mapping)

## Context

The first runs between two machines on different networks (270 ms of round
trip, about 2 Mbit/s) showed what a local network had hidden:

- The host never skipped a frame. Whatever the link could not carry queued
  inside the transport, so a stream meant to last 5 seconds took 15, and the
  picture fell further behind the longer it ran.
- An orderly close gave up after five seconds. On a slow link the last frames
  of a stream were cut off, and the client saw a lost connection.
- An orderly close reached the peer only as the code of the frame that closes
  a QUIC connection. That frame travels once; when it is lost, the peer waits
  for its idle timeout and reports a lost connection although it received
  everything.
- A peer that broke the rules was disconnected, but the sending half of the
  connection reported an ordinary close, so the log named no cause.

## Decision

**Contract**

- A sender can be asked whether the connection `is_congested`: whether a
  message sent now would wait behind earlier ones. A source of real-time data
  asks before producing each message and skips it while the answer is yes.
  Sending anyway still works and blocks, as before.
- `close` waits until everything sent has been delivered, however long that
  takes, and returns an error when the connection is lost first.
- Dropping the sending half without closing it tells the peer the connection
  is lost, even while the receiving half is still in use.

**Host policy**

- The host asks before encoding and skips the captured frame while the
  connection is congested. A compressed frame cannot be left out once later
  frames depend on it, so the decision cannot come later.
- Sequence numbers count the frames that were sent. A gap still means a lost
  frame to the client; a skipped frame is invisible to it.

**Congestion over QUIC**

A connection is congested when any of these holds:

- The peer has not granted credit to open another stream. The receiver
  advertises 64 streams, so this is a receiver that is not reading.
- More unacknowledged bytes of unreliable messages are in flight than the
  congestion window allows. The rest would only queue in this process.
- The round trip is longer than the shortest one of the last 10 to 20 seconds
  by more than a quarter plus 50 ms. Data is queueing somewhere on the path.

With nothing in flight a connection is never congested: sending is what
measures the path again.

**End of a connection**

- A sender that closes finishes its reliable stream first, opening it if it
  never sent a reliable message. The receiver treats the end of that stream
  as the orderly end of the connection, whatever happens to the connection
  afterwards.
- Close code 0 is what QUIC sends for a connection that is simply dropped. It
  is reserved; the codes of this transport start at 1.
- A violation found by the receiving half is kept for the sending half, so
  both report the same cause.
- The ALPN name carries the version of the QUIC mapping (`niquincast/1`).
  Peers that disagree on it fail the handshake instead of misreading each
  other. The mapping is specified in `docs/protocol.md`.

## Consequences

- On the measured link the host keeps to its clock: what the link cannot carry
  is skipped at the source instead of arriving late. A stream of 5 seconds
  takes 5 seconds, where it took up to 19, and ends with an orderly close.
- How much the link carries is decided by QUIC's congestion control, which
  the signal only reports. The default, Cubic, shrinks its window at every
  lost packet and grows it back slowly when the round trip is long. On the
  measured link one packet lost in the first second left a stream at 1 to 5
  frames per second for its 5 seconds, while a stream that lost none reached
  60 within three.
- BBR, which the QUIC library ships as experimental, was tried and not
  adopted. It carried a 4 Mbit/s stream at full rate from the first second,
  but it estimated the link at many times its capacity (a window of 14 MB)
  and, given a source faster than the link, lost 7% to 36% of its packets.
  A controller suited to real-time video is part of rate control.
- Every connection logs the state of its path when it ends (round trip,
  window, packets sent and lost), which is what explains a stream that
  skipped many frames.
- The policy is on or off. It keeps latency bounded but does not use the link
  well: the frame rate drops while the frames stay as large as before. Rate
  control, which makes frames smaller instead of fewer, replaces it once a
  real encoder exists.
- The signal is an estimate built from the statistics of one QUIC library. It
  lives behind the contract, so a datagram transport can answer the same
  question its own way.
- A peer that stays connected but stops acknowledging data still blocks
  `send` and `close`. Nothing bounds that wait yet; see the known limits in
  `docs/architecture.md`.
- Closing costs a stream when no reliable message was ever sent.

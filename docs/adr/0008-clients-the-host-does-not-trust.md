# 0008. Clients the host does not trust

- Status: accepted; refined by 0012 (what the first audit found it had
  promised and not done), 0020 (room after every message, and a stream that
  holds a whole one), 0030 (what a peer can make a side hold of messages in
  datagrams, and the stall of a sender of them), 0035 (a client may say how
  many frames it decodes, which only ever makes its host send less), 0043
  (what a client can make a host send while they look for a direct path, and
  where to), 0044 (every client proves who it is), 0045 (a thread listens to
  the client all the time), 0048 (what a client holds down is let go of when
  it is gone), 0051 (a busy host says so, and what is logged of a client),
  0054 (how many gamepads a client may have a host make up), 0064 (a host
  streams to nobody it does not know, has more places to wait and few for one
  address, gives a handshake a deadline, and hangs up on a client that has to
  leave), 0065 (a client that the host knows may have it look for a direct
  path again), 0070 (what strangers can have of a server on the internet,
  and of the hosts that are found through it) and 0072 (what they can have of
  one that passes streams on)
- Date: 2026-12-15
- Refines: 0004 (transport contract), 0006 (real-time flow), 0007 (bounded
  waits)

## Context

The host was written for a client that behaves. Four things let one that
does not, or that merely fails, do more than it should:

- **The host never listened.** After the greeting it only sent. What a
  client sent piled up in the transport, eight messages of up to 64 MiB
  each. A client that left in an orderly way was noticed when the next send
  failed, and the stream was reported as failed.
- **One size limit for everything.** The 64 MiB that a video frame may need
  also applied to what a host receives, which is a greeting of seven bytes.
- **A peer could stall.** One that kept its connection alive but gave no
  credit to send, or acknowledged nothing, held the host in `send` or
  `close` for as long as it liked. A request to stop waited behind it
  ([ADR 0007](0007-bounded-waits-and-stopping.md) left this open).
- **The listener served strangers first.** It completed the handshake of
  every client and only then found that there was no room. A client that
  left kept its place until it was accepted. A first packet from any
  address, forged or not, was answered with the whole first flight of a
  handshake. A listener that was dropped while one of its connections lived
  went on completing handshakes. Every failed attempt was logged as a
  warning.

## Decision

**The host listens to its client**

- Before every frame the host takes what the client has sent, without
  waiting. The orderly end of the connection ends the stream, with a result
  and no error; the host does not close a connection its client has closed.
  Any message is an error that ends the session: a client has nothing to say
  after its greeting.
- Taking without waiting is a receive with a deadline of now. A deadline
  that has passed therefore still takes a message that is waiting, where
  ADR 0007 returned at once.
- When `send` or `close` fails, the cause is on the receiving half: a client
  that left ends the connection, and sending on it fails from then on. The
  host waits up to one second for that half to say how the connection
  ended. An orderly end is a client that left; anything else is the failure
  that was reported.
- A thread that reads the client side all the time was not chosen. It adds a
  thread and state shared with it for something one look per frame gives,
  and the host has nothing to do with what a client says yet. It comes back
  into question when clients send input.

**What a side accepts depends on the class and on the side**

- A connection is made with the largest reliable and the largest unreliable
  message it accepts (`ReceiveLimits`). What it sends keeps the limit of the
  QUIC mapping, 64 MiB.
- Each pipeline says what its connection should accept, and the programs,
  which make the connections, pass that on. A host accepts reliable messages
  of up to 64 KiB and no unreliable ones. A client accepts the same reliable
  messages, and unreliable ones of up to 64 MiB.
- The limits are enforced by the transport because that is where messages
  are held before the session sees them. A host now holds at most eight
  messages of 64 KiB from its client.

**A peer that stalls is given up on**

- A wait for the peer to take data, which is a stream that opens or room for
  some more bytes of a message, lasts at most ten seconds. Every part of a
  message that is taken starts that time again.
- While `close` waits for what was sent to be acknowledged, the peer has to
  acknowledge something every ten seconds. The time a close takes still has
  no limit, as [ADR 0006](0006-real-time-flow.md) requires for slow links.
- A peer given up on has broken the rules of the transport. The connection
  closes with the code for that, and both halves report the cause.
- Acknowledgements are counted in ACK frames received, because the QUIC
  library does not say how much of a stream has been acknowledged. A peer
  that acknowledges only keep-alive packets is therefore not caught.
- A limit on the whole duration of a send or a close was not chosen: it
  cuts off slow links, which is the fault ADR 0006 removed. A floor on the
  pace was not chosen either. It is what stops a peer that takes a little
  now and then, but it needs to know how much is outstanding on every
  stream, which the library does not tell. It stays open.

**The listener spends nothing on a stranger**

- The first packet from an address is answered with a QUIC Retry: one small
  packet that the client must echo, which proves that it receives at the
  address it claims. Every connection pays one more round trip for it. It
  is done always, and not only under load, so that there is one path to
  test.
- Clients wait in a room with four places. A place is held from the moment
  a client with a proved address starts its handshake, and is freed when
  the client is accepted, leaves, or fails to connect.
- A client that finds no place is refused before the handshake, the way
  QUIC refuses a connection. The close code for a busy host is gone.
- Dropping the listener closes the room: the clients that wait are told
  that the host stopped listening, and those that arrive later are refused.
  Connections that were accepted live on.
- Nothing a stranger can cause is logged above `debug`, except that a
  client connected.
- `accept` can no longer fail, so it returns a connection or nothing.

**Versions**

- The QUIC mapping becomes version 2 (`niquincast/2`): limits by class, the
  stall rule, and one close code fewer.
- The protocol stays at version 3. Its messages and its flow are the same;
  the host now enforces what version 3 already said of a client.

## Consequences

- A client that leaves ends its stream cleanly on the host, which goes on
  to serve the next one.
- A peer that stalls costs its host between ten and twenty seconds, and a
  request to stop waits no longer than that.
- A stream of raw frames needs a link that carries about 125 kbit/s: below
  that, a frame larger than the window of its stream sees no progress for
  ten seconds and is taken for a stall.
- The host is still not safe to expose. It does not authenticate clients,
  so anyone who reaches it can watch the stream and occupy its only place
  for as long as they like. A peer that is slow on purpose is not given up
  on. Both are for the milestone that takes the host to the internet.
- The tests gained a peer that runs QUIC with settings of its own, and a
  relay that stops carrying one way and records what crosses it.

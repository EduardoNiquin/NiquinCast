# 0043. A direct path between two machines that have a slower one

- Status: accepted; refined by 0064 (only a client that the host knows is
  helped to a direct path), 0065 (the first connection stays, for when the
  path stops working, a path is looked for again, and each side has two ends
  while it is, so that it opens whichever side is behind a network that
  learns), 0070 (a path opens without a first connection), 0072 (a path is
  taken that is a little slower than a relay), 0080 (it is looked for
  without being asked, once the stream has begun) and 0091 (an attempt that
  nobody answers is given up sooner)
- Date: 2026-12-23
- Refines: 0005 (a host may be reached by a second connection, which
  proves the same identity) and 0008 (what a client can make a host send,
  and where to)

## Context

A client reaches its host by an address its user gives. That
address is often one of a private network such as Tailscale's, which finds
its own way between two machines.

That way can be a long one. On one that was measured it took 270 ms there
and back, 134 of the 170 to 200 ms from capture to presentation, between
two machines 5 ms apart: a network may send what it does not recognize a
long way round, and what it takes for a call by the short one. Measured
with small packets:

| What the session begins with | There and back |
|---|---|
| Plain datagrams | did not arrive |
| The first packet of QUIC | did not arrive |
| Connectivity checks of ICE, first session to a port | did not arrive |
| Connectivity checks of ICE, sessions after it | 7.5 ms, and so does anything that follows them |

What did not arrive went the long way, came from an address the home's
router had sent nothing to, and was dropped there. That the first session
to an address and port goes one way and those after it another fits a
network that learns what a session is while it lasts, and applies it to
the next.

The user asked for what Parsec does between the same machines, which had
noted 8.7 ms there.

## Decision

Two machines that are connected look for a shorter way, when both were
told to: `--direct` on the host and on the client.

- **The first connection introduces them.** Each side asks a public STUN
  server for the address the internet sees it at, and tells the other over
  the connection they have, which is encrypted and has proved who the host
  is. No server of ours is needed. A signaling service takes the place of
  that connection when there is one, for machines with no network in
  common.
- **Both ends open the path at once**, with binding requests of STUN to
  each other's address every 50 ms: the connectivity checks of ICE
  (RFC 8445), without its credentials, its roles or its lists of
  candidates. Each router takes the other side's packets for answers. The
  same checks are what makes such a network take the short
  way. It is the real thing and not a likeness: each check is answered,
  and its answer decides.
- **QUIC takes over the socket the checks went out of.** The client
  connects again, over the path, and expects the same fingerprint. The
  first packet that is no check tells the host that the path works.
- **The client decides.** It tries four times, a second each, from a new
  port each time, to the same port of the host. It moves only if a check
  took less there and back than the first connection does, and goes on
  checking for the whole second before it takes a path for the slower one:
  the first answer alone decided until 2026-12-28, and one that was late
  left a connection on its slow way for good. Otherwise the first
  connection goes on, as good as before.
- **They say so in the handshake.** An end that was told to look for a
  path offers the ALPN name `niquincast/3+direct` before the plain one, so
  one that was not, or that is older, connects as ever.

What a stranger gains by it was looked at as in
[ADR 0008](0008-clients-the-host-does-not-trust.md):

- The socket of a direct path accepts one connection, from the address the
  client named over the first one, and ignores everybody else. A host that
  listens on a private network only does not begin to listen on the
  internet.
- A client can make a host send checks to an address of its choice: 20
  bytes, 20 times a second, for some seconds, after a handshake that cost
  it more than that. Addresses of private networks are refused, so that it
  cannot be one of the host's neighbours.
- The STUN server learns that somebody at this address asked. It is asked
  only with `--direct`.

## Consequences

- To the laptop, two streams of the test pattern in a row, on 2026-12-23:
  the first, to a port that network had never seen, found the path at its
  second attempt, and the other at its first. The checks took 7 and 10 ms
  there and back, where the first connection took 295 and 290.
- With `--direct`, connecting takes a moment longer: a question to the
  STUN server, one round trip of the first connection, and a handshake.
  Where no path opens it takes about five seconds.
- A path that stops working in the middle of a stream ends the stream, as
  a lost connection does. Going back to the first one is not done.
- Only IPv4, and only routers that give a socket the same public port for
  every destination. Where one does not, the stream stays where it was; a
  relay is still to come, in the roadmap.
- Which way a network takes with a session is its owner's decision and may
  change. Nothing here depends on it: the path is measured each time.
- Ruled out: sharing the listener's socket between QUIC and the checks,
  which would have needed the listener to be on every interface; and
  moving the first connection to the new path, which QUIC allows a client
  whose address changes, but not towards another address of the host.

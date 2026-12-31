# 0091. Ways that come back

- Status: accepted
- Date: 2026-12-31
- Refines: 0065 (the first connection is made again when it is lost, an attempt
  is given up sooner, and a client looks at once after a path that lasted), 0080
  (how long the first connection is measured) and 0043 (how many attempts there
  are)

## Context

A stream begins by a first connection, goes over to a direct path when one
opens, and goes back when that dies (ADR 0065). Three things were left:

- **The first connection was not made again.** A server that was started again,
  or a VPN that was away for some seconds, took it away while the stream went by
  the path. Nobody noticed. When the path died hours later, the stream ended.

## Decision

### The first connection is made again

- **The client connects to the same address once more**, as soon as QUIC says that
  the first connection is lost and the stream goes by a path. It tries again after
  one second, two, four and so on, up to five minutes. If it did not last a minute
  it counts as one more attempt that failed, so that a host that takes it and hangs
  up is not connected to a hundred times a second.
- **It is the first way again**: the beats go by it, it tells when the path is dead,
  the stream goes back to it, and searches are made over it.
- **It has a name of its own in the handshake**, `niquincast/6+again`. The host sees
  by it that this is no new client: nobody is evicted, no session begins, and it
  takes no place among those that wait once it has said where it belongs.
- **It says to which connection it belongs** by a key that both ends work out from
  the secrets of TLS of the connection that all began with. Nothing had to be sent
  for that beforehand, and nobody else can know it. The identity alone would not
  do: two windows of one machine prove the same one, and the first connection of
  the one would have been given to the other.
- **Paths go on being counted.** A path that was given up is known by its number, and
  the number was that of a stream on the first connection, which begins anew on
  another one. So the client says how many searches there were.
- **Either end may have been the only one to notice.** The new one takes the place
  of the old one at the host, whether that seemed to work or not.
- **What a stranger can have of it is nothing new.** The host asks for a proof of the
  address before it does anything, holds one of the four places of that address
  meanwhile, waits five seconds for what the client has to say, and hangs up on
  whoever is not the client of a connection that is there and that it still knows.
  What a client that is known can have is one first way at a time: the one before
  is closed and forgotten.
- **The mapping keeps its number.** A host from before does not know the name and
  refuses the handshake. Its client then goes on as it did, and tries less and less
  often.

## Consequences

- Only a client that was given an address does this. One whose first connection goes
  through a relay needs its server to introduce it anew, which the transport cannot
  ask for. The roadmap has it, together with a stream that began through a pipe.
- It takes QUIC five seconds of silence to say that the first connection is lost. If
  the path dies within these, or before the new one is there, the stream ends as
  before and the client connects again (ADR 0076).
- A host that no longer listens takes nobody back.

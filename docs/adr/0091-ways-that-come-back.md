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
- **Between two machines the first attempt never opened a path, and the second
  always did.** One of the networks sends the first session to an address the long
  way and learns from it. An attempt lasted a second. A stream on 2026-12-31 went
  over 2.1 seconds after it began, 2.7 after its client had connected, and up to then
  ran on a way of 270 ms.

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

### An attempt ends when nobody has answered for a moment

- **The first three attempts are given up after 200 ms of silence**, and the two
  after them after a second, as all were. Of what a second holds nothing was of use: a
  path that takes longer than 200 ms there and back saves little where the first
  connection takes 270, and towards a network that learns an attempt is lost however
  long it lasts.
- **A distant peer is not given up on.** The fourth attempt waits for it a second,
  and an attempt in which anybody has answered lasts that second too, for one answer
  that is late says little (ADR 0043). Where the two have nothing but a pipe, a path
  is all there is, so the first three wait for as long as a word took there and back
  through the pipe.
- **What overlaps is the session, not the attempt.** How long the network has to see a
  session before it has learned is not known: only that a second is enough. So a
  socket whose attempt is over goes on with its checks until a second after the
  first. The network sees as much of it as before, and a new session begins
  beside it every half second, where it was every 1.3. One of the first four begins
  after the network has learned, whenever within 1.4 seconds that was.
- **Two attempts at once** would save another round trip of the first connection, by
  naming the next addresses while the answers to the last are on their way. A host
  goes by the last addresses that it was told, and would have to serve two. It was
  left: with a host from before it would lose the answer it waits for.
- **It costs little more than it did.** Each side asks its STUN server six times in a
  search and not five. A search in which nobody answers sends the other side about 150
  packets, as before, within three to four seconds in place of five. As
  many as 120 may leave a host in one second, 48 bytes each with their headers,
  if a client that it knows hurries it, where it was 40.
- **The first connection is measured for less time** before the search, if it is a
  long one. A second is needed to tell two machines in one house from two that are
  15 ms apart, as a busy machine answers late (ADR 0080). None of
  those is so busy that every answer of several takes 100 ms. So 150 ms and one
  round trip are enough then: 420 ms where it takes 270.
- **Nothing of what is said has changed.** A host from before helps with four
  attempts and does not answer in the fifth.

## Measured

On 2026-12-31, on one machine with others at work on it, by a relay for each link.

**From the moment in which the client is connected until both ends go by the path**,
with a first connection of 270 ms there and back and a path that takes no time, five
times each:

| In front of | Before | Now |
|---|---|---|
| nobody: the first attempt opens the path | 1.28 to 1.36 s | 0.75 to 0.82 s |
| the client: a network that learns from one packet | 2.56 to 2.57 s | 1.22 to 1.23 s |
| the host: the same | 2.56 s | 1.22 to 1.23 s |

Between the two machines it was 2.7 s before. It was not tried there since.

## Consequences

- Only a client that was given an address does this. One whose first connection goes
  through a relay needs its server to introduce it anew, which the transport cannot
  ask for. The roadmap has it, together with a stream that began through a pipe.
- It takes QUIC five seconds of silence to say that the first connection is lost. If
  the path dies within these, or before the new one is there, the stream ends as
  before and the client connects again (ADR 0076).
- A host that no longer listens takes nobody back.

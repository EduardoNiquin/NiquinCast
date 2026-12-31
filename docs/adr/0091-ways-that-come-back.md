# 0091. Ways that come back

- Status: accepted
- Date: 2026-12-31
- Refines: 0065 (the first connection is made again when it is lost, an attempt
  is given up sooner, and a client looks at once after a path that lasted), 0080
  (how long the first connection is measured) and 0043 (how many attempts there
  are)

## Context

A stream begins by a first connection, goes over to a direct path when one
opens, and goes back when that dies (ADR 0065). Two things were left, and a third
was found in use:

- **The first connection was not made again.** A server that was started again,
  or a VPN that was away for some seconds, took it away while the stream went by
  the path. Nobody noticed. When the path died hours later, the stream ended.
- **Between two machines the first attempt never opened a path, and the second
  always did.** One of the networks sends the first session to an address the long
  way and learns from it. An attempt lasted a second. A stream on 2026-12-31 went
  over 2.1 seconds after it began, 2.7 after its client had connected, and up to then
  ran on a way of 270 ms.
- **A path was given up that was there again.** Twice on 2026-12-31 a stream left its
  path, showed one picture in the first second after that, and was
  back on a path of the same length 2.4 and 2.3 seconds after it had left.
  - The first time both ways had been silent for some two seconds: packets on
    the first connection were acknowledged up to two seconds late, by what its round
    trip came to afterwards. The path was given up about half a second after the first
    connection had come back. The word that it was given up came by the path itself.
  - The second time, at 19 Mbit/s, the path was silent for about 0.7 seconds. What the host had
    sent a quarter of a second before was acknowledged in the same moment in which
    the client gave the path up.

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

### A connection that nobody answers goes on trying

- **What kept the path silent was QUIC.** The network stands still, and what was sent
  is lost. QUIC sends on until its window is full, and then nothing but a probe, each
  after twice the time of the one before. When the network is back, the next one may be
  as far away as the network was gone. Meanwhile the peer is not even told that
  what it says arrives, since something else waits to leave. The first connection has
  carried beats alone, is not held up, and says at once that all is well. Five beats
  later the path was dead by the rule of ADR 0065.
- **One packet may leave every 50 ms although the window is full**, once nothing was
  acknowledged for 100 ms and a round trip. QUIC tries when it hears from its peer, and
  a client is never held up: its beats are little. So the host says something as soon as
  the first beat of its client is through. When that is acknowledged, QUIC knows what
  was lost and the window has room.
- **The rule that tells a dead path has not changed**, and a path that dies alone is
  given up as soon as before. A standstill of both ways is not taken for one any more,
  however long it is, up to the five seconds after which QUIC gives up both.
- **Both this and the next are done around the congestion controller**, in a file of its own, which does as the
  controller says while anybody answers. It is 24 kB a second at the most, into a
  network that may be full, and QUIC's own probes were nearly as many at the start.
- **Listening once more before a path is given up**, in case this machine had not looked
  at what it brought, was written and taken out again. A side that is held up says
  nothing by the path either, and the other gives it up.

### The first connection carries pictures from the first moment

A client's radio may be gone for a second or two, as when it signs on again. Then no way
carries anything, and the path may stay dead when the first connection is back. In a
third case that day the first connection carried none and one picture in the two seconds
after that, of a stream that needed 0.3 Mbit/s. It worked, and there were two reasons:

- **It had been put down to the least rate.** All its beats of a while were lost, which
  QUIC calls persistent congestion, and the controller began again at 128 kbit/s: a
  window of 8.7 kB at 270 ms. From there it grew by a twentieth in a round trip.
  What is lost while the network stands still says nothing of what it carries. So it
  now counts as loss like any other: 15% less for each round trip in which much is lost,
  and nothing less for a few beats. A path of 20 Mbit/s goes on at nearly that. If it
  was too much after all, the queue or the loss of the next round trips says so.
- **The host did not know what it carries**, and took that for no limit. It made a
  keyframe of 123 kB, the size for the path that died. Now a connection that a
  stream went back to says what its window lets through, before that keyframe is
  made. At the start of a stream nothing has changed: there the host begins with the most.

### After a path that lasted the client looks for another at once

- It waited a second, and measured the first connection for another. The first is for
  paths that die over and over, and one that lasted a minute has not. The second was
  done all the time that the path was in use, twenty times a second, so a first
  connection that QUIC takes for 100 ms or more is long.
- **Keeping the old path and going back to it** when it answers would save the search.
  It was left. When no way carries anything, nothing is given up, so there is nothing to
  go back to. What is given up is a path that was silent while the other way was
  not, and another one is there one round trip of the first
  connection and a little more later. To go back, each side would have to tell
  the other that it rests a path and does not give it up, in a new version of the mapping.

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

**What it costs when a network stands still.** A host that sends sixty pictures a
second by a path of 6 ms, with a first connection of 270, and makes them of the size that
the connection is said to carry, as a real one does. Four runs each: how long nothing
that can be shown came, and how many of the 420 pictures of the seven seconds from the
standstill on were shown.

| What stood still, and what came back | Before | Now |
|---|---|---|
| Both for 1.5 s, both back | 1.53 to 1.56 s in three, 2.47 in the one that gave the path up; 239 to 322 | 1.53 to 1.56 s, never given up; 309 to 325 |
| Both for 1.5 s, the path stays dead, a picture that hardly moves | 2.48 to 3.16 s; 213 to 257 | 1.88 to 1.96 s; 285 to 306 |
| The same at 19 Mbit/s | 1.98 to 3.23 s; 170 to 231 | 1.89 to 1.95 s; 260 to 300 |
| The path alone for 0.7 s, then back | 0.50 to 0.96 s, 1.9 s by the first way; 295 to 352 | 0.49 s, 0.03 to 0.04 s by the first way; 396 |

Pictures of 40 kB all the time, before the two remedies for the first connection were
there, at 19 Mbit/s and three runs each: after 0.7 seconds of both the path was given up each time
before, and nothing came for 1.25 seconds; now 0.72 to 0.73, and it was not given up. For
0.35 and 2.3 seconds nothing changed. In these a path counted as one that lasted after a
second, and in one run of six in which the path alone stood still the client found
none for five seconds. That did not happen again in the four runs above, and why it did is
not known: the words of a search wait behind pictures, and those were too large
for the first connection.

## Consequences

- Only a client that was given an address does this. One whose first connection goes
  through a relay needs its server to introduce it anew, which the transport cannot
  ask for. The roadmap has it, together with a stream that began through a pipe.
- It takes QUIC five seconds of silence to say that the first connection is lost. If
  the path dies within these, or before the new one is there, the stream ends as
  before and the client connects again (ADR 0076).
- A host that no longer listens takes nobody back.
- A search may begin a second after the one before it began, if the path that it found
  is lost at once. The host still helps with one a second at the most.
- A connection that sends far more than its network carries, so much that nothing at all
  arrives for a while, comes down by steps of 15% and no longer to the least at once.
- With all processors busy none of this was measured, nor between two real networks. The
  roadmap has both.

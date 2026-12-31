# 0065. A direct path that may fail

- Status: accepted; refined by 0070 (a connection that has a path and no first
  connection), 0072 (the first connection goes by a relay, and a path need not
  be faster than that), 0076 (the connection is made again once no way is left),
  0080 (the first search is as those after it) and 0091 (the first connection is
  made again, attempts are shorter and overlap, and a path that lasted is looked
  for again at once)
- Date: 2026-12-28
- Refines: 0004 (a connection of more than one way, and a sender that says
  it was interrupted), 0008 (a client may have a host look for a path
  again), 0043 (the first connection stays, a path is looked for again, and
  each side has two ends while it is), 0044 (one client proves the same
  identity on every connection of its stream), 0055 (by which way prompt
  messages go) and 0064 (whom the host knows is looked up for every path, and
  a client is hung up on by every way)

## Context

With `--direct`, host and client go over to a path between their public
addresses if it is the faster one (ADR 0043), and closed the connection they
began with. The path is a hole that two routers keep open for each other. A
router that restarts, a network that changes its mind about a session, or an
address that changes closes it, and the stream ended with it: a picture that
stood still for five seconds, and a window that closed.

The first connection still worked. It may take 270 ms there and back where
the path takes 7, so it is no place to be without need. What makes the
choice hard is that nobody says that a path died. It falls silent, and so
does a peer whose machine is busy, or a network at home that stops for
half a second.

And there are paths that never opened. With the client on a network that
sends the first session to an address and port the long way, and those after
it the short one, the path opened at the second attempt. With the host on
that same network, on 2026-12-29, it did not open in three searches of four
attempts each. The host kept its port and the client took a new one each
time. So a network in front of the client saw the same destination again, and
one in front of the host a new one: every attempt was a first session.

## Decision

**Each side has two ends while a path is looked for**

- One it keeps for the whole search, and one that is new in each attempt. The
  kept end of each goes with the new one of the other, both at once.
- A network that learns has to see a destination again, in a session that is
  new: the port of the other side has to stay, and that of its own side has
  to change. The new end of the client and the kept one of the host do that
  for a network in front of the client, as before. The kept end of the client
  and the new one of the host do it for one in front of the host.
- The path that is answered first, and faster than the first connection, is
  the one. QUIC takes over that socket, and the other is closed. The host
  waits for QUIC on both, and accepts on either nobody but the client, from
  the address that goes with it.
- A search that finds none takes as long as before. It sends twice as many
  checks, to two addresses that the client named, and asks the STUN server
  for each new end.
- With such a network in front of both sides none of it helps: the new end of
  each is then a new destination for the other's network.
- A network that behaves so was made up for the tests: behind it no path
  opened with the host's one port, and one does with two ends, whichever side
  it is in front of. Between the two machines, with the host on the real one,
  the path then opened too (below).

**The first connection stays open**

- A client and a host that both look for direct paths keep the connection
  they began with until the stream ends. It is one of the *ways* of the
  connection, and each direct path is another: a QUIC connection of its own.
  Messages go by the path while there is one. Without `--direct` on both
  sides nothing changes.
- It is alive when it is needed because it is used all the time: both sides
  send a *beat* over it every 50 ms. That is what finds out that the path is
  dead too, so it costs nothing more.

**The first connection tells when the path is dead**

- Every beat leaves by both ways at once. So what the first connection still
  brings says what the path should have brought. The path is dead when five
  beats in a row came by the first connection, and in that time no packet at
  all by the path.
- A clock alone would not do. A peer that pauses is silent on both ways, and
  so is a network that both ways go through: nothing is moved, because there
  is nothing better to move to. A path that loses much still brings
  something, and any packet of the peer counts. What others send does not:
  packets are counted once QUIC has proved whose they are, and none twice.
- It takes a quarter of a second, and longer by what the first connection
  takes longer one way.
- Either side may find out. It closes the path with a code of its own, which
  reaches the peer at once if the path died one way only, and says so in
  every beat from then on, which reaches it by the first connection if not.
  A path that was given up is never used again, so there is nothing to agree
  on but the number of the last one that was.

**Reliable messages have numbers**

- What QUIC has acknowledged is known to QUIC alone, and is gone with the
  connection. So reliable messages are numbered from the start, the same by
  whichever way they go, and are kept until a beat of the peer confirms
  them: up to 1,024 of them, or 256 KiB. By the other way they begin again
  with the oldest that is not confirmed, and the receiver leaves out what it
  has. None is lost, none is done twice, and they stay in order.
- A key that is held when the path dies stays down, and comes up when its
  user lets go. The host lets go of what is held after a silence of a second
  and a half, as before, and this one is shorter.
- Unreliable and prompt messages that were on their way are lost, as they may
  be at any time. Those that go by the other way are numbered by it.

**Everything about a path begins anew**

- The congestion controller, the losses that parity goes by, what is kept to
  be sent again and the queue of what waits to leave belong to a way. What
  they know of a path of 7 ms is wrong for one of 260. The controller of the
  first connection has seen nothing but beats, and begins as any does, with
  1 Mbit/s, and doubles.
- Prompt messages go ahead of the others by the way in use, and wait for
  nothing on either.
- The clock stays: it is that of the host, whichever way its answers take.
  The shortest of the last answers says how far it is, and a longer one says
  nothing worse.

**The session is told one thing**

- A sender says once that it was interrupted. The host then sends a keyframe
  without waiting for its client to find out that it lacks frames, and to say
  so by the long way: that is a whole trip there and back less without a
  picture. Nothing else above the transport knows that there is more than
  one way.

**A path is looked for again**

- The client asks for a search as it did for the first one, over the first
  connection, a second after a path died. After each search that finds none
  it waits twice as long, up to five minutes. A path that lasted a minute has
  it begin with a second again, and one that did not does not: a path that
  dies over and over costs a still picture each time.
- A search costs each side up to five questions to its STUN server, one for
  each end, and up to about two hundred packets of 20 bytes to the other,
  within five seconds. After the first ten minutes without a path that is one
  search every five minutes.
- It goes on where the first search found none too: what stood in the way may
  be gone later.
- The picture goes on by the first connection meanwhile. When a path is
  found the stream moves to it without losing anything: what is on its way by
  the longer one still counts when it arrives.

**Nobody else can take the stream over**

- Only the two ends can cause a move. All that does is said inside a QUIC
  connection between them: that a path is given up, and where to look for
  another.
- The host takes a path only if the client proves on it the identity that it
  proved on the first connection. Another client that knew where and when to
  come would be turned away, with an identity of its own as well. The client
  accepts nothing but the identity of its host, as always.
- A client that the host forgets stays by no way. The host looks up whom it
  knows for every search, and once more when a path is there, before it takes
  it. Its session evicts the client whichever way the messages go (ADR 0064),
  since it is one connection to it.
- What hangs up on a client closes all the ways of its connection at once,
  and ends the search. A path that is found at that moment is not taken.
- Somebody on the path can neither read nor change what is said, nor have the
  stream go anywhere but by one of its two ways. They can still spoil it. If
  they stop the packets of the path, the stream goes by the first connection,
  where it ended before; the picture stands still for that half second, and
  again each time they let another path open and stop it. If they let a few
  packets a second through, the path counts as one that loses much, and is
  kept. What they send themselves does not keep a path that brings nothing
  else.
- A client can have its host send checks to an address, as it could before,
  and now as long as it stays connected: 40 small packets a second at the
  most, to addresses that are not of a private network. The host begins no
  search within a second of the one before.

## Measured

On 2026-12-29, on one machine, with both programs' pipelines in one process
and a UDP relay for each way: the test pattern of 1080p60, encoded and
decoded on the card, 5 Mbit/s of the 20 it was allowed. The path took 7 ms
there and back, and was cut both ways, or one, five times in each run. The
times are from the last picture before the cut to the next one.

| First connection | What was cut | Picture stood still: least, median, most | Cuts |
|---|---|---|---|
| 260 ms | Both ways | 470, 511, 526 ms | 20 |
| 260 ms | To the client | 490, 513, 523 ms | 5 |
| 260 ms | To the host | 255, 396, 475 ms | 5 |
| 20 ms | Both ways | 275, 300, 350 ms | 10 |

- Of the half second with the longer way, 250 ms are the five beats, 127 is
  how much later the first connection brings them, and 130 is the way of the
  keyframe.
- 14 to 22 of the pictures of the source were never shown at a cut of both
  ways. The client counted 29 to 33 frames lost in five cuts, six a cut; the
  rest were never sent, because the path had no more room. With the way to
  the host cut alone, 0 to 19 were not shown and 10 lost in five cuts.
- From the second second on, 57 to 61 pictures a second were shown over the
  first connection.
- When the path was mended the stream was back on it after 0.4 to 1.1
  seconds, and after 5 and 13 at the fourth and fifth cut, for the waits
  that double. The longest time between two pictures while it moved was 27
  to 47 ms, and up to 2 pictures of the source were not shown.
- Without a cut the path was not given up once in four minutes, a minute
  each: with nothing lost, one packet in 50 and one in 10 of the path lost,
  and a first connection of 260 ms, and with one in 10 and one of 20 ms.
- The first connection carried 1.1 to 1.3 kB a second to the client while it
  was not used.

Between two machines, on the same day, with the host on the network that takes
a first session the long way:

- The path opened in three runs of three, each time at the second attempt and
  from the end that the client keeps. With one end on each side it had not
  opened once. That the first attempt failed each time is what such a network
  would do.
- It took 5, 6 and 13 ms there and back, where the first connection took 280
  to 299. The whole latency went from 160 to 185 ms down to 21 to 36.
- A path that dies was not tried there.

## Consequences

- A connection that may move costs 20 packets a second each way over each
  way it has, and what acknowledges them, whether anything is sent or not.
- Every mistake costs something. A path that is taken for dead and is not
  leaves the stream on the long way for a second and a search. One whose
  death is noticed late leaves the picture standing for that long.
- A pause of the network of more than about a third of a second is often
  such a mistake. QUIC has filled the path with what nobody acknowledged by
  then, and sends nothing over it but a probe now and then, each after twice
  as long: after a second of silence it may stay silent for longer than that
  again. The first connection, which was all but idle, goes on at once.
  Waiting for the path would have the picture stand still for longer than
  leaving it does. This was tried: the path was given as long again as both
  had been silent, and after that second a test saw a first probe come
  through and the path say nothing more for another quarter of a second.
- A host that hangs up while a way has no room for more cannot say so: QUIC
  keeps the packet that closes a connection back while its window is full and
  something waits to leave. The host is done with the client at once all the
  same, and the client finds out by the silence, after five seconds. That is
  so for a connection of one way too.
- The first connection is not made again when it is lost while the path
  works. The stream goes on by the path, and ends with it. The roadmap has
  it.
- Host and client that go through the same thing that broke lose both ways,
  and the stream ends as before.
- The QUIC mapping has a new number, 6, and programs of another one cannot
  connect. The messages of the protocol are the same.
- Ruled out:
  - **Moving the QUIC connection itself.** QUIC lets a client change its
    address, not its host's, and only one path is alive at a time.
  - **Beats by the clock alone**, dead after so long without one. Set short
    it takes every pause of a machine for a dead path; set long the picture
    stands still for that long.
  - **A second connection made when it is needed.** It takes two trips
    there and back of the long way before it says anything, and a network that
    has just changed may not let it through.
  - **Sending everything by both ways** for as long as there are two. It
    loses nothing when one dies, and has the long way carry a stream of 20
    Mbit/s for the whole time.
  - **Beginning on the first connection at once and looking for the path
    meanwhile**, which would save the seconds that `--direct` takes to
    connect where no path opens. It can be done now, and is left for when
    `--direct` is not asked for any more.

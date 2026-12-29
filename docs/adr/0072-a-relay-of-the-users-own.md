# 0072. A relay of the user's own

- Status: accepted
- Date: 2026-12-29
- Refines: 0008 (what a stranger can have of a server that passes streams on),
  0043 and 0065 (a connection that begins by a relay, and how much longer a
  direct path may take), 0019 and 0037 (a rate that is known from the start),
  and 0070 (the stream may go through the server, and where no path opens there
  is one all the same)

## Context

Two paired machines find each other through `cast-signal` and open a direct path
between their routers (ADR 0070). Where none opens there was no connection. That
is so where both routers give every destination another port, with many mobile
networks, and with a network that lets nothing out but the web. And where one
opened that then died, the stream ended with it, since there was no first
connection to go back to.

Both end when somebody that both can reach passes the stream on. The user has
such a machine already: the one `cast-signal` runs on. It is a small one, rented
by the month, and what leaves it is often counted.

## Decision

### The server passes on QUIC as it is

- **`cast-signal` passes datagrams on between a host and a client**, and cannot
  read them. They are those of the QUIC connection between the two, with the
  identities pinned on both sides as on any other. What was built for a direct
  path is used as it is: to QUIC the relay is a socket.
- TLS from each side to the server, with the stream opened and closed again there,
  would have been simpler to write and would have shown the server the screen.
- **It is off unless the user asks for it**, with `--relay <MBIT>`, and is for
  hosts that are named with `--host` alone. A server that passed on whatever
  strangers bring would be used up by them within the month.

### A connection begins there

- **The relay is way 0 of ADR 0065.** If the server passes streams on, it says so
  in the place of the answer that opens a pipe. The two connect through it, the
  stream begins, and the client looks for a direct path at once, over that
  connection. When one opens the stream goes over to it, when it dies the
  stream goes back, and the client looks again. Nothing of that is new.
- So a stream begins after two or three round trips, and not after up to four
  attempts of a second each.
- **A direct path is taken if it takes up to 20 ms longer than the relay.** By
  ADR 0043 it had to be the faster one. But a stream by the relay is paid for,
  twice as much of it crosses the internet, and one more machine has to work.
  20 ms is about a frame.
- If the server has no place left, or the traffic of the month is used up, the
  two are given a pipe as before.

### Only for two that were introduced

- When the host has answered a client, the server gives each of the two a **pass**,
  over the TLS connection on which it has proved who it is. In it are both
  fingerprints, which side it is for, a number that grows and a key, sealed with
  a key that the server alone has.
- **The server remembers no pass**: it finds in it all that it needs. The key it is
  sealed with is worked out from the identity of the server, so one that was
  started anew takes the passes it gave before.
- Whoever comes with a pass signs with the key in it. One that was only seen on
  its way is of no use.
- **A machine is passed on to the one it was introduced to, and to nothing
  else.** No address is ever named by anybody. Another introduction of the same
  two takes the place of the one before it, whose passes are worth nothing from
  then on.
- An old pass is taken for the first minute after the server's start, by whoever
  was there before it. Later there is nothing to come back to: without a new
  introduction, and so without the host, nobody gets in.

### By UDP, and by TCP where nothing else gets out

- **UDP on the port of the same number**, 443 unless the user says otherwise. Each
  side knocks there first. If nothing answers within a second and a half it
  comes by TCP and TLS, as it came to be introduced. Each side does so by itself:
  one may come by UDP and the other by TCP.
- Both were built, since the second is short with the first there, and the
  network that lets out nothing but the web is where nothing else helps at all.
- **What comes by TCP is late rather than lost.** A packet that is lost holds up
  those behind it for a round trip, and a stream goes on coming meanwhile. QUIC
  between the two sees a round trip that grows and nothing else, and frames that
  are old by the time they arrive are worth nothing. So little is let wait:
  - each end has the system hold no more than the rate carries in 200 ms;
  - what waits for that at the server for 100 ms is left out, the oldest first,
    which QUIC hears as a loss and the host as a frame to make up for;
  - a side that sends does not hand on more than that takes, so the host finds its
    connection congested and skips a frame before it is encoded.
- **Whatever worked at first is kept.** One that came by UDP does not change to TCP
  in the middle: networks that do that to a stream are rare, and whether UDP is
  gone or the server is takes seconds to tell.

### At a rate that the server names

- The pass says how many bits a second the server passes on. Each side has it
  as the ceiling of its congestion controller, which then has no need to try for
  more, and hands on no more than that. The encoder follows, as on any link.
- The server holds each machine to the same rate, with room for half a second, and
  loses what is beyond. Only a program that is not ours finds out.
- **The window allows for the 25 ms that an acknowledgement may wait.** With a rate
  that cannot grow and a server two milliseconds away the window held less than
  one frame, and the host skipped a picture in five for a queue that was not
  there. That was found by measuring.

### What it costs is counted

| What | Limit |
|---|---|
| Rate of each machine | `--relay`, in Mbit/s |
| Streams at once | `--relay-streams`, 4 unless it is said |
| What leaves the server in a month | `--relay-month`, in GB, none unless it is said |

- What is counted is what leaves the server, with the headers of IP and UDP. As
  much comes in, which most of those who rent machines out do not count. TCP, TLS
  and what is sent again are not in it.
- The count is kept in a file, by the month of the calendar at Greenwich, written
  once a minute and when the server ends. A server that is killed forgets a
  minute. A file that says something else keeps the server from starting: to begin
  from nothing without a word could cost money.
- When the month is used up the streams that go by the relay end, and those on a
  direct path go on.
- Every ten minutes in which something was passed on the log says how many streams
  there are, and how many megabytes it was in that time and in the month. It names
  nobody.

### It holds up against strangers

- **Nothing answers whoever has no pass.** The port is silent to a scan by UDP.
- **An address is believed once it has shown that it receives.** The answer to the
  first knock is a cookie that is worked out from the address and the minute, and
  nothing is kept for it. Until it comes back from there nothing else is sent to
  that address, and nobody is moved to it. The answer has 41 or 57 bytes for a
  knock of 190. So a pass that somebody records and sends from a false address
  brings a third of what it costs.
- **Whoever is passed on has a place, and places are few.** They are given back when
  either leaves, or has said nothing for 15 seconds, or has not come in that
  time.
- The relay has a thread of its own, so that a flood of handshakes, which keep the
  other threads busy, does not hold a stream up. A core that is wholly taken does.
- An address that is on the way between a machine and the server can keep the two
  apart, as anywhere. It cannot send for them: a datagram that QUIC did not make is
  thrown away by the other machine.

### What happens in the middle

- **The server is started again.** Each side notices the silence after half a second
  and knocks again, and the server takes both in by their passes. The stream goes
  on by itself. It gives up when the server is away for longer than the five
  seconds that QUIC waits.
- **The address of a machine changes.** It knocks from the new one, and is passed on
  there.
- **A client is forgotten while it is relayed.** The host ends its connection as on
  any way, and does not answer it when it asks again.

### The user is told

- In the log of both programs when a connection goes through the server.
- In the title of the window and in the report over the picture, which end in
  *through the server*, in the language of the user, for as long as it does.
- At the desk of a host (ADR 0069), as `is_relayed`, for the interface to show.

### Where it lives

- `cast-core` has the allowance of bytes that both ends count by.
- `cast-rendezvous` has the relay: the side of a machine, by UDP and by TCP, and
  that of the server. It hands over two queues of datagrams and a rate.
- `cast-transport` has QUIC over such queues, whoever is behind them, and the route
  that a connection takes. `cast-session` joins the two. No program but
  `cast-signal` has an option more.
- What the server and the two say to each other has version 2. A server of version
  1 and programs of version 2 do not understand each other, and the user starts
  the new ones on all three. Protocol 17 and version 6 of the QUIC mapping are as
  they were.

## Measured

On 2026-12-29, on one desktop computer, with the programs as they are released,
the server among them, and no direct path.

**What the relay adds**, for datagrams of 1,200 bytes in 60 bursts a second,
20 Mbit/s, on the loopback interface, twice each:

| By | One way, median | 99 of 100 | The server's processor | Its memory |
|---|---|---|---|---|
| UDP | 0.16 and 0.17 ms | 0.50 ms | 0.8 and 0.9 % of a core | 10 MB |
| TCP and TLS | 0.15 ms | 0.43 and 0.50 ms | 1.3 and 1.2 % | 10 MB |

None was lost. A stream in H.265 of 3840 by 2160 at 60 frames, 20 Mbit/s, took
1.3 % of a core of the server, with 10 MB. A stream of 1280 by 720 took 3.1 ms from
capture to presentation by the relay, and 3.0 without it.

**A link of 5 Mbit/s** in front of the client, with 40 ms there and back and 128 KB
of queue, the test pattern of 3840 by 2160 at 60 frames, the median second of each
run of 24 to 30:

| By | Loss | Frames a second | Mbit/s | Latency, median and worst second |
|---|---|---|---|---|
| No relay | 1 % | 58 | 3.2 | 65, 85 ms |
| The relay, UDP | 1 % | 60 | 3.3 | 57, 74 ms |
| The relay, TCP | 1 % | 28 | 1.5 | 112, 436 ms |
| The relay, UDP | none | 60 | 4.2 | 62, 72 ms |
| The relay, TCP | none | 47 | 3.3 | 74, 87 ms |

By UDP the relay is no worse than the link. By TCP it is a stream that can be
watched, and with loss it is a poor one: TCP itself makes less of such a link than
the link carries, and stands still for each packet it lost. These are one run
each.

**When a direct path dies** the picture stands still for 247 to 298 ms, 286 in the
median of 12 cuts, as in ADR 0065. **When the server is started again**, and is away
for half a second of it, for 580 to 1,060 ms, in five.

**A relay that is not used**, because the stream goes directly, carries the beats of
ADR 0065: 17 MB leave the server in an hour.

## Threat model

Beside what ADR 0070 says of the server, one that is taken over and passes a
stream on

- learns how much is sent, when, and so roughly what kind of thing the picture
  shows: that it moves, that somebody types. It learns nothing of what is in it;
- can delay it, or lose some or all of it;
- cannot add to it, change it, or be one of the two.

Whoever is **paired with a named host** can use up the traffic of the month, by
watching. To end that they are forgotten at the host.

**A stranger who takes the port of a machine behind the same router**, once the
router has given it to them, is passed on for 15 seconds at the most, to a machine
that throws away what it hears.

## Consequences

- Two paired machines connect wherever both reach the server by its TCP port, and at
  once.
- The user of a server opens a UDP port beside the TCP one. Without it all streams go
  by TCP. A web server that offers HTTP/3 has UDP 443 already, and then the two do
  not go together on one address.
- A stream by the relay is as good as the way to the server and back, and costs
  about 4.5 GB out of it in an hour at 10 Mbit/s.
- When the connection by the relay is lost while the stream goes directly, there is
  nothing to go back to: the server was away for longer than five seconds. It is
  not made again, as in ADR 0065.

Left out:

- **A change from UDP to TCP in the middle of a stream**, and back.
- **BBR for the connections by TCP**, which would lose less to loss. It is for the
  user of the server to choose for the whole machine, and it was not measured.
- **Sharing the rate of the server** between the streams it passes on. Each has the
  rate that was named, and the user multiplies.
- **QUIC as the way to the server**, for both at once. Its handshake would have proved
  the address and the identity, and it would have been QUIC in QUIC, with 40 bytes
  and a second encryption for every datagram, where a pass does with none.

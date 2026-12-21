# 0028. Socket buffers for a keyframe

- Status: accepted
- Date: 2026-12-21

## Context

The QUIC transport made its UDP sockets with the buffers the system gives
by default. What arrives while a socket's receive buffer is full is
dropped by the system before QUIC sees it. QUIC takes the drop for a loss
on the path and sends the packet again a round trip later, the frame it
belongs to waits for it, and the congestion controller counts the loss
([ADR 0019](0019-congestion-control-for-video.md)): a burst of such drops
can pass for a full queue. The second audit left this open until the drops
could be counted ([audit 0002](../audits/0002-after-the-first-stream.md)).

A keyframe is the burst. The host hands it to QUIC at once, QUIC sends it
as fast as its window and its pacer let it, and the client receives it as
fast as the slowest link on the way carries it: over a local network of
1 Gbit/s a keyframe of 300 kB arrives in 2.4 ms. Whoever reads the socket then has
to keep up, or the socket has to hold what it has not read.

What the systems give a socket, and do with a request for more:

| | Receive buffer by default | Most a program gets | A request above it |
|---|---|---|---|
| Linux | `net.core.rmem_default`: 208 KiB | `net.core.rmem_max`: 4 MiB since Linux 6.18, 208 KiB before | Granted up to the limit, without an error |
| Windows | 64 KiB on Windows 8 and later, 8 KiB on 7 | No limit is documented | Granted |

- Linux grants twice what is asked, and reports that, the other half for
  its bookkeeping; the default is reported as it is. It charges a datagram
  of 1452 bytes 2315: its default holds 92 of QUIC's largest, 134 kB of
  them, measured here as in [ADR 0023](0023-a-link-made-worse-on-purpose.md).
  The same holds for the send buffer, with `wmem_default` and `wmem_max`.
  This machine runs Linux 7.3: `rmem_max` and `wmem_max` are 4 MiB. The
  limits rose to 4 MiB in net-next in August 2025 (commit a6d4f25888b8,
  "net: set net.core.rmem_max and net.core.wmem_max to 4 MB").
- Microsoft documents the default as "implementation dependent". 64 KiB is
  what the OpenVPN project found (its ticket 640, 2015); nothing was
  measured here. Microsoft's own QUIC, MsQuic, asks for 2 GiB on Windows.
- Windows counts what UDP could not deliver for the whole machine only,
  as the "Receive Errors" of `netstat -s -p udp`. Linux counts it for each
  socket, in the column `drops` of `/proc/net/udp` and `/proc/net/udp6`.

How large a keyframe gets was measured on the card of this machine, an RTX
3060 Ti, as the host encodes: one frame of buffer at 60 frames a second, a
quantizer no finer than 22. The first frame of each stream:

| Picture | 1080p, 20 Mbit/s | 1080p, 200 Mbit/s | 4K, 200 Mbit/s |
|---|---|---|---|
| A desktop: lines and text on a flat colour, HEVC | 48 kB | 120 kB | 161 kB |
| Noise, all new: the most a picture costs, HEVC | 160 kB | 470 kB | 739 kB |
| The same, H.264 | 158 kB | 366 kB | 761 kB |

A keyframe of a picture that is all new takes four times what the rate
allows a frame at 20 Mbit/s, and more at lower rates. At high rates it is
the picture, not the rate, that sets its size: the desktop's keyframe at
200 Mbit/s is 120 kB, under a third of what the rate allows a frame.

## Decision

**Every socket of the transport asks for a receive buffer that holds a
keyframe, and a send buffer that holds a burst of the pacer**, on both
ends:

- Receive: 768 KiB, the largest keyframe measured (761 kB, 4K at 200
  Mbit/s), times two for what a system charges a datagram beyond what it
  carries (1.6 on Linux): 1.5 MiB. On Linux it holds 1365 of QUIC's
  largest datagrams, 1.98 MB.
- Send: 256 packets of 1452 bytes, the largest burst QUIC's pacer lets out
  at once (`MAX_BURST_SIZE` of `quinn-proto`), times the same two: 726 KiB.
  A send buffer that is full makes QUIC wait, it loses nothing; but a
  burst that waits is no longer one.

Each end asks for both. A host receives little and a client sends little,
and a system charges a socket for what it holds, not for what it may hold.

The congestion window is no bound to size by. The controller allows in
flight twice what its rate carries in the shortest round trip, which at
200 Mbit/s over 260 ms is 13 MB. But the host sends one frame at a time and
holds the next one while the connection is congested
([ADR 0006](0006-real-time-flow.md)), so what arrives faster than it is read
is one frame, and the largest frame is a keyframe.

**What was asked for and what was granted are said once, at start-up**, at
`info` with the system's default beside it, or at `warn` when the system
granted less, with how to raise the limit. On Windows, the default in that
line is the number nobody here could measure.

**The transport makes the socket and hands it to QUIC.** `quinn` takes a
`std::net::UdpSocket` as it is given (`Endpoint::new`), so the transport
binds one, sizes its buffers and makes the endpoint around it. Sizing goes
through `socket2`, which `quinn` and `quinn-udp` already use: a direct
dependency of the same version, for two calls that work alike on every
system. `quinn-udp` offers the same calls through its socket state, but
making one sets up the socket a second time.

**The count of drops is a measurement for the record, and a line of the
log.** On Linux the transport reads the count of its socket from
`/proc/net/udp`, by the socket's inode, and says it when the endpoint
closes: for a client, when its connection ends. Elsewhere the same function
says there is no count. The module that reads it is the only one that names
a system, under `backend/` and behind `cfg`, with the same functions on
every system.

**Ruled out**

- **The count in the report of every second.** The report is the
  session's, and the transport would have to hand it up through the
  receiving contract, for a number that the client that matters, on
  Windows, cannot give for its socket. Left for later in the roadmap.
- **The machine's count on Windows** (`GetUdpStatistics`): it counts every
  program's drops, through a binding that no build here can compile.
  `netstat` shows the machine's count without it.
- **`SO_RCVBUFFORCE`**, which lets Linux exceed its limit: it needs
  `CAP_NET_ADMIN`, which a program a user runs does not have.
- **2 GiB, as MsQuic asks for:** on Linux it would always be cut down to
  the limit, and the warning would say nothing about whether a keyframe
  fits.
- **The overflow count of each receive (`SO_RXQ_OVFL`)**: it comes with
  each datagram that is read, which QUIC reads, not the transport.

## Consequences

- A keyframe of up to 768 KiB arrives whole while the client does
  something else, on a system that grants the request: Windows, and Linux
  since 6.18. A 4K stream above 200 Mbit/s of a picture that is all new
  can still overflow it.
- On Linux before 6.18 the request is cut to 208 KiB, twice the default:
  a 1080p keyframe at 20 Mbit/s fits, one at 200 Mbit/s does not. The
  program warns, and the README says how to raise the limit.
- The test of a socket that holds a keyframe passes without looking on a
  system that grants less: there is nothing it could change there.
- Linux may hand a socket that asked for it, as QUIC's do, several
  datagrams that arrived together as one, and counts the drop of them as
  one: the count is a floor. In the measurements below it was equal to
  the packets QUIC lost.
- Nothing measured how Windows charges a datagram, nor what its socket
  drops: the laptop has to (below).

## Measurements

**On this machine, over the loopback interface.** A host and a client of
the transport, in one process, through the relay of the tests (ADR 0023):
1 Gbit/s, 20 ms each way, a queue of 16 MB that drops nothing, no loss. The
host sends 60 frames a second for ten seconds, unreliable, skipping a frame
while the connection is congested: a keyframe at the start of every second
and frames of 8 kB between. The client's QUIC is kept from reading its
socket for 16 ms around the moment each keyframe arrives, by a task that
blocks the one thread of its runtime: one quantum of the scheduler of
Windows, for a reader that is busy elsewhere. Release build, two runs each.
The client's socket counted the drops, and QUIC on the host the packets it
lost; the two were equal in every run.

| Keyframe | 52 KiB, as Windows by default | 208 KiB, as Linux by default | 1.5 MiB, as asked now |
|---|---|---|---|
| 160 kB (1080p, all new, 20 Mbit/s) | 5 and 20 dropped (43 in a third run) | 0 | 0 |
| 470 kB (1080p, all new, 200 Mbit/s) | 30 and 163 | 29 and 22 | 0 |
| 761 kB (4K, all new, 200 Mbit/s) | 539 and 260 | 257 and 311 | 0 |
| Median age of a keyframe, 761 kB | 80 and 110 ms | 72 ms | 55 ms |

- 52 KiB stands for the 64 KiB of Windows: on Linux it holds 46 datagrams
  of QUIC's largest, as 64 KiB holds where a datagram is charged what it
  carries.
- Without the 16 ms nothing was dropped with keyframes of 160 kB, with
  any of the three buffers, nor with the whole process on one processor:
  on this machine the reader keeps up. What makes
  a reader late is the machine it runs on, which is why the drops have to
  be counted on the laptop.
- Each drop costs its keyframe a round trip: 40 ms here. The controller was
  told of 4 to 18 losses in each run with the smaller buffers, and of none
  with the new one.

**On the Windows client, still to do.** On the laptop, with the client of
`main` before this change and then the client of this change, the same
way each time:

1. On the Fedora host, stream the screen with a busy picture on it, a photo
   across the whole screen: `cast-host --listen 0.0.0.0:47800 --bitrate 50`.
   The test pattern is a smooth gradient: a keyframe of one like it, the
   stripes of the encoder's tests, was 15 to 21 kB at 1080p, too small to
   overflow anything.
2. On the laptop, in a terminal: `netstat -s -p udp`, and note "Receive
   Errors" (`-p udpv6` if the host's address is IPv6). Close what else uses
   the network: the count is the machine's.
3. Run `cast-client <host>:47800 --fingerprint <fingerprint>` for a minute
   while the laptop is busy, moving a window over the stream, and close it.
4. `netstat -s -p udp` again: the difference in "Receive Errors" is what
   the client's socket dropped, give or take other programs.
5. With the new client, its first lines say what Windows gives a socket by
   default (`receive_default`) and what it granted (`receive`). On the
   host, the log file has `lost_packets` once a second at `debug`, and when
   the connection ends.

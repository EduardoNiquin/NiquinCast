# 0037. A connection that keeps to its path

- Status: accepted; refined by 0041 (what the rate falls to when the start
  ends, and the test of a queue that drained), 0052 (what the newest round
  trip says once a queue has drained, and when a path was busy), 0055 (how
  much QUIC holds of what is to leave), 0072 (the window where the rate has
  a ceiling) and 0086 (how far a queue brings the rate down, and what may be
  in flight)
- Date: 2026-12-22
- Refines: 0019 (how far the rate comes down on a queue, the start
  included), 0024 (acknowledgements that a pause held up), 0027 (what a
  connection carries, and what is congested), 0030 (the size a message is
  cut for), 0036 (the start of a stream over a link narrower than
  `--bitrate`)

## Context

Over a link of 2.5 Mbit/s and 260 ms that loses one packet in 50, a 1080p
test pattern with `--bitrate 20` lost 17 to 24 frames in its first three
seconds, and its host sent nothing for a second
([ADR 0036](0036-nvenc-by-its-own-interface.md)). Every ten seconds or so
after that, on `main` as well, what the connection said it carries climbed
from 1.0 to 3.5 Mbit/s, above the link, and the stream then showed 0 to
45 frames a second for one to three seconds. A run at 720p over 20 Mbit/s
and 260 ms in bursts lost 43 frames to datagrams that QUIC refused as too
large. The trace of the controller (`cast_transport=trace`) and the host's
log said what each was.

**The start.** The controller doubles its rate in each round trip in which
the window held the sender back or the sender used half of the rate. It
doubled to 4 Mbit/s because the host used half, and in the next round trip
packets queued, with room left in the window. Its start then ended by
coming down by 15%, to 3.4 Mbit/s: it falls to what came through only when
the window was full. What came through in that round trip was 312,786
bytes a second, the link's 312,500. The connection said it carries
3.0 Mbit/s of messages (3.4 less parity), the host asked its encoder for
2.1, and the link's queue overflowed. `main` escaped by timing: its
encoder opened 110 ms later, and the round trip in which packets first
queued was one in which the window was full.

**The climb.** After the start the rate grows by 5% a round trip in which
the sender uses half of it ([ADR 0027](0027-rate-control.md)). Round
after round the host's packets came through at 220 to 240 kB a second, 1.8
to 1.9 Mbit/s, while the rate grew from 168 to 517 kB a second, 4.1 Mbit/s:
twice what was used, and nothing the path was ever seen to carry. The host
stepped up into it, from 1.2 to 1.8 Mbit/s, which with its parity and what
the test pattern spends beyond what it is asked for is 3.1 Mbit/s on the
wire. Packets queued, and the rate came down by 15% a round trip from
4.1 Mbit/s, in round trips that grew with the queue, from 265 to 593 ms:
about 1.5 s before the host came down below it, while the queue filled.

**The silent second.** While a queue is on the path the host holds frames
back ([ADR 0006](0006-real-time-flow.md)). The transport judged it by the
smoothed round trip: 608 ms where 375 is a queue (a quarter more than the
shortest, 261 ms, and 50 ms). A smoothed round trip moves only as packets
are acknowledged, and a host that holds its frames back sends none; the
answers to the client's requests for what the overflow lost kept something
in flight, counted for a smoothed round trip and 25 ms, 633 ms, after it
left. For 2.2 s the host was told the connection was congested while a
round trip of the controller saw 91 bytes a second come through, and a frame went only when two seconds without one let it
([ADR 0006](0006-real-time-flow.md)).

**The datagrams too large.** QUIC looks for larger packets than its least,
1,200 bytes of UDP payload, and found 1,452 on the loopback interface. It
takes them back when more than three bursts of losses held only packets
larger than 1,200 with none as large acknowledged after them, and looks
again a minute later. The fragments of a message are all of one size and
messages are of many sizes, so a loss of the largest packets is such a
burst more often than not, and a queue that overflows makes several. Every
datagram cut for 1,452 that had not left then failed with `TooLarge`, and so
did every answer to a request for one, since a sender keeps what it sent
to send it again ([ADR 0030](0030-video-on-datagrams.md)). It was not one
run's: every run of the NVENC branch over 2.5 Mbit/s and 260 ms logged it
86 to 115 times in the two seconds of its start, and so did one of `main`'s
at one packet in 500, 82 times. Each time a frame whose fragments were
asked for was given up, its answers refused, while the host's log said
they were sent: it counted what it found to send, not what left.

## Decision

**A queue brings the rate down to what came through it.** A packet that
met a queue found the path busy when it came and kept it busy until it
left, so since the acknowledgements before it the path did nothing but
carry it and those queued ahead of it. The controller adds up, over a round
trip, the bytes of each batch of acknowledgements whose newest packet met a
queue, its round trip more than 30 ms above the shortest, and the time
since the batch before. A path that stood idle while the sender held back
adds nothing: the packet after it met no queue. In a round trip with a
queue, too many losses or a mark, the rate comes down by 15%, or to that
rate if it is lower; from the start as after it, full window or not. Fewer
than four packets' worth, as the last packets of a keyframe, say nothing,
and nor does a batch that came more than a round trip of the path after
the one before: a machine that paused held it up
([ADR 0024](0024-a-link-on-time-and-a-machine-that-pauses.md)). The start's
own fall to what came through while the window was full stays.

**Congestion is judged by the newest round trip.** Whether a message sent
now would wait behind others goes by the round trip of the packet sent
last of those acknowledged, which the controller keeps, and no longer by
the smoothed one: for the queue on the path, and for how long a message
counts as in flight. A queue that drained shows in the acknowledgement of
the first packet after it.

**Datagrams of QUIC's least size.** The transport turns off QUIC's search
for larger packets, and cuts every message for 1,200 bytes of UDP payload,
which QUIC requires of every path, so what it keeps to send again fits
too. The QUIC mapping does not change: a receiver takes fragments of any
size its rules allow. The log of an answer says how many datagrams were
found and how many were queued to leave, and a datagram QUIC refuses is a
warning.

**`cast-link` changes its rate while it runs.** `--rate-at SECONDS=MBIT`,
given once or more, sets the rate of the link from that time on, through a
`Dial` of the relay, so that a link that narrows and widens under a stream
can be measured outside the tests.

**What stays.** The rate still grows while the sender uses half of it, and
the host still asks for four fifths of it and steps up by two steps at the
most: that is how a stream finds out that a link got wider. A step that is
too much now costs a round trip or two of queue instead of seconds.

**Alternatives ruled out**

- Growing only while the sender uses two thirds of the rate, so that the
  rate stays within half as much again as what came through. The host asks
  for four fifths of what the connection carries in steps a fifth apart, so
  it could step up by one step at the most, and only while its encoder
  spends all it is asked for; a link that widens from 2.5 to 20 Mbit/s
  would take a dozen steps of a second or more. Not measured.
- Coming down to what came through between the first and the last
  acknowledgement of packets that met a queue in a round trip. It was the
  first version: the time between them takes in a path that stood idle
  while the host held its frames back, and in one run of three the rate
  fell to 0.2 Mbit/s in the third second and took eight seconds to come
  back (1,473 frames shown).
- Ending the start on packets that met a queue instead of on the smoothed
  round trip. A keyframe through the window of the start queues for some
  30 ms at a link of 20 Mbit/s, and the start would end at a fraction of
  the link; at 5% a round trip from there, a link of 260 ms takes ten
  seconds or more to be found. Not tried.
- A smoothed round trip that follows faster: it still moves only when
  packets are acknowledged, and a host that holds its frames back sends
  none.
- Cutting again what waits to leave when QUIC takes its larger packets
  back. What a sender keeps to send again was cut for them too, and the
  answers to a lost fragment would still fail; a fragment cannot be cut
  without a new mapping.
- Telling QUIC that every path carries 1,452 bytes: one that does not
  would lose every fragment of that size.

## Consequences

- Over a link narrower than the stream, a step up that is too much costs a
  round trip or two of queue, and a link that narrows under a stream is
  followed within a round trip or two; see the measurements.
- A connection carries a fifth more packets for the same bytes: 22.6%
  more packets for 0.4% more bytes at 720p on a clean link, 20.4% more
  for 0.3% at 1080p losing one in 50, and as many more acknowledgements.
  A path that carried larger packets is no longer used to the full.
- Losses in bursts cost more repairs with more, smaller datagrams: at
  720p over 20 Mbit/s and 260 ms in bursts of five, 57 to 61 answers a run
  where 49 to 55, and a median from capture to presentation of 241 to
  254 ms where 224 to 234; at 100 ms, 90 to 95 where 88 to 92. Parity is
  sized for losses that fall apart
  ([ADR 0030](0030-video-on-datagrams.md)); sizing it for bursts is in the
  roadmap.
- A machine that froze the process of a test now and then, as the
  Windows runner does, made a link of 2 Mbit/s look like 0.6 in one run of
  18 (without the new fall: none of 18). The test of what a connection
  carries is measured again when the machine paused it, as the tests of
  ADR 0024 are.
- A path whose packets meet 30 ms more of delay for other reasons than a
  queue, a link whose delay varies by more, makes the rate fall further on
  each queue than it did. ADR 0019 already takes such a path for a queue.
- A machine that holds the sender up for longer than 30 ms still slows its
  stream down, by 15% a round trip as before; the new fall does not count
  what it held up for longer than a round trip.
- The host still holds frames back for a round trip after a queue drained
  when nothing is acknowledged meanwhile: the newest round trip is that of
  the last packet acknowledged.
- A step up that is too much still costs about a second: the host steps
  by two steps at the most into what the connection says it carries,
  which the encoder's overspending and the parity make some 40% more than
  the link on the wire, and the smoothed round trip shows the queue half a
  second later. In one run over a link of 2.5 Mbit/s the host sent 14
  frames in the second of such a step.
- The tests of the controller feed it batches of acknowledgements one at a
  time; QUIC hands over one batch per acknowledgement frame.

## Measurements

All on the development machine, host, `cast-link` and `cast-client
--no-window` on the loopback interface, `cast-host --test-pattern`, 32 s a
run; another agent and a render shared the machine, so what differs
between the two sides is measured in runs made one after the other.
"Before" is the head of the NVENC branch (#33), with this step's
`cast-link`. Each cell lists the runs. Frames are the client's: shown in
32 s, and lost. The worst second is the client's fewest frames in a
second, the first included, which on `main` was 8 to 12 over 2.5 Mbit/s
and 260 ms; seconds below 30 frames are counted the same way. "Too large"
counts the datagrams QUIC refused, "given up" the messages the client gave
up after its requests. Latency is the client's median from capture to
presentation.

| Link; stream | | Frames shown | Lost | Worst second | Seconds below 30 | Rate changes | Too large | Given up | Latency, ms |
|---|---|---|---|---|---|---|---|---|---|
| 2.5 Mbit/s, 130 ms, 1 in 50; 1080p at 20 | before | 1413, 1436, 1480 | 19, 48, 17 | 4.0, 7.9, 8.0 | 7, 6, 6 | 23, 22, 18 | 144, 115, 86 | 6, 5, 4 | 195, 194, 192 |
| | after | 1748, 1674, 1690 | 0, 0, 0 | 12.0, 12.0, 12.9 | 3, 3, 4 | 24, 22, 19 | 0, 0, 0 | 0, 0, 0 | 177, 181, 184 |
| 2.5 Mbit/s, 130 ms, 1 in 500; 1080p at 20 | before | 1446, 1548, 1526 | 24, 19, 25 | 6.0, 3.0, 8.9 | 7, 5, 6 | 20, 20, 18 | 115, 144, 115 | 5, 6, 5 | 217, 211, 207 |
| | after | 1750, 1645, 1722 | 0, 0, 0 | 13.0, 12.9, 12.0 | 2, 4, 2 | 20, 23, 30 | 0, 0, 0 | 0, 0, 0 | 203, 205, 198 |
| 20 Mbit/s, 130 ms, 2.5 from 10 s, 20 from 20 s; 1080p at 8 | before | 1507, 1532, 1497 | 36, 33, 36 | 0.0, 0.0, 0.0 | 7, 7, 8 | 22, 24, 24 | 110, 85, 145 | 6, 5, 7 | 178, 184, 178 |
| | after | 1719, 1716, 1757 | 0, 0, 0 | 17.0, 17.9, 16.9 | 3, 4, 3 | 18, 16, 19 | 0, 0, 0 | 0, 0, 0 | 176, 177, 174 |
| 2.5 Mbit/s, 15 ms, 1 in 50 in fives; 1080p at 20 | before | 1801, 1808, 1815 | 0, 0, 0 | 17.9, 23.8, 22.9 | 2, 1, 1 | 21, 20, 21 | 0, 0, 0 | 0, 0, 0 | 58, 59, 57 |
| | after | 1838, 1856, 1848 | 0, 0, 0 | 20.8, 25.0, 24.8 | 1, 1, 1 | 22, 17, 21 | 0, 0, 0 | 0, 0, 0 | 56, 55, 54 |
| 20 Mbit/s, 15 ms, 1 in 50 in fives; 1080p at 8 | before | 1904, 1906, 1903 | 0, 0, 0 | 48.9, 48.9, 49.9 | 0, 0, 0 | 2, 2, 2 | 0, 0, 0 | 0, 0, 0 | 53, 52, 52 |
| | after | 1907, 1905, 1906 | 0, 0, 0 | 52.0, 51.5, 52.0 | 0, 0, 0 | 2, 2, 2 | 0, 0, 0 | 0, 0, 0 | 53, 53, 53 |
| 20 Mbit/s, 10 ms, 1 in 50 in tens; 1080p at 8 | before | 1909, 1909, 1909 | 0, 0, 0 | 52.6, 52.6, 51.9 | 0, 0, 0 | 0, 0, 0 | 0, 0, 0 | 0, 0, 0 | 44, 44, 45 |
| | after | 1909, 1908, 1909 | 0, 0, 0 | 52.0, 52.6, 51.9 | 0, 0, 0 | 0, 0, 0 | 0, 0, 0 | 0, 0, 0 | 45, 44, 45 |
| 20 Mbit/s, 50 ms; 720p at 4 | before | 1897, 1897 | 0, 0 | 49.6, 49.8 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 73, 72 |
| | after | 1897, 1897 | 0, 0 | 49.8, 49.6 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 73, 72 |
| 20 Mbit/s, 50 ms, 1 in 50; 720p at 4 | before | 1900, 1897 | 0, 0 | 52.7, 49.7 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 73, 73 |
| | after | 1897, 1897 | 0, 0 | 49.7, 49.7 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 73, 73 |
| 20 Mbit/s, 50 ms, 1 in 50 in fives; 720p at 4 | before | 1900, 1897, 1895, 1899, 1896, 1895 | 0 in each | 51.7, 49.7, 49.0, 50.8, 49.6, 49.0 | 0 in each | 3, 4, 7, 2, 7, 5 | 0 in each | 0 in each | 88, 88, 89, 92, 91, 88 |
| | after | 1897, 1897, 1896, 1891, 1896, 1895 | 0 in each | 49.7, 49.7, 50.0, 48.5, 49.5, 48.0 | 0 in each | 5, 2, 5, 2, 5, 2 | 0 in each | 0 in each | 90, 90, 94, 95, 94, 94 |
| 20 Mbit/s, 130 ms; 720p at 4 | before | 1867, 1867 | 0, 0 | 39.8, 39.7 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 153, 153 |
| | after | 1866, 1867 | 0, 0 | 38.7, 39.8 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 153, 153 |
| 20 Mbit/s, 130 ms, 1 in 50; 720p at 4 | before | 1866, 1867 | 0, 0 | 38.0, 39.8 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 153, 153 |
| | after | 1867, 1866 | 0, 0 | 39.0, 38.8 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 153, 153 |
| 20 Mbit/s, 130 ms, 1 in 50 in fives; 720p at 4 | before | 1849, 1856, 1868, 1867, 1868, 1868, 1868, 1869 | 0 in each | 33.8, 33.8, 32.7, 32.6, 32.8, 32.7, 28.9, 32.8 | 0 but one | 0 in each | 0 in each | 0 in each | 224, 224, 234, 233, 232, 229, 233, 230 |
| | after | 1866, 1866, 1852, 1850, 1862, 1862, 1868, 1862 | 0 in each | 32.0, 31.7, 31.8, 31.9, 31.9, 31.8, 31.9, 31.9 | 0 in each | 0 in each | 0 in each | 0 in each | 241, 243, 253, 254, 250, 249, 245, 248 |

Where the link changed its rate, the stream "before" showed nothing for
three seconds after it narrowed, in every run; "after", 17 to 18 frames
in its worst second. In the five seconds after it widened again the worst
second was 59 to 60 frames before, and 35, 37 and 58 after: in two runs a
step up taken just before the link widened was too much for the narrow
link. Both sides took eight to ten seconds to come back to 7 Mbit/s and
more: with `--bitrate 8`, NVENC asked for 1.0 Mbit/s after 2.1 to 2.5
went on sending 5 Mbit/s for three to five seconds, on both sides, and
the host held it at its floor meanwhile (in the roadmap).

**How soon a link is found.** The 1080p test pattern makes about 5 Mbit/s
whatever it is asked for, so over 20 Mbit/s the connection never finds a
limit: the encoder is asked for all of `--bitrate 20` from the first frame
to the last, before and after alike (1906 and 1907 frames shown at 15 ms,
1855 to 1858 at 130 ms). Over 4 Mbit/s, which it fills, the start ends as
soon as before, and at the link instead of above it:

| 4 Mbit/s; 1080p at 20 | | First rate asked | Frames shown | Lost | Worst second |
|---|---|---|---|---|---|
| 15 ms each way | before | 8.4 Mbit/s at 0.32 s, both runs | 1794, 1748 | 0, 0 | 29.7, 31.7 |
| | after | 2.5 at 0.40 s, 3.0 at 0.35 s | 1818, 1836 | 0, 0 | 37.0, 35.8 |
| 130 ms each way | before | 4.2 at 1.24 s and 1.23 s | 1526, 1622 | 10, 21 | 1.0, 17.9 |
| | after | 2.5 at 1.21 s and 1.23 s | 1680, 1654 | 0, 0 | 23.9, 22.9 |

The transport's own test of a link of 4.8 Mbit/s and 270 ms still sends
nine frames in ten of its source from the third second on.

**Datagrams too large.** The burst row at 130 ms again, with QUIC's search
for larger packets left on and the rest of this step: 1831, 1868, 1868 and
1816 frames shown, 0, 0, 0 and 43 lost; the last run had 12 datagrams
refused, a message given up, and a second of 5.9 frames. With the search
off, none in any run. Run at the same hour, the median latency was 233 ms
before, 233 to 235 with the search on, and 241 to 254 with it off.

**What a datagram costs**, two runs each of 720p at 4 Mbit/s over 20 Mbit/s
and 25 ms, and of 1080p at 8 over the same losing one in 50:

| | Packets to the client | Bytes | Bytes a packet | Acknowledgements back |
|---|---|---|---|---|
| 720p, search on | 7500, 7480 | 9.55 MB | 1274 | 3804, 3793 |
| 720p, 1,200 bytes | 9195, 9195 | 9.59 MB | 1043 | 4653, 4652 |
| 1080p losing 1 in 50, search on | 18203, 18186 | 24.67, 24.61 MB | 1355 | 9257, 9127 |
| 1080p losing 1 in 50, 1,200 bytes | 21836, 21892 | 24.68, 24.73 MB | 1130 | 11093, 10934 |

**The tests.** Each new test was seen to fail with the code it covers
taken out:

- the fall to what came through a queue: the rate stayed at 425,000 bytes
  a second where the tests expect 250,000;
- the time a path stood idle counted as busy: 123,673 where 250,000;
  queues of fewer than four packets counted: the least rate where 85% of
  the rate; every packet taken to have met a queue: 250,000 where 85%;
- acknowledgements held up by a pause counted: the rate fell further than
  by 15%;
- the newest round trip taken by when acknowledged instead of when sent:
  600 ms where 270;
- the smoothed round trip for congestion: a source sent 2% of its frames
  in the second after a queue drained, where 100%;
- QUIC's search for larger packets: a datagram of 1,452 bytes;
- the session over a link that narrows from 40 to 2 Mbit/s: no frame for
  225 to 320 ms with the smoothed round trip, and frames of 11 to 13.5 kB
  three seconds later without the fall, where 2.0 to 2.9 kB and 75 to
  80 ms.

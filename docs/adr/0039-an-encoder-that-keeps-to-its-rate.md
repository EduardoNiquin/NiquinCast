# 0039. An encoder that keeps to its rate

- Status: accepted; refined by 0058 (the same buffer for encoders that are
  not NVENC)
- Date: 2026-12-23
- Refines: 0013 (how far the encoder may run ahead of its rate), 0027 (how
  the bitrate goes up) and 0036 (what NVENC is asked for)

## Context

[ADR 0036](0036-nvenc-by-its-own-interface.md) made a change of NVENC's
rate free: no keyframe, no frame out of budget.
[ADR 0037](0037-a-connection-that-keeps-to-its-path.md) made the
connection come down to its path at once. Two things were left between a
stream and a link it fills:

- **NVENC did not keep to the rate it was asked for.** Asked for
  1.0 Mbit/s soon after 2.1 to 2.5, it went on sending 5 Mbit/s of the
  1080p test pattern for three to five seconds. The host saw an encoder
  that overspends, asked it for less in proportion, and was held at its
  floor. ADR 0027 had measured the like on a moving picture, 3.2 Mbit/s
  where 2 were asked for, and taken it for a picture that cannot be made
  smaller.
- **A step up cost a second of few frames.** The host went up by two steps
  at the most, half as much again, because each change cost a keyframe and
  had to be worth one. The connection says it carries more than the link
  does while the stream uses half of it, so the step that is too much is
  taken again and again on a link that the stream fills.

The first has nothing to do with the picture. The card's rate control was
given a buffer of one frame's bits
([ADR 0013](0013-hardware-encoding.md)), so that no frame takes longer to
send than the next takes to come. With so little room it does not keep to
a rate: of the test pattern, H.264 spends its 5 Mbit/s whatever it is
asked for, up to 3.5, and HEVC 1.4 to 2 times what it is asked for.

## Decision

**NVENC may run ahead of its rate by the bits of four frames.** With three
it kept to every rate tried, with two and a half it did not at 1 and
1.5 Mbit/s, and with one or two it did not at any. Four is one frame more
than the least that held: what happens below the edge is seconds at up to
five times the rate, and where the edge is belongs to the card and its
driver, which do not say. The buffer still moves with the bitrate.

**The bitrate goes up one step at a time**, a fifth, once the connection
has had room for it for a second. Coming down is as it was: at once, and
as far as it takes.

**The rest of rate control stays as it was**, measured anew:

- *Four fifths of what the connection carries.* With seven tenths and with
  nine tenths the streams showed as many frames, within what runs of one
  side differ by; with seven tenths they sent up to 0.2 Mbit/s less.
- *A second of room before each step up.* After half a second the stream
  is back at 7 Mbit/s two to three seconds sooner on one of the links that
  widen and no sooner on the other, and changes its rate more often: 28
  and 29 times where 20 and 21. After two seconds it is back four to seven
  seconds later, or not within the run, and is no steadier.
- *The steps*, four to a doubling, and the waits after a bitrate that was
  too much, 2 to 16 seconds, were not varied: with one step up, few
  seconds of few frames were left for them to spare.

**Alternatives ruled out**

- A buffer of three frames: it holds the rate as well, and its keyframes
  are up to a sixth smaller at 8 Mbit/s, 5 ms on the link. Not worth being
  at the edge.
- A buffer of eight frames: no better at the rate, and keyframes of a
  desktop larger by another 40% to 55% at 8 Mbit/s.
- A buffer of one frame, with the host asking for less until the encoder
  spends what it should: that is what it did, and H.264 does not answer to
  it.

## Consequences

- Over 2.5 Mbit/s and 260 ms or 100 ms, a step up no longer costs a second
  of few frames: there were two to five in every run, and there are none.
  That is the single step; the buffer alone left as many at 260 ms. A
  stream whose rate was cut gets what it asked for within the first
  second, which is the buffer.
- Over 2.5 Mbit/s and 30 ms in bursts the stream shows 1855 to 1865 frames
  where it showed 1817 to 1843, but two runs of three had one second of 43
  and 46, a few seconds after the start, where the worst before was 51.
- **Keyframes are larger where the rate is high.** One asked for of a
  desktop at 8 Mbit/s takes 35 to 43 kB where it took 20, and 28 to 34 ms
  to cross a link of 10 Mbit/s where it took 16: two frames' time instead
  of one. At 2 Mbit/s it is no larger, and what follows it no longer runs
  over, so the worst wait falls from 53 to 58 ms to 38 to 43. What ADR
  0013 wanted, that no frame takes longer to send than the next takes to
  come, is given up for keyframes; at 2 Mbit/s it did not hold before
  either. They come at a stream's start and after a loss that nothing else
  mends.
- A picture that changes whole, as when another window comes to the front,
  takes 130 to 200 kB in one frame with any buffer, and half a second to
  cross a link of 2.5 Mbit/s. With room for four frames the ones after it
  make up for it: at 2 Mbit/s the second of the change takes 2.0 to
  2.3 Mbit, where with one it took 3.8 to 4.3.
- H.264 of pure noise at 1080p costs 18 to 20 Mbit/s at 2 and at 8 alike,
  with any buffer: there the picture cannot be made smaller, and the
  host's measure of what the encoder spends is still needed.
- A stream takes more steps to take back a link that got much wider: from
  1 to 20 Mbit/s in 19 where it took nine, so at least as many seconds.
  Measured up to 7 Mbit/s it was one to two seconds later than
  before where the link had been narrow from the start, and no later where
  it had narrowed under the stream, because it seldom fell back on the way.
- The median latency over the narrow links is 1 to 6 ms higher: the
  stream uses more of the link.
- Two things that this step does not touch still cost a second of few
  frames, on both sides, and are in the roadmap: the second second of a
  stream over a narrow link of 260 ms, in about two starts of three, and
  the second in which a link narrows from 20 to 2.5 Mbit/s.

## Measurements

On the development machine, an RTX 3060 Ti with driver 620.85.02.

**On the card**: the encoder alone, 60 frames a second at 1080p, with the
buffer as the only difference. The test pattern after a cut from 8 or
20 Mbit/s, what each of the four seconds after it spent as a share of what
was asked for, the least and the most over both:

| Buffer, frames | Codec | 1.0 Mbit/s | 1.5 | 2.0 | 2.5 | 3.5 |
|---|---|---|---|---|---|---|
| 1 | HEVC | 1.52 to 1.76 | 1.53 to 1.66 | 1.65 to 2.01 | 1.62 to 1.82 | 1.38 to 1.44 |
| 1 | H.264 | 2.59 to 5.20 | 2.96 to 3.47 | 2.31 to 2.60 | 1.89 to 2.09 | 1.37 to 1.49 |
| 2 | HEVC | 1.06 to 2.45 | 1.18 to 1.67 | 1.08 to 1.70 | 1.16 to 1.37 | 1.09 to 1.32 |
| 2 | H.264 | 2.37 to 5.20 | 1.86 to 3.45 | 1.61 to 2.59 | 1.48 to 2.06 | 1.29 to 1.49 |
| 2.5 | HEVC | 1.05 to 1.39 | 1.15 to 1.29 | 0.99 to 1.03 | 0.99 to 1.02 | 0.99 to 1.01 |
| 2.5 | H.264 | 2.33 to 5.20 | 1.76 to 3.46 | 0.99 to 1.02 | 0.98 to 1.02 | 0.99 to 1.01 |
| 3 | HEVC | 1.00 to 1.02 | 0.98 to 1.01 | 0.99 to 1.03 | 0.99 to 1.02 | 0.98 to 1.01 |
| 3 | H.264 | 1.07 to 1.17 | 0.99 to 1.01 | 0.98 to 1.03 | 0.99 to 1.02 | 0.98 to 1.01 |
| 4 | HEVC | 1.00 to 1.02 | 0.99 to 1.02 | 0.99 to 1.03 | 0.99 to 1.02 | 0.98 to 1.01 |
| 4 | H.264 | 1.08 to 1.16 | 0.98 to 1.02 | 0.98 to 1.02 | 0.98 to 1.02 | 0.98 to 1.02 |

The hardware test
`a_cut_in_the_rate_is_kept_to_from_the_first_second_after_it` holds the
card to a quarter around the rate. It fails with one, two and two and a
half frames, and passes with three and four.

A desktop with a line of text that changes, and a keyframe asked for after
two seconds: its size, and the longest that a frame from it on waits and
takes to cross a link of 5/4 of the rate, which is what the host leaves
the stream:

| Buffer, frames | Codec | 1 Mbit/s | 2 | 4 | 8 | 20 |
|---|---|---|---|---|---|---|
| 1 | HEVC | 12.9 kB, 1079 ms | 13.8 kB, 58 ms | 15.6 kB, 25 ms | 20.1 kB, 16 ms | 35.3 kB, 11 ms |
| 1 | H.264 | 14.5 kB, 93 ms | 15.5 kB, 53 ms | 15.5 kB, 25 ms | 19.8 kB, 16 ms | 29.2 kB, 9 ms |
| 2.5 | HEVC | 2.8 kB, 24 ms | 9.6 kB, 31 ms | 17.3 kB, 28 ms | 30.6 kB, 24 ms | 64.3 kB, 21 ms |
| 2.5 | H.264 | 2.7 kB, 42 ms | 9.5 kB, 30 ms | 16.2 kB, 26 ms | 28.7 kB, 23 ms | 56.6 kB, 18 ms |
| 3 | HEVC | 4.4 kB, 28 ms | 11.8 kB, 38 ms | 21.0 kB, 34 ms | 36.1 kB, 29 ms | 70.6 kB, 23 ms |
| 3 | H.264 | 4.7 kB, 49 ms | 10.7 kB, 34 ms | 19.0 kB, 30 ms | 30.3 kB, 24 ms | 61.6 kB, 20 ms |
| 4 | HEVC | 7.2 kB, 46 ms | 13.6 kB, 43 ms | 25.6 kB, 41 ms | 43.1 kB, 34 ms | 74.6 kB, 24 ms |
| 4 | H.264 | 6.9 kB, 58 ms | 12.0 kB, 38 ms | 20.7 kB, 33 ms | 35.3 kB, 28 ms | 69.7 kB, 22 ms |

**End to end**: `cast-host --test-pattern` at 1080p60, `cast-link` and
`cast-client --no-window` on the loopback interface, 32 s a run, three
runs a side, the sides one after the other in each round. The client
decodes H.264 alone. "Before" is `main` with ADR 0041; "buffer" has the
buffer of four frames and still goes up by two steps; "after" is this
step. `--bitrate` is 20, and 8 where the link starts at 20 and narrows.
Another program kept some eleven of the machine's sixteen threads busy;
the runs were given precedence over it. "Few frames" counts the seconds
with fewer than 50 frames shown; that column, the least and the worst
second leave out the first two seconds, which are below. Latency is from
capture to presentation, each second's mean. "Back" is how long after the
link widened the host asked for 7 Mbit/s.

| Link | | Frames shown | Rate changes | Few frames, s | Least in a second | Latency, median, ms | Worst second, ms | Sent, Mbit/s | Back |
|---|---|---|---|---|---|---|---|---|---|
| 2.5 Mbit/s, 260 ms, 1 in 50 | before | 1758, 1649, 1626 | 23, 23, 26 | 4, 4, 5 | 42, 26, 20 | 167, 172, 166 | 283, 359, 387 | 1.4, 1.4, 1.4 |  |
|  | buffer | 1690, 1711, 1668 | 22, 22, 24 | 5, 4, 5 | 26, 24, 25 | 168, 170, 167 | 322, 297, 317 | 1.4, 1.3, 1.3 |  |
|  | after | 1789, 1832, 1798 | 17, 20, 22 | 0, 0, 0 | 56, 56, 56 | 171, 174, 168 | 425, 225, 218 | 1.6, 1.5, 1.5 |  |
| 2.5 Mbit/s, 30 ms, in fives | before | 1827, 1817, 1843 | 25, 33, 21 | 0, 0, 0 | 52, 51, 51 | 61, 57, 56 | 80, 76, 78 | 1.5, 1.5, 1.4 |  |
|  | buffer | 1859, 1852, 1855 | 19, 22, 23 | 0, 1, 0 | 52, 44, 53 | 63, 61, 62 | 75, 83, 81 | 1.6, 1.6, 1.6 |  |
|  | after | 1865, 1858, 1855 | 22, 23, 21 | 0, 1, 1 | 55, 43, 46 | 65, 58, 62 | 83, 80, 75 | 1.6, 1.5, 1.6 |  |
| 20, 2.5 from 10 s, 20 from 20 s; 260 ms | before | 1704, 1762, 1775 | 17, 11, 10 | 5, 3, 3 | 12, 10, 10 | 170, 165, 165 | 739, 722, 722 | 3.1, 3.7, 3.8 | not, 8 s, 6 s |
|  | buffer | 1796, 1795, 1789 | 14, 13, 14 | 2, 2, 2 | 15, 12, 12 | 170, 165, 166 | 725, 753, 752 | 3.2, 3.3, 3.2 | 9 s, 9 s, 9 s |
|  | after | 1799, 1795, 1800 | 16, 16, 16 | 2, 2, 2 | 12, 14, 13 | 169, 165, 166 | 756, 755, 796 | 3.5, 3.4, 3.5 | 6 s, 7 s, 6 s |
| 2.5 Mbit/s, 20 from 12 s; 100 ms | before | 1803, 1806, 1809 | 20, 21, 21 | 2, 2, 2 | 28, 28, 33 | 93, 84, 86 | 204, 199, 169 | 3.7, 3.7, 3.8 | 7 s, 7 s, 6 s |
|  | buffer | 1843, 1852, 1843 | 19, 18, 17 | 1, 1, 1 | 41, 50, 40 | 93, 85, 86 | 132, 114, 133 | 3.1, 3.5, 3.1 | 11 s, 7 s, 11 s |
|  | after | 1864, 1863, 1864 | 21, 20, 20 | 0, 0, 0 | 59, 59, 59 | 93, 86, 87 | 112, 104, 104 | 3.5, 3.6, 3.6 | 8 s, 8 s, 8 s |
| 20 Mbit/s, 100 ms | before | 1890, 1892, 1890 | 0, 0, 0 | 0, 0, 0 | 59, 59, 59 | 84, 86, 87 | 85, 87, 88 | 5.1, 5.1, 5.1 |  |
|  | after | 1891, 1891, 1891 | 0, 0, 0 | 0, 0, 0 | 59, 59, 59 | 87, 87, 87 | 88, 87, 89 | 5.1, 5.1, 5.1 |  |

No frame was lost in any run. In the seconds in which the host asked for
one rate below 3 Mbit/s throughout, on all the links but the last, the
encoder spent 1.3 times that rate at the median and 5.1 times at the most
before, and 1.0 and 1.2 times with the buffer and after. One step up with
the buffer of one frame was not measured on its own.

**The start.** The first two seconds do not depend on the side. Over
2.5 Mbit/s and 260 ms losing one in 50, the stream showed 11 to 18 frames
in its first second. The connection found its limit either after 0.55 s,
and the second second showed 48 to 60 frames, or after about 1 s, and it
showed 9 to 31, at 290 to 580 ms from capture to presentation:

| Buffer | Starts | Limit found after about 1 s | after 0.55 to 0.61 s |
|---|---|---|---|
| one frame | 20 | 14 | 6 |
| four frames | 32 | 20 | 12 |

**The wait and the share**, two runs each, with one step up and the buffer
of four frames, in the same rounds as the first two of the table above:

| Link | | Frames shown | Rate changes | Few frames, s | Least in a second | Latency, median, ms | Worst second, ms | Sent, Mbit/s | Back |
|---|---|---|---|---|---|---|---|---|---|
| 2.5 Mbit/s, 260 ms, 1 in 50 | 1 s, 4/5 | 1789, 1832 | 17, 20 | 0, 0 | 56, 56 | 171, 174 | 425, 225 | 1.6, 1.5 |  |
|  | 0.5 s | 1832, 1817 | 23, 21 | 0, 1 | 58, 50 | 169, 176 | 234, 256 | 1.5, 1.5 |  |
|  | 2 s | 1815, 1799 | 14, 14 | 0, 0 | 56, 58 | 172, 174 | 212, 214 | 1.5, 1.5 |  |
|  | 7/10 | 1833, 1833 | 18, 18 | 0, 0 | 56, 57 | 169, 174 | 218, 208 | 1.4, 1.4 |  |
|  | 9/10 | 1810, 1791 | 21, 23 | 0, 0 | 57, 55 | 175, 176 | 266, 221 | 1.6, 1.5 |  |
| 2.5 Mbit/s, 30 ms, in fives | 1 s, 4/5 | 1865, 1858 | 22, 23 | 0, 1 | 55, 43 | 65, 58 | 83, 80 | 1.6, 1.5 |  |
|  | 0.5 s | 1869, 1868 | 22, 20 | 0, 0 | 56, 56 | 66, 62 | 76, 71 | 1.7, 1.7 |  |
|  | 2 s | 1874, 1863 | 20, 19 | 0, 1 | 57, 49 | 63, 54 | 83, 80 | 1.4, 1.4 |  |
|  | 7/10 | 1853, 1872 | 25, 27 | 0, 0 | 53, 53 | 61, 55 | 78, 72 | 1.4, 1.4 |  |
|  | 9/10 | 1868, 1867 | 21, 24 | 0, 0 | 55, 56 | 67, 60 | 80, 78 | 1.7, 1.6 |  |
| 20, 2.5 from 10 s, 20 from 20 s; 260 ms | 1 s, 4/5 | 1799, 1795 | 16, 16 | 2, 2 | 12, 14 | 169, 165 | 756, 755 | 3.5, 3.4 | 6 s, 7 s |
|  | 0.5 s | 1789, 1796 | 16, 19 | 2, 2 | 11, 11 | 170, 164 | 741, 776 | 3.5, 3.3 | 5 s, 8 s |
|  | 2 s | 1788, 1802 | 11, 12 | 2, 2 | 11, 23 | 166, 163 | 810, 542 | 2.6, 2.7 | not, not |
|  | 7/10 | 1797, 1795 | 14, 14 | 2, 2 | 17, 15 | 167, 164 | 675, 734 | 3.3, 3.2 | 8 s, 9 s |
|  | 9/10 | 1799, 1795 | 17, 17 | 2, 2 | 14, 21 | 170, 165 | 755, 577 | 3.6, 3.5 | 5 s, 6 s |
| 2.5 Mbit/s, 20 from 12 s; 100 ms | 1 s, 4/5 | 1864, 1863 | 21, 20 | 0, 0 | 59, 59 | 93, 86 | 112, 104 | 3.5, 3.6 | 8 s, 8 s |
|  | 0.5 s | 1857, 1852 | 29, 28 | 0, 0 | 54, 55 | 92, 86 | 130, 122 | 3.7, 3.6 | 5 s, 6 s |
|  | 2 s | 1864, 1866 | 16, 15 | 0, 0 | 59, 59 | 91, 86 | 106, 94 | 3.1, 3.4 | 15 s, 12 s |
|  | 7/10 | 1864, 1866 | 19, 19 | 0, 0 | 58, 59 | 87, 84 | 102, 104 | 3.7, 3.6 | 6 s, 7 s |
|  | 9/10 | 1862, 1866 | 24, 23 | 0, 0 | 58, 58 | 92, 86 | 111, 107 | 3.5, 3.5 | 9 s, 8 s |

# 0083. Nothing just before a frame

- Status: accepted; refined by 0090 (a title has a refresh to itself: with a
  frame, it still made that late)
- Date: 2026-12-31
- Refines: 0049 (when the window is painted again for the report), 0053 (and
  for the pointer of the host) and 0077 (what makes a frame miss its refresh,
  and why `--no-vsync` was quicker)

## Context

[ADR 0077](0077-on-time-everywhere.md) left a question: a client that waits for
the display took 19 to 31 ms from capture to screen in KWin without a display,
and one with `--no-vsync` 15 to 17. A frame that is ready in time for a refresh
should reach it either way.

**The caption was in the way.** Once a second it changes the title of the
window. KWin draws the title bars itself, so it puts its picture together anew,
and it began before the frame that was handed over a moment later. The trace of a
run shows it: the first refresh after a change had no new frame, and those
that followed were a refresh late or left out. With what a frame is given fixed
instead of learned, and the stream at one place within the refresh of the
display, one run each of 1080p at 60 frames a second, medians in milliseconds:

| Given | Title | Frames a second | Whole | Late, of the last 600 |
|---|---|---|---|---|
| 1 ms | changes | 45.8 | 29.9 | 116 of the 381 told of |
| 1 ms | stays | 59.0 | 15.5 | 24 of 566 |
| 2 ms | changes | 45.5 | 31.0 | 133 of 347 |
| 2 ms | stays | 59.6 | 14.7 | 8 of 590 |
| 4 ms | changes | 47.9 | 30.6 | 99 of 413 |
| 4 ms | stays | 60.0 | 14.7 | 0 of 600 |

With half a millisecond it was 45 frames a second either way: that is too little.
What is learned follows such late frames, and gives all the others more than they
need.

**The rest is when a frame is ready.** With the stream kept at the same place
within a refresh, the client of before, one run each:

| Ready later by | 0 ms | 2 | 4 | 6 | 8 | 10 |
|---|---|---|---|---|---|---|
| Waits for the display | 16.7 | 31.3 | 29.3 | 27.3 | 25.3 | 23.3 |
| `--no-vsync` | 16.7 | 14.7 | 24.9 | 27.3 | 25.3 | 23.3 |

The two differ at 2 ms, where the one that waits missed a refresh that it could
have made, and less at 4, where `--no-vsync` made one now and then. The three runs
of ADR 0077 did not choose their place.

A window that is painted again for the pointer of the host or the report asks
the desktop for a picture as a title does. It was painted once either had waited
20 or 100 ms, at whatever moment that was. That this makes a frame late was not
measured: it follows from the same way of the desktop.

## Decision

- **A title that changes goes with a frame**: it is set just before the frame is
  handed over, so that the desktop has one reason to begin and not two. Without a
  frame it waits 100 ms, as the report does.
- **Without a frame, nothing is done before the moment that was named for one.**
  Where the system says when the display refreshes, the renderer has named the
  moment to hand over the next frame. Until then the window is left alone. Once
  that has passed without a frame, the refresh is free: the window is painted
  again if the pointer or the report changed, without waiting any longer, and a
  title that has waited its 100 ms changes.
- **The refresh is then taken**, as by a frame: the next frame is for the one
  after it.
- **Where nobody knows when the display refreshes**, and with `--no-vsync`, the
  waits of 20 and 100 ms stay as they were.
- A window whose picture the system has lost, or that changes its size, is
  painted at once, whatever comes of the next frame. So is a notice, which is
  there because no frame comes.

Not chosen:

- **A title that says nothing of the stream.** It would be the simplest, but it
  is the only place that says how the stream does without covering the picture.
- **Painting the window with the next frame only.** On a screen that stands still
  a pointer moved by somebody else would stop.

## Consequences

- **What it wins is known in part.** Before and after in turns, with the lead
  learned as it is in use, 21 seconds a run, at four places within a refresh.
  Three rounds were made, and the runs left out in which the machine was busy.
  Of each run that is left, how many of 600 refreshes showed a new frame, and
  the latency in milliseconds, on average in the first ten seconds and in the
  median second of the next ten:

  | Ready at | | New frames, 0 to 10 s | 10 to 20 s | Latency, 0 to 10 s | 10 to 20 s |
  |---|---|---|---|---|---|
  | 2 ms | before | 570, 571, 580 | 576, 555, 493 | 27.0, 30.1, 29.8 | 31.1, 31.0, 26.4 |
  | | after | 587, 587 | 583, 593 | 20.3, 22.1 | 25.1, 15.2 |
  | 6 ms | before | 582 | 597 | 39.6 | 27.3 |
  | | after | 587, 589 | 594, 591 | 21.6, 22.7 | 27.3, 26.6 |
  | 10 ms | before | 576, 576 | 600, 585 | 25.1, 25.1 | 23.3, 23.3 |
  | | after | 587 | 593 | 25.3 | 23.3 |
  | 14 ms | before | 582, 573 | 600, 581 | 26.8, 24.5 | 19.3, 19.3 |
  | | after | 582, 585 | 590, 593 | 23.9, 24.2 | 20.4, 19.3 |

  It was quicker at 2 ms, and in the first ten seconds at 6. Elsewhere there is
  no difference to be seen, and with so few runs a small one would not be. After
  it no run had all 600, where two had before: the title still cost frames, which
  [ADR 0090](0090-on-time-from-the-start.md) is about.
- The pointer of the host, moved by somebody else over a screen that stands
  still, is drawn at the next refresh instead of after 20 ms, for as long as the
  refreshes are known: a second after the last frame shown.
- A caption may be up to a refresh later in the title bar than it was.
- On Windows a title bar is the desktop's too, and nobody has looked at whether
  a change of it made frames late there.
- **In full screen on Windows a frame may still wait for the desktop.** A
  client there that covered its display with a video of 24 frames a second had a
  `desktop_ms` of 18 in the median and 33 in the 95th percentile over 81 seconds,
  where ADR 0077 expected 0. Its log went between `a layer of the display` and
  `composed by the desktop`. That was the client of before; why Windows takes the
  layer away is not known, and nothing here is about it.

### To measure

The client of before and this one in turns, on a machine that does nothing
else, for 20 seconds each and at least three times, leaving out the first eight
seconds:

1. By the commands of [ADR 0090](0090-on-time-from-the-start.md), with `503366c`
   as before and `949e091` as after: a test pattern of 1080p at 60 frames a
   second in `kwin_wayland --virtual`, from a host on the same machine. Compare
   `latency_ms`, `desktop_ms` and the frames skipped.
2. On a real desktop of Wayland and on Windows, by the procedure of
   [ADR 0077](0077-on-time-everywhere.md).
3. With `--report`, and with a pointer that somebody moves at the host over a
   film: whether the film stutters less.

# 0083. Nothing just before a frame

- Status: accepted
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

- **What it wins is not established.** One pair of runs, before and after, was
  made on a quiet machine, with what a frame is given learned as it is in use, at
  the place where the two rows above differ: 29.8 ms before and 15.9 after, at 57
  frames a second in both. In the first ten seconds 271 frames were late before,
  and 87 after. Over the whole run as many were left out, 58 and 57. The runs at other places were made while the machine was busy and
  say nothing. The roadmap has what is left to measure.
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

1. In `kwin_wayland --virtual`, a test pattern of 1080p at 60 frames a second
   from a host on the same machine. The place of the stream within a refresh is
   by chance, so make many runs or keep it fixed. Compare `latency_ms`,
   `desktop_ms` and the frames skipped. A `host_ms` above 6 where 4 is usual
   says that the machine was busy: leave that run out.
2. On a real desktop of Wayland and on Windows, by the procedure of
   [ADR 0077](0077-on-time-everywhere.md).
3. With `--report`, and with a pointer that somebody moves at the host over a
   film: whether the film stutters less.

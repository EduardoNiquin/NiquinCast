# 0077. On time everywhere

- Status: accepted; refined by 0083 (a title that changes made frames late, and
  why `--no-vsync` was quicker) and 0090 (how the lead is learned)
- Date: 2026-12-29
- Refines: 0032 (what is told of the wait for the screen, and Linux tells
  it too), 0034 (how long before a refresh a frame is handed over, and what
  is done when one misses it) and 0022 (SDL no longer waits for the display
  where nothing tears)

## Context

**On Linux** nobody knew when a frame reached the screen. SDL does not use
Wayland's protocol for it, `wp_presentation`, so the window waited for the
display as SDL does, with each frame behind another.

**On Windows** a window in front of the desktop of a real laptop (60 Hz,
Iris Xe) measured 43 ms in the median from capture to screen: host 2.9, path
3.1, queue 1.7, decode 0.7, show 8.3. The other 26 were `screen`, which the
log and the caption already told and nobody had read. In full screen with
`--no-vsync` the whole was 11 ms.

What those 26 are, by the code:

- **A refresh of the desktop**, 16.7 ms at 60 Hz. The desktop takes the
  newest picture of each window at one refresh, puts them together, and the
  result is on the screen at the next.
- **The wait for that first refresh**: how long before it the frame was
  handed over. [ADR 0034](0034-the-newest-frame-just-before-each-refresh.md)
  took the slowest drawing of the last 8 frames and 2 ms more, so one slow
  frame in 8 held up all of them.
- **A queue that did not end.** A frame that missed its refresh was still
  waiting when the next was handed over. SDL lets one frame wait, so the
  next waited for it inside `present`, missed its own refresh, and so on.
  ADR 0034 took it that nothing waits behind a frame that is late. It does.
  In a simulated display 601 of 601 frames stayed a refresh late after a
  single slow one.

## Decision

**The compositor of Wayland is asked, on SDL's own connection**

- SDL hands out its `wl_display` and the `wl_surface` of its window. The
  protocol is spoken on those with `wayland-client`, on an event queue of its
  own: SDL reads the connection, and each side takes the answers that are its
  own. A second connection would not do: a surface belongs to the one it was
  made on. The library is the one SDL has loaded already, so a build
  and a package need nothing new.
- Before each present the compositor is asked about the picture that comes.
  It says when that was shown, how long a refresh lasts and whether the
  display read it directly, or that it never was shown.
- That a picture was replaced is said at once, while the one before it may still
  be on its way to the display. So it says nothing of any other, unlike the
  statistics of Windows, where those before the last one shown are over.
- After a reset of the graphics card
  ([ADR 0076](0076-streams-that-go-on.md)) the window is another one to the
  system: what was on its way is not waited for. A frame lost with the card
  counts as handed over, and is not looked for on the screen.
- It is bound in its first version. There, a display whose refreshes follow
  the pictures (VRR) says that a refresh lasts no time. Then nothing is
  waited for, as before.
- On X11, or with a compositor that lacks the protocol or dates by another
  clock, all stays as it was.
- **SDL no longer waits for the display** where the compositor says when it
  refreshes. A compositor of Wayland shows whole pictures whatever a program
  does, so a frame that comes too late takes the place of the one before it
  and waits for nobody.

**How long before a refresh is learned, on both systems**

- A desktop puts its picture together some time before a refresh, and says
  nowhere how long. KWin 6 took frames handed over 8 ms ahead, and none at 6,
  where they came alone; in a stream it often took them at half a
  millisecond, and changed its mind as it went. No constant will do.
- **The margin** starts at the most there is and shrinks by half a
  millisecond a frame until frames are late. It is kept to for a second, then
  tried again, each time after twice as long, up to two minutes. A single late
  frame is taken for chance.
- **Late frames widen it by as much as helps.** A system may leave out a
  refresh whatever a frame is given, or need more now and then. The two are told
  apart by trying: up to 2 ms more at once, and after three more late frames 4,
  8 and a whole refresh. If frames are late even then it goes back to 2 ms, and
  tries again ever more seldom. In a simulated desktop that needs 3 ms, from the
  handover to the screen where 4 ms would do for all but the late ones:

  | Late by chance | Widened without end | By 2 ms at most | As it is |
  |---|---|---|---|
  | one in 200 | 10.0 ms | 6.7 | 6.9 |
  | one in 50 | 16.6 | 7.0 | 7.0 |

  *A plain bound of 2 ms* is simpler. But where one frame in four began to need
  8 ms instead of 1, 258 were late in the next 20 seconds, where it is 37 now.
- **A margin more than 2 ms wider than the one before** is tried again after a
  second: two frames late by chance, one soon after the other, look the same.
- **The time to draw** is the one of the last 16 that costs least: allowing
  for a rare slow frame holds up all the others.
- **Late frames in a row** wait behind one another. One refresh is then left
  without a frame, and the queue is gone.
- **A refresh is for one frame.** Where each frame is given less than the one
  before, the next would otherwise be handed over for the same refresh, half a
  millisecond later. With a new frame always at hand KWin then showed as few
  as 55 of 120, where it now shows 111 to 115.
- **What went wrong is not tried again for a while**: after three late in a
  row everything is learned anew, and not below 2 ms more than was given then,
  8 ms at most. Each time after, 2 ms less is tried, so that it is down to the
  least within minutes. With no more than what had just failed, KWin had the same
  trouble again up to ten times.
- All of this follows what the system says it showed. Where a desktop shows
  every frame a refresh later, that is what is usual there, and not late.

**The missing part has a name**

- `screen` is now the wait until the display refreshed next. The whole
  refreshes after that one are `desktop` (`desktop_ms`,
  `client.latency.desktop`): 0 where frames go to the display directly, one
  refresh where the desktop puts the picture together, two where a frame
  waited behind another. The two add up to what `screen` was.
- The log says which way the frames go, and again when it changes: `composed
  by the desktop` or `a layer of the display` on Windows, `is_direct` on
  Wayland. Windows has a third answer, that no way is specified: the log calls
  it `not known`, and `desktop_ms` tells.

**Whether the refresh of the desktop can be had back**

- **In full screen, yes**: Windows hands a window that covers the display, of
  the flip model and of its size, to the display itself. The window of
  [ADR 0049](0049-the-window-over-the-whole-display.md) is one.
- **In a window, only if the system wants to**: where the card has layers to
  spare, Windows may give one to a window. A program cannot ask for it.

Not chosen:

- **A waitable swap chain.** It says when the queue has room. Nothing waits
  in the queue any more, and SDL makes its swap chain without one.
- **Tearing only when late.** A frame that just misses its refresh would be
  shown at once, torn. SDL lets a frame tear or not by the swap interval of
  the window, and its Direct3D 11 renderer has no mode for late ones. It
  would take a present of our own on SDL's swap chain, on a machine that this
  step could not reach. `--no-vsync` stays for whoever prefers it.
- **Not waiting on Windows either while the desktop composes the window**,
  where nothing tears. Windows moves a window from one way to the other when
  it likes, and the frames in between would tear.

## Consequences

- From capture to screen, a test pattern of 1080p at 60 frames a second from
  a host to a client on the same machine, in `kwin_wayland --virtual`;
  medians of 20 seconds each, after the first five, in milliseconds:

  | | Whole | show | screen and desktop | Frames a second |
  |---|---|---|---|---|
  | As it was, 3 runs | 45.1, 50.5, 56.5 | 18.5, 24.4, 18.6 | 20.6, 21.0, 21.4 | 60 |
  | Now, 6 runs | 19.3, 20.5, 20.6, 22.1, 30.3, 31.3 | 4.2 to 16.1 | 9.1 to 10.1 | 60 |
  | Now with `--no-vsync`, 3 runs | 14.9, 15.8, 16.8 | 0.2 | 9.6, 10.3, 11.5 | 60 |

  The runs of now differ by when a frame of the stream is ready within a
  refresh of the display, which stays as it is while both go at 60 a second:
  it waits for its handover in `show`, for up to a refresh. The machine was
  busier in the first row than in the others.

  `--no-vsync` was quicker in all three of its runs, which that does not
  explain: a frame that is ready in time for a refresh should reach it either
  way. Three runs are few, and a display that is made up may begin its refreshes
  by when frames come. A real desktop has to tell. On Wayland nothing tears
  either way.
- **The first ten seconds are worse.** KWin takes frames later and later there,
  and the margin follows it: 11 to 29 frames were left out in all, and some
  waited a refresh more.
- A frame is now handed over later than before, so more of the wait is in
  `show`, where a newer frame can still take its place.
- Learning anew costs a few frames that are a refresh late or left out, ever
  more seldom.
- The virtual KWin has no display and composes everything. What a real one
  does, on Wayland or Windows, is still to be measured, by the procedure
  below. On Windows the gain expected in a window is the queue and the part
  of the lead that was too much, not the refresh of the desktop.
- Half a refresh is still lost on average, because the host captures without
  regard to when the client's display refreshes. Shifting its frames would win
  it back. It needs the protocol, and is in the roadmap.

### To measure on the laptop

On the laptop as a client at 60 Hz, a host that sends its test pattern or a
film. For each run, wait 30 seconds, then note 30 lines of `client stream`
and the last line `the frames of the window go to the display`:

1. In a window, in front of the desktop: `cast-client <host> --report`.
   Expected: `composed by the desktop`, `desktop_ms` about 16.7, `screen_ms`
   a few, `present_ms` about 8 and `latency_ms` well under 43. If
   `desktop_ms` is 33, frames still wait behind one another.
2. In full screen, with Ctrl+Alt+Shift+F: `desktop_ms` 0, with `a layer of the
   display` or `not known`. If it stays composed, something lies over
   the window: a notification, the report of another program, or the scale of
   the desktop. Try without `--report`.
3. In full screen with `--no-vsync`, to compare: about 11 before.
4. The same three with the client of before, in turns, since the load of the
   machine counts.

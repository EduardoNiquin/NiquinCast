# 0034. The newest frame just before each refresh

- Status: accepted; refined by 0049 (which frames say how long drawing
  takes) and 0077 (how long before the refresh is learned, and a frame that
  misses one does have others wait behind it)
- Date: 2026-12-21
- Refines: 0010 (client threads: when the thread that presents takes a
  frame), 0017 (decoding on the graphics card: a wait that does not hold
  the device), 0022 (presentation paced to the display), 0032 (the
  display in the measured latency: the refreshes it learns of)

## Context

Since [ADR 0022](0022-presentation-paced-to-the-display.md) the window
waits for the display, and the thread that presents hands it each frame
as soon as the frame is ready. A frame then waits inside `present` while
the one before it is still to reach the screen, and frames that arrive
meanwhile replace one another in the slot. A stream as fast as its
display can stay in that state: each frame a refresh behind another, and
up to three refreshes from its decoding to the screen. The least a frame
can wait without tearing is the time to the next refresh it can make:
half a refresh on average, if it is handed over just before that refresh
and is the newest there is by then.

That needs to know when the display refreshes and how long drawing takes.
[ADR 0032](0032-the-display-in-the-measured-latency.md) brought the first
where the system says it: on Windows the statistics of the swap chain time
a refresh, and two of them the length of one. Elsewhere SDL says nothing.

ADR 0022 left a question open on Windows: `Present` waits for the display
on the device that the decoding thread shares
([ADR 0017](0017-decoding-on-the-graphics-card.md)), and if Direct3D holds
the device meanwhile, decoding waits with it.

## Decision

**The renderer says when, the session decides what**

- `Renderer::next_handover(now)` is the latest moment, from `now` on, at
  which a frame presented is still shown at the next refresh it can make.
  None where one moment is as good as another: a renderer that does not
  wait for the display, or whose system does not say when it refreshes.
  That is what a renderer says unless it says otherwise, as the null
  renderer does.
- The thread that presents waits until that moment, attending to the
  renderer every 10 ms meanwhile, and then takes the newest frame without
  waiting for one. A frame that is ready after the moment waits for the
  next, and is replaced if a newer one comes first. Where the renderer
  says None, the thread presents each frame as soon as it is ready, as
  before.
- The pacing lives in the renderer, which knows its display and how long
  it draws; the session keeps the loop and the slot, and learns of an
  instant, not of a display.

**How long before the refresh**

- As long as presenting a frame took at most over the last 8 frames,
  measured on the thread that presents, from the call until the frame is
  handed to the system, and 2 ms more: what the card still has to do once
  the processor is done, and how late a thread may wake. The 2 ms were
  set without measuring them on a card.
- At most a refresh. A frame handed over earlier would wait in the system
  for the one before it; and a `present` that waited for the display, as
  every one did before the refreshes were known, must not make the next
  ones be handed over ever earlier.
- A frame that misses its refresh is shown at the next one: a refresh
  later, which `screen` shows. Nothing waits behind it, since the next
  frame is only handed over a refresh later. The margin is not adapted to
  frames that missed: where the desktop composes the window, a frame
  reaches the screen a refresh after the one it was handed over for, and
  the program cannot tell that from a miss.

**The wait holds nothing**

- The thread waits for the moment with a sleep, which Rust makes with a
  timer of high resolution on Windows, and not on the device. When it
  presents, the frame before was handed over for an earlier refresh and
  the display has taken it, unless it missed that refresh: `Present` has
  nothing to wait for. So decoding is not kept waiting by the presenting
  thread, whether or not Direct3D holds the device in a `Present` that
  waits. Whether it held it before is to be seen on the
  laptop, by `decode` with the client of before and this one.

**Where nothing is said, nothing changes**: on Linux, with the null
renderer, before the statistics have timed two refreshes, and with
`--no-vsync`, which asks for each frame at once and gets it.

Not chosen:

- **A waitable swap chain.** SDL makes its swap chain without the flag
  that gives one, and a swap chain cannot gain it later.
- **Waiting for the refresh on the output** (`IDXGIOutput::WaitForVBlank`)
  and sleeping from there. It holds no device either, but says only that
  a refresh came, which the statistics already date, and would need the
  output the window is on.
- **Presenting a frame that comes after the moment at once**, in case it
  still makes the refresh. When it does not, it waits in the system and
  the next frame waits behind it: the state this step removes.
- **Pacing in the session.** It would have to learn of refreshes and of
  how long the renderer draws, which are the renderer's.

## Consequences

- Where the system says when the display refreshes, a frame waits from
  its decoding until it is handed over for less than a refresh, half of
  one on average, beyond the margin; and none waits behind another. A
  stream as fast as its display shows every frame at most a refresh and
  the margin after it is ready, and the time to the screen of that
  refresh, where it could take three refreshes.
- The wait until the handover is in `show`, which grows by about half a
  refresh; `screen` shrinks by what a frame waited for the one before.
  What a frame waits between being decoded and reaching the screen is
  `show` and `screen` together, and that is what this step is judged by.
- A thread that presents wakes once a refresh while no frame comes, where
  it woke every 10 ms.
- The tests check, without a display, when a frame is handed over for a
  refresh, given the refreshes and the drawings, and that the session
  hands over the newest frame at the moment the renderer names and not
  before, and a later frame at the next moment. Whether frames make their
  refresh on a real card, and what `show`, `screen` and `decode` read, is
  checked on the laptop.

# 0056. On the card without being asked

- Status: accepted
- Date: 2026-12-28
- Refines: 0031 (`--on-card`, and that nobody had looked at a real screen)

## Context

A host kept its screen on the graphics card only when started with
`--on-card` ([ADR 0031](0031-a-screen-that-stays-on-the-card.md)). KWin
offers no explicit synchronization, so a picture might have been read before
it was drawn to the end, and that can only be seen by eye.

On 2026-12-28 the user looked: a desktop of 2560x1440 on KDE 6.8 and an RTX
3060 Ti, watched from the laptop in full screen, with a video that played
and windows that were dragged. No part of the picture came late, and the
colours were right.

## Decision

- **The screen stays on the card wherever it can.** `--on-card` is gone.
- **`--through-memory` takes the other way.** What was looked at is one
  card, one driver and one desktop. On another a user has to have a way out
  that needs no other version of the program.
- Where the desktop lends nothing on the card, or its picture cannot be
  copied there, the host goes through memory by itself, as before.

## Consequences

- In the median busy second the host took 5.1 ms from capture to sending
  where it had taken 6.2 through memory a little before, and encoding took
  2.7 of them where it had taken 4.3. The two runs did not show the same
  picture, so these are signs and not a comparison; the measurements of ADR
  0031 are one.
- A script that starts a host with `--on-card` has to drop it.

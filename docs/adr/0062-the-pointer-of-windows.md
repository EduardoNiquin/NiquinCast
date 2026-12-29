# 0062. The pointer of Windows

- Status: accepted
- Date: 2026-12-28
- Refines: 0053 (what the pointer looks like and where it is, on Windows),
  0057 (what is made of a picture that did not change) and 0059 (which
  pointer that Windows does not show is held)

## Context

A client draws the pointer of its host where the hand is, with the looks it
has there, once the host tells it of them (ADR 0053). A Windows host left the
pointer out of the picture and said nothing: its client saw none.

The duplication of a display says with a picture, or between two of them,
where the pointer is and how it is drawn once that has changed. What follows
is from Microsoft's documentation, and where that is silent, from the source
of Sunshine, which streams from the same interface. The development machine
runs Linux: what is Windows' alone was checked by Clippy for Windows, and
not run.

## Decision

**The same news as on Linux**

- `PointerNews` says all of it: nothing in the protocol is new. What is told
  once, and what is told again, is decided in one place for both systems.
- Windows says where the upper left corner of the pointer is, and which pixel
  of it points. The client is told the place pointed at: the sum of both.
- A pointer that only moved comes without a date of a picture. It makes no
  frame, does not count for the pace of the frames, and is told at once.
- After a frame, the display is not looked at until the next one is due, and
  neither is the pointer: 16 ms at the most, and only while the screen
  changes. To look sooner, a display of 144 pictures a second would have its
  pictures taken when they are not wanted, or shown late.

**Three ways to draw a pointer, made into pixels**

| Windows' name | What it is | What is told |
|---|---|---|
| Colour | Colours with alpha | The same |
| Monochrome | One bit keeps what is under the pointer, another inverts it | Black, white, nothing; what inverts as below |
| Masked colour | A colour that covers, or one that inverts by its bits | The colour, or nothing where it has no bits; what inverts as below |

- **What inverts is black with a white edge** of a pixel, laid where the
  pointer shows nothing. The beam over a text is drawn that way, and no pixel
  laid over a picture can invert it. Black alone is lost on a dark editor and
  white alone on a page. With both it is seen over anything, and on a page,
  where it is mostly used, it looks as it does on Windows.
- A pointer of which nothing is opaque is not seen, as on Linux: programs
  hide it that way too.
- One that cannot be read keeps the looks it had. It is no reason to go
  without a picture.

**It is as large as it is in the picture, and stands upright**

- Windows draws a larger pointer on a display that is scaled, and hands out
  the one it draws. Its pixels are those of the display, and so of the
  picture. The client scales both alike.
- On a display that is turned, the picture is handed out as the display lies.
  The place and the looks of the pointer are not, by the source of Sunshine,
  which turns both to lay them over such a picture: they are those the user
  sees. The documentation says nothing of it. So nothing is turned here.

**A pointer that Windows does not show is not always hidden**

The host takes a pointer for held that is not seen 100 ms after its client
has moved it (ADR 0059). What Windows says of one that is not seen:

| Why | By the duplication | After a move |
|---|---|---|
| `ShowCursor` or `SetCursor(NULL)`, as games do | Not visible | The same: held |
| Blank looks | Visible, and blank | The same: held |
| On another display | Not visible | Seen |
| Hidden while somebody types or a film plays | Not visible | Seen |
| Hidden since the screen was touched | Not visible | Seen |
| **Drawn into the picture by Windows** | **Not visible** | **The same** |

- The rule holds for all but the last. `ClipCursor` keeps a pointer within
  bounds and `SetCursorPos` puts it back: neither hides it, and raw input
  changes nothing about it. A game that turns its view hides it as well.
- In the last case the client would catch the mouse of a user who sees the
  pointer in the picture. Windows draws it there when the card cannot.
- So when the duplication shows none, Windows itself is asked
  (`GetCursorInfo`). If it shows a pointer over this display, the picture has
  it, and the client is told of a pointer of one pixel that is not opaque, at
  its place. It draws nothing over the one in the picture, and nobody takes
  the pointer for held. The rule stays as it is, and so does the protocol.

**After a display is back, all is told again**

- What is known of the pointer goes with the duplication that said it. The
  first picture of the next one says whether there is a pointer, how it looks
  and where it is, also when that is as before.
- While the display is away nothing is said, so the client goes on with what
  it had. Were the pointer said to be unseen, a hand that moves over the lock
  screen would have it held.

## Consequences

- The pointer over a Windows host is where the hand is, and a client that
  only watches sees it.
- On a computer without a mouse Windows shows no pointer at all, by the
  documentation of `ShowCursor`. Its client sees none, and its mouse is
  caught with the first move. Whether injected input changes that is to be
  seen.
- A program that has not told Windows that it knows of scaled displays, as
  the host, may be told places in other units than pixels by
  `GetCursorInfo`. Only where a pointer is that shows nothing goes by them.
- A pointer drawn into the picture is as late as the picture, as on a Linux
  desktop that cannot leave it out.
- A mouse that somebody moves at the host may wake it as often as the mouse
  reports. How often Windows does so is not documented.
- One report says that Windows 10 since version 2004 leaves out some changes
  of the looks. A pointer keeps its old looks until the next change then.

**Ruled out**

- The looks by `GetCursorInfo` and `GetIconInfo` too: they would have to be
  asked for over and over, where the duplication says when they change and
  hands out what is drawn.
- A message that says that a pointer inverts, with its mask: only a client
  that draws the pointer itself could show it. The one at the hand is drawn
  by the system of the client.
- Another variant of the news for a pointer that is in the picture now and
  then: a new version of the protocol for what a clear pixel says.

## Trying it

On a Windows laptop with a build of the `package` job of CI, unlocked. A
client that may control the host needs `SendInput` (ADR 0061). Without it,
the client only watches, and the pointer of the host is drawn in its window
while somebody moves it at the host. `CAST_LOG=debug` has the host log each
change of looks, with its `kind`, size and hot spot.

Start `cast-host.exe`, and a client on another machine.

1. **Colour.** Move the pointer over the desktop, a link, and the edge of a
   window: arrow, hand and double arrow, at the right place and size. The
   point of the arrow and the finger are where a click goes. The busy ring
   (start a large program) turns.
2. **Monochrome.** Over the text of Notepad, the beam: black with a white
   edge, on a light and on a dark theme. If the log says another `kind`,
   choose the scheme "(None)" in the mouse settings (`main.cpl`, Pointers).
3. **Masked colour.** In Settings, Accessibility, Mouse pointer, choose the
   inverted one: it is black with a white edge all over. Note its `kind`.
   Choose the largest size there too: no more than 128 pixels, and it still
   points where a click goes.
4. **Still screen.** Leave the screen alone and move the pointer: the host's
   line of the second counts no more frames than with a hand that rests.
5. **Scale and turn.** At 150%, and with the display on its side and upside
   down in Settings: the arrow is upright, as large as at the host, and
   points at what it points at there. This is what no documentation says.
6. **Two displays.** Move it to the one that is not streamed: it is gone, and
   back when it comes back.
7. **Away and back.** Win+L and unlock; a question for an administrator; a
   change of resolution. After each the pointer is there, at the latest with
   the next move, and the mouse of the client is not caught.
8. **Hidden.** Type in Notepad with "Hide pointer while typing" on
   (`main.cpl`, Pointer Options): the pointer goes, and is back with a move.
   The same for a film in a browser in full screen.
9. **Drawn into the picture.** Turn on "Display pointer trails" in the same
   place, or the magnifier. If the pointer is in the picture then, the client
   shows it once and its mouse is not caught.
10. **Held**, with a client that controls the host. A game in the first
    person, in a window and in full screen: its view turns, and its menu
    gives the pointer back. In a browser, a page that asks for the pointer
    lock does the same.

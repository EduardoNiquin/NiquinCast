# 0053. A pointer that follows the hand at once

- Status: accepted; refined by 0059 (which pointer that is not to be seen a
  program holds), 0062 (the pointer of Windows) and 0083 (when the window is
  painted again for it)
- Date: 2026-12-28
- Refines: 0011 (the pointer is no part of the picture where the desktop can
  leave it out), 0021 (a pointer that moves is no change of the screen),
  0045 (what the listening thread leaves for the other), 0047 (whose pointer
  is seen over the picture) and 0049 (what the window is painted again for)

## Context

The pointer of the host was part of the picture, and the client hid its own
over it. So the user saw their hand as late as the stream: 19 to 50 ms on
the user's laptop. A pointer that moved over a still desktop also cost up to
60 frames a second, each with nothing else in it.

The client knows where the hand is before anybody else. What it lacks is
what the pointer looks like on the host: an arrow, the bar over a text, the
arrows at the edge of a window, or nothing.

## Decision

**The desktop leaves the pointer out of the picture and describes it**

- The portal is asked for the cursor mode `METADATA` where it says it has
  it, and for `EMBEDDED` otherwise. A host whose desktop has only the
  second goes on as before: it says nothing of the pointer, and the client
  hides its own.
- Each buffer of PipeWire then says where the pointer is
  (`SPA_META_Cursor`), and one after each change of its looks has its
  picture. Read in the source of KWin 6.8.4:
  - a pointer that moves over a still screen sends buffers without a
    picture, which are marked as spoiled (`SPA_CHUNK_FLAG_CORRUPTED`) and
    say the size of the picture they do not hold. Other desktops say a size
    of 0. Both were left out already, and now are read for the pointer
    first;
  - the picture is RGBA, its colours multiplied by alpha, of at most 256 by
    256 pixels. The room for it is fixed, and asked for exactly;
  - it says that there is no pointer in the same way when a program has
    hidden it and when it is on another display. So does this protocol;
  - a pointer that comes back with the looks it had does not say them again.
    The host remembers them.
- Of the buffers that wait, the newest with a picture is captured, and every
  one is read for the pointer: a shape that is missed is not said again.
- What a buffer says is read as bytes, with every length checked. The types
  of the bindings follow the offsets in it without looking.
- **The user is not asked again.** What KDE's portal remembers of an answer
  is the displays and not the cursor mode, and `xdg-desktop-portal` 1.22.2
  looks only at whether the desktop has the mode that is asked for. That is
  by their sources, and not tried.

**It travels as news beside the frames**

- `Captured::Pointer`: the host is woken by it, sends it at once, and goes
  on waiting for a frame. It neither starts nor puts off a picture that is
  sent again because the screen stands still.
- Four things are said of it, all reliable: that there is none to be seen,
  what it looks like, where it is, and that it follows the client again.
- A shape is at most 128 pixels a side, 64 KiB, with colours that are not
  multiplied by alpha, as SDL wants them. A larger one is shrunk by the
  host. The client takes reliable messages of up to 96 KiB for it.
- A shape has a number below 64, under which the client keeps it. The host
  decides which number is used again: that of the shape that was not seen
  for longest. The two cursors of KDE that move have 23 steps each, and
  both fit beside the rest.

**A client that controls its host is not told where its own hand is**

- The thread that listens remembers the places it was asked for in the last
  second, before it moves the pointer. A pointer that is seen within 2
  units of one of them was moved there by the client, and is not told.
- Anywhere else, something else has moved it: somebody at the host, or a
  program. From then on every place is told, until the client moves it.
- Then the host says once that it follows the client again. The client
  cannot conclude that by itself: a place that was sent before the host
  heard of its last move may arrive after it, and the pointer would be
  drawn there, and that of the hand hidden, until the hand moved again.
- Once a client no longer controls the host, it is told where the pointer is.

**Over the picture, there is one pointer**

| | The client moves it | Something else does, or the client only watches |
|---|---|---|
| Seen on the host | The system's own pointer, with the shape of the host's | Drawn over the picture where the host says |
| Not seen on the host | None | None |
| Part of the picture | None: the picture has it | None but that in the picture |

- A client that only watches keeps its own arrow too: it points at the
  window, and moves nothing.
- The system's pointer is made with `SDL_CreateColorCursor`, and costs the
  window no frame.
- **Its size** is that of the picture: a desktop of 2560x1440 on a display
  of 1920x1080 is shown at three quarters, and so is a pointer of 24
  pixels, at 18. It is never less than half its size on the host, so that it
  can be found in a small window over a large desktop, and never more than
  128 pixels a side. Windows takes any size up to 256 the way SDL makes a
  cursor, by the source of SDL 3.4.22. Shapes are averaged over the area
  each pixel covers, weighted by alpha.
- A pointer that is drawn waits up to 20 ms for a frame to be drawn with.
  Then the window is painted again without one, which is not counted.

## Consequences

- The pointer is where the hand is, whatever the stream takes. What the
  host does about it, such as a window that is dragged, is as late as
  before, and is now seen to trail behind the pointer.
- A pointer that moves over a still screen costs no frame: nothing for a
  client that moves it, and 5 bytes for each place otherwise.
- KWin sends nothing for a change of looks alone: it comes with the next
  move or the next picture. A program that changes the pointer under a hand
  that rests, and nothing else on the screen, is seen to do so late.
- On Wayland a client's cursor is measured in units of the desktop. On a
  display scaled by a fraction it is a little soft.
- A desktop that lends no room for the pointer after saying it has the mode
  leaves the client without one, and the host says so in its log. None is
  known to.
- Motion for games is still to come: a pointer that a program hides or
  holds. That it is hidden now reaches the client. That it is held is seen
  as a pointer that something else moves back.
- Ruled out:
  - a client that shows its own arrow over a picture that has a pointer:
    two are seen, one behind the other;
  - telling the client every place and leaving it to see which are its own:
    each would come back to it a round trip late;
  - the system's pointer moved to where something else has moved that of the
    host: it is the user's, on their machine;
  - the types of `pipewire-rs` for the picture of the pointer, which read
    past what was lent when a desktop says so.

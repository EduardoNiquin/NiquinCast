# 0057. The screen of Windows

- Status: accepted; refined by 0061 (what the region is for, and that it
  follows the display), 0062 (the pointer beside the picture), 0076 (a card
  that is lost ends the capture, and another is opened), 0079 (which display
  it is) and 0084 (a second thread takes pictures while the first encodes)
- Date: 2026-12-28
- Refines: 0011 (screen capture, on Windows), 0017 (a picture on the card of
  Windows, made by a capturer), 0031 (a screen that stays on the card, there)

## Context

A Windows host had a test pattern to stream and no screen. Windows offers a
program two ways to its picture: Windows Graphics Capture, the newer one, and
the duplication of a display by DXGI, which remote desktops have used since
Windows 8. The roadmap named the first.

An encoder on Windows takes pictures as `cast_frame::GpuPicture` has them
there: a slice of NV12 textures of Direct3D 11. Both ways hand out BGRA.

What follows is from Microsoft's documentation and from the sources of
programs that do the same. The development machine runs Linux: the code was
compiled for Windows and checked by Clippy, and not run there.

## Decision

**DXGI's duplication of the display**

| | Duplication | Windows Graphics Capture |
|---|---|---|
| Border around the screen | None | Yellow. To leave it out takes the consent of the user and a capability that only the manifest of a package declares |
| Permission | None | Windows 11 has settings that keep programs from capturing, and from leaving the border out. Whom they reach besides packaged programs is not said |
| Pointer | Apart from the picture, where the card draws it | Left out when asked |
| Frames | When the screen changes; the newest alone, however long it was not asked for | When the screen changes, in a pool of buffers that has to be emptied |
| Date of a frame | By the performance counter, when the desktop was drawn | The same |
| Lock screen, questions for an administrator | For a program that runs as the system | No way is documented |
| Shape of the interface | A call that waits, with a time limit: `next_frame` | Events, on threads of its own |
| Cards | The card the display is on | Any |

- Nothing has to be allowed or packaged first, and a border around a screen
  that is streamed all day is no detail.
- `next_frame` asks Windows itself. No thread, queue or slot stands between
  the desktop and the encoder.
- Unattended access (M6) needs the lock screen, and only this way leads there.
- The price is the last line. A display on one card and an encoder on
  another, as in a laptop with two, meet in memory.

**A display that goes away stands still**

- Windows ends a duplication when the display changes its mode, is unplugged,
  is taken by a program in full screen, or shows the lock screen, and then
  refuses a new one for as long as that lasts. The capturer asks at once, and
  then every 100 ms, and says meanwhile that there is no frame. A new
  duplication begins with the whole picture, in whatever size it is by then,
  as a stream of PipeWire does when its size changes.
- Every failure is taken for that, except that the card itself is gone, which
  ends the capture. The documentation lists some answers and says that there
  are others.
- A capture does not start while the display is away: the host says so when
  it starts, and to a client that connects.

**What a frame is**

- With the encoder's device, when the display is on that card, the video
  processor of Direct3D 11 turns each picture into an NV12 texture of the
  capturer's own, in BT.601 and limited range as `docs/protocol.md` says, with
  the driver's own improvements switched off. Each texture is an array of one
  slice, may be written to by a video processor
  (`D3D11_BIND_RENDER_TARGET`), and goes back to a pool when its frame goes.
- Otherwise, and when the card has no such processor or a picture fails,
  frames come in memory, in BGRX.
- `keep_to_memory` has the display duplicated anew, so that the picture comes
  in memory also when the screen stands still.
- Windows hands out the picture of a turned display as it lies. It is turned
  upright, on the card or in memory.
- A frame is dated when the desktop was drawn. The first one after a
  duplication starts is dated when it is taken: its own date may be from long
  ago.
- At most 63 frames a second are taken: the 60 a screen is asked for and a
  twentieth more. At 60 to the hair, a display of 60.01 would have each frame
  wait a little longer than the one before, up to a whole refresh.

**The region is in pixels of the display**

- It is read from the settings of the display (`EnumDisplaySettingsEx`),
  which are in pixels whatever the scale. The coordinates of DXGI depend on
  whether the program told Windows that it knows of scaled displays.

## Consequences

- While `AcquireNextFrame` waits, Direct3D holds the lock of the device, as a
  comment in the source of Sunshine says; Microsoft's documentation does not
  mention it. The host waits for a picture only between two frames, so it
  holds up an encoder only if that has work left after it handed a frame
  over. The roadmap has the check.
- The pointer is part of the picture where Windows draws it into the desktop
  and not the card over it. The documentation has it so; when it happens on
  the laptop is to be seen.
- WARP, the card Windows draws with in software, has no video processor: a
  device on it answers `E_NOINTERFACE` when asked for `ID3D11VideoDevice`, by
  the documentation of that interface. CI cannot check the colours of the
  conversion. On WARP the tests check a picture through memory, turned and
  not, and that one meant for the card falls back to memory. The colours are
  checked by ignored tests on a real card.
- What needs nothing of Windows is built and tested on every system: when a
  frame is due and how it is dated, how a picture is turned, and how a display
  is followed that goes away and comes back.
- Every failure names the call and its `HRESULT`.

**Ruled out**

- Shaders of our own for NV12, which WARP could run. They would be one more
  thing to keep, and take time on the part of the card that draws the
  desktop, where the video processor may be apart from it.
- `DuplicateOutput1`, which hands out the format a program in full screen
  draws in, without converting it: it wants a program that knows of scaled
  displays, and other formats bring HDR, which nothing here handles.

## Trying it

On the laptop, unlocked, with `cast-host.exe` and `cast-client.exe` of the
`package` job of CI. The host listens on the laptop alone unless it is told
otherwise. `CAST_LOG=debug` shows each time a display is asked for.

1. `cast-host.exe`. It says "the screen is captured", with the size of the
   display in pixels whatever its scale, and `place=Memory` until there is
   an encoder for the laptop's card. No border appears, and nobody is asked.
2. `cast-client.exe 127.0.0.1:47800 --fingerprint <fingerprint> --no-window`,
   with a video playing. Without an encoder the stream is uncompressed, some
   4 Gbit/s at 1080p, so frames are skipped: what counts is `capture` in the
   host's line of the second, in milliseconds. Write it down.
3. The same client with its window, on a second display or from another
   machine: the picture is whole and upright, its colours are right, and
   the pointer is not in it. If the pointer is, note over which program and
   with which pointer.
4. With the client watching: Win+L, wait, unlock. Ask for an administrator
   and answer. Change the resolution, and back. Turn the display on its side
   in Settings, and back. Unplug and plug in an external display that is the
   primary one. Play a video in full screen. Each time the picture stops at
   the most, comes back within a moment, in the new size, and the host does
   not end. The log says "the display shows something else" with the call
   that failed and its number.
5. Leave the screen alone: the host's processor time goes to nearly nothing.
6. Once there is an encoder that takes pictures on the card: the host says
   `place=Card`. Compare the colours with `--through-memory`, which must look
   the same, and `capture` and `encode` of both.

Where the project can be built, with a card and an unlocked desktop:
`cargo test -p cast-capture --features dxgi -- --ignored`.

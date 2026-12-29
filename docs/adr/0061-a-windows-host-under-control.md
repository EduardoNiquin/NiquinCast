# 0061. A Windows host under control: SendInput

- Status: accepted
- Date: 2026-12-28
- Refines: 0046 (the injector of Windows), 0047 (which part of the desktop a
  place is on, while that changes), 0048 (who repeats a key, and what is let
  go of), 0057 (what the region of a display is for) and 0059 (what becomes
  of motion on Windows)

## Context

A client controls a Linux host through libei. A Windows host streamed its
screen and could only be watched. Windows takes input from any program of the
user through `SendInput`, without asking anybody and without a driver.

What follows is from Microsoft's documentation and from the sources of
Chromium and Sunshine, which do the same. The development machine runs Linux:
the code was checked for Windows by the compiler and Clippy, and not run
there.

## Decision

**A backend with little of Windows in it**

- `sendinput` in `cast-input` fulfils the contract that libei does. Which
  scan code a key has, where a point is on the desktop, what is held and when
  a key repeats know no system and are tested on all of them. One file calls
  Windows: it makes an `INPUT` of an event, and asks for a few numbers.

**Places are pixels of the whole desktop**

- `SendInput` with `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` takes
  shares of the smallest rectangle that holds every display, in 65,536 parts
  a side. The region of a capture is in pixels, from the corner of the
  primary display (ADR 0057). The rectangle is asked of `GetSystemMetrics`
  (`SM_XVIRTUALSCREEN` and the three after it), which count from the same
  corner.
- **They only agree in pixels.** To a program that has not said that it knows
  of scaled displays, Windows says every size as if there were no scale: a
  display of 1920x1080 at 150% is 1280x720. With one display the shares come
  out the same. With two of different scales the rectangle has another shape,
  and the pointer lands beside the mark. `DesktopCoordinates` of DXGI, the
  size and corner of a display, change with it in the same way; the settings
  of a display, which the region is read from, do not.
- **So the thread says that it knows, for the length of each call**
  (`SetThreadDpiAwarenessContext`, per monitor, version 2). Said for the whole
  program it would have to come before anything else that asks for a size, and
  would bind whatever that program links. This needs Windows 10, version 1703.
- **The rectangle is asked for with each place**, so nobody has to be told
  that a display was added or moved.
- **Shares are rounded up**, as those of the protocol are (ADR 0047): Windows
  rounds down to a pixel, and an edge between two would fall into the one
  before. The test goes through every pixel of desktops up to 15,360 wide, by
  the 65,536 parts that Chromium counts in and by the 65,535 of the
  documentation. Zero is never said: Chromium notes that Windows does not move
  the pointer there since late 2017.

**The region follows the display**

- The host reads `Capturer::region` after each wait for a frame, and leaves
  it for the thread that moves the pointer. The contract of a source stays as
  it was: it always said what is shown now, and was asked once.
- The capturer of Windows learns of another size when it duplicates the
  display anew, before it has a picture of it. So the pointer goes by the new
  size from about the first picture that shows it. A place that was on its way
  by then is a share of the picture, and lands in the same part of the new one.
- A source that cannot say goes on with what it said before. That of Linux
  says what the portal told it when the stream began.

**Motion goes to Windows as a mouse would say it**

- `MOUSEEVENTF_MOVE` takes whole counts; what is less is kept for the next.
- A game that reads **raw input** gets those counts, as the client's mouse
  counted them. That is what motion is for (ADR 0059).
- **The pointer**, and a game that goes by how far the pointer gets, have it
  multiplied by the speed that the user of the host has set, and accelerated
  if they have that on: what a mouse plugged into the host would do there.
- Motion is only sent while a program holds the pointer, so on the desktop
  the pointer goes where the hand is, by places, which nothing accelerates.
- Not chosen: taking the acceleration out beforehand, which a game with raw
  input would then get turned around; and switching it off while a client is
  there, which changes a setting of the user and leaves it changed after a
  crash.

**Keys by their scan code**

- The table is Microsoft's own, of HID usages and codes of the first set, and
  was compared with it row by row. The layout is that of the program that is
  typed into. An extended key has the flag that stands for 0xE0. The keys of
  the volume are on another page there, and are on this one for SDL.
- **Pause** has 0xE1 before its code, which `SendInput` cannot say; its code
  alone is Num Lock. It goes by its name, `VK_PAUSE`. With control held a
  keyboard says another code, which is Break, and so does this.
- **Print Screen** is 0xE037. With Alt a keyboard says another code, 0x54, for
  what should be the same key: that it is, is to be tried.

**The host repeats a key that is held**

- On a Wayland desktop the desktop repeats it (ADR 0048). On Windows the
  keyboard does, and what a program holds down is said once. Sunshine repeats
  by itself for that reason. So a thread of the backend says the key that went
  down last again, after the delay and at the rate that the user has set for
  their keyboard.

**Buttons by what they are for**

- `SendInput` presses buttons by where they are, before Windows swaps them for
  a left-handed user. The client sends what the button is for, so the two are
  swapped once more, as Chromium does. What went down is what comes up, also
  when the setting changes in between.

**What Windows refuses is left out, and what is held is not forgotten**

- Windows takes nothing for a window of a program with more rights than the
  host (UIPI), and nothing while it asks for an administrator or is locked.
  `SendInput` then answers that it took no event. The host says so in its log
  once for each client, and goes on. It never ends the control: the next
  window may take everything.
- **A button or a key that comes up meanwhile is still down for Windows.** It
  is let go of again every 100 ms, and before anything else that is done,
  until Windows takes it. When the client has left, the thread stays until
  then, and the user at the host does not find a key stuck.
- What was refused going down is not held, and not done later.

**Gamepads are not part of this.** They take a driver on Windows. The host
says when it starts that there are none.

## Consequences

- A host on Windows that is told `--allow-control` lets its client do what its
  user could, and nobody on the machine is asked first, as somebody is on
  Linux: `--allow-control` is the consent.
- A client cannot answer the question for an administrator, nor unlock the
  machine, nor use a window such as the Task Manager or an installer, unless
  the host was started as an administrator, which gives it the last of the
  three. The rest needs a program that runs as the system, with unattended
  access (M6).
- **UIPI may go unnoticed.** Microsoft says that neither the answer nor the
  error of `SendInput` tells that UIPI was the reason. Where Windows says that
  it took an event and drops it, the host cannot know, and a key that came up
  so may stay down until it is pressed again.
- A key that was let go of late may let go of the same key held by the next
  client, if that presses it within 100 ms of Windows taking input again.
- Ctrl+Alt+Delete does nothing: Windows keeps it for a real keyboard. Others
  report the same of Win+L; it was not looked at.
- What turns less than a notch is passed on as it is. A program that knows
  only whole notches may leave it out, as with any touchpad.
- Motion is never asked for until the host finds out that a program holds the
  pointer, which takes a source that says what becomes of the pointer. The one
  of Windows does not yet (ADR 0057). A game that holds the pointer gets
  places until then.
- The classic console of Windows stops a program whose window is clicked in, until a
  key is pressed there. A client that clicks into the host's own window stops
  the stream; Escape in that window goes on with it.

**Ruled out**

- A driver of a mouse and a keyboard, which would reach every window: it has
  to be signed and installed.
- Letters instead of keys (`KEYEVENTF_UNICODE`): shortcuts and games go by
  keys, and the host would need to know the client's layout.

## Trying it

On the laptop, with `cast-host.exe` of the `package` job of CI, and a client on
another machine that reaches it. On one machine alone the client would show its
own window in itself. The client says its fingerprint when it starts. Until the
host says what its pointer looks like, the client shows none over the picture:
look at the laptop to see where it is.

1. `cast-host.exe --listen 0.0.0.0:47800 --allow-control <fingerprint>`, not as
   an administrator, with UDP port 47800 let through its firewall. Nobody is
   asked. It warns once that there are no gamepads.
2. **One display, at 100%.** Connect. Point at the four corners of the picture
   and at the close button of a window in full size: the pointer of the host
   has to be under the hand, to the pixel. Click, double-click, drag a window,
   use the right button, turn the wheel both ways, and go back in a browser
   with the button on the side of the mouse.
3. **Scaled.** Settings, System, Display: 150%. The same again, without
   starting anything anew, and once more with the host started anew.
4. **Changed while it is streamed.** Another resolution, then the display
   turned on its side, then both back. After each the pointer is under the
   hand as soon as the picture shows the change. The host's log says "what the
   client controls has another size or place".
5. **Two displays of different scales**, the second to the left of the primary
   one, then above it: the same corners. Make the other one the primary
   display while it is streamed: the picture and the pointer change over
   together.
6. **Keys**, in Notepad and in full screen: letters with the host's layout,
   AltGr, the arrows with Shift, the keypad with Num Lock on and off, Print
   Screen, Alt+Print Screen, the Windows key, Alt+Tab. In a console,
   `ping -t 127.0.0.1` with Ctrl+Pause, which prints its statistics, and Pause
   alone, which stops it until another key.
7. **A key that is held**: Backspace in a long text repeats as fast as on the
   laptop's own keyboard, and stops when it comes up.
8. **Swapped buttons**: make the right button the primary one in Settings. The
   client's left button still selects.
9. **What is refused**: open the Task Manager as an administrator and click in
   it: nothing happens, and the log says so once, or not at all; note which.
   Right-click a program, "Run as administrator", with Enter: answer at the
   laptop, close the program at the laptop, and type in Notepad: no key is
   stuck. Lock the laptop with a key held at the client, let go of it, unlock
   at the laptop, and type there.
10. **Let go of**: hold Shift at the client and end the client by its process.
    Within two seconds Shift is up at the laptop.

Where the project can be built, with a text window at that place:
`CAST_POINTER_TO=100,200 cargo test -p cast-input --features sendinput -- --ignored`.
It clicks there, turns the wheel and holds the key of `a` for a second.

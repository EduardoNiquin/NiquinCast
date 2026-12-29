# 0048. Buttons, the wheel and the keyboard

- Status: accepted; refined by 0054 (gamepads in the same queue, which rest
  by the same rules), 0059 (what the mouse does while a program holds the
  pointer) and 0061 (a host that repeats a held key itself, on Windows)
- Date: 2026-12-28
- Refines: 0008 (what a client can leave behind on a host), 0010 (what the
  third thread of a client sends), 0045 (what else the listening thread
  does itself), 0046 (more than one device, asked
  for together), 0047 (what travels, and through what) and 0049 (which keys
  stay with the client, and Alt+F4)

## Context

The pointer of a host follows that of its client
([ADR 0047](0047-the-pointer-end-to-end.md)) through a slot of the newest
place. A click, a turn of the wheel or a key cannot go through a slot: none
may be left out, and each means something else in another order. And a key
that went down and never comes up is worse than one that was lost: it
repeats until somebody presses it on the host.

## Decision

**What travels**

- **One stream of what the user did, in order** (`cast_frame::Input`): the
  renderer hands it out (`Renderer::input`), the client sends it and the
  host does it. A click is told with the place it was made at.
- **A key is its place on the keyboard**, as a USB HID usage, and not the
  letter it writes. The layout is the host's, and so are the locks. Each
  backend has a table from there to what its system calls the key; one its
  system does not have is left out. The table for Linux is that of its
  kernel, without the power key, which is for the machine it is on.
- **The wheel in parts of a notch**, 120 to one, on both axes. SDL says
  notches with fractions, of a touchpad too, and libei takes such parts as
  a wheel (`scroll_discrete`): a notch at the client is one at the host, and
  what is less than a part counts with the next turn. Smooth distances in
  pixels (`scroll`) were not chosen: SDL does not say which device turned,
  and would need a guess of how many pixels a notch is.
- **The direction is the one the client's system gives it.** For a user who
  scrolls the other way around, SDL says that the numbers are flipped, and
  they are so already. Turning them back would take from the user what they
  chose, and Windows does not even say.
- **What the system repeats is not sent.** The desktop of the host repeats
  what is held.
- This is protocol 11.

**Nothing is left out, and nothing grows without end**

- The slot of the client becomes a queue. Places that follow one another
  with nothing between them are still one, the newest.
- It holds 1,024. When more would wait, the connection has taken nothing for
  a second or more: all of it is given up, and the host is told to let go
  of everything instead. Typed out long after, it would do harm.

**Nothing stays down by itself**

- `Let go` says that the user holds nothing any more: the window lost the
  focus. The client need not keep count of what is down.
- **The host keeps count.** It presses nothing twice, lets go of nothing
  that is up, and lets go of what is down when the client leaves, is lost,
  breaks the protocol or is not served any more, whichever way its thread
  ends. It holds no more than the buttons and keys there are.
- **A client that is silent for 1.5 seconds while it holds something down
  is let go of.** The transport takes 5 seconds to say that a client is
  gone, and a Backspace that repeats for so long erases a paragraph. A
  client asks for the time every half a second, so silence says enough. It
  goes on being served if it comes back.
- A desktop that does not read is told nothing new, as before, but what is
  let go of is always sent. What is let go of while there is no device for
  it is made up for on the next one: KDE, by its source, goes on holding a
  button when it puts one device in the place of another.

**The desktop is asked for both at once**

- Pointer and keyboard are one question. An answer about less is never
  taken: when it was remembered, from before there was a keyboard, the user
  is asked again, and otherwise it is a no. KDE's portal compares what is
  asked with what was answered and asks again by itself; its source says so.
- The desktop may offer them as one device or several, as KDE does, and hold
  each back on its own. An action goes to the first that is for it.

**What the window makes of the mouse**

- A click or a turn of the wheel beside the picture is not told. What is
  dragged past an edge goes along it, as at the edge of a screen, so that a
  scroll bar does not get stuck when the hand slips off it.
- No key pressed with Ctrl, Alt and Shift held goes to the host, whether it
  asks the client for something or not, and neither does its release. The
  three themselves do, for what the mouse does with them.
- In full screen, over a host it controls, Alt+F4 is for the host, as the
  other keys of the system are there. SDL closed the client for it.

## Consequences

- Tests play the whole way without a desktop: SDL's window in memory, the
  loopback, and a desktop at the other end of a pair of sockets. That KDE
  does what it is told, with the direction of the wheel and the side
  buttons, is known from its source and still has to be tried by hand.
- The keys that a system keeps for itself reach the host in full screen
  alone, and Ctrl+Alt+Delete never does.
- Keys that are not on the HID page of keyboards, as play and pause, are not
  sent. Volume is.
- A key that is held through a gap in the connection of 1.5 seconds comes
  up, and has to be pressed again.
- A client may do on the host whatever its user could. That is what
  `--allow-control` grants.

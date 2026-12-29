# 0059. A pointer that a program holds: motion instead of places

- Status: accepted; refined by 0061 (what becomes of motion on Windows) and
  0062 (which pointer is not to be seen on Windows)
- Date: 2026-12-28
- Refines: 0046 (the devices that are asked of the desktop), 0047 (what is
  merged on its way to the host), 0048 (what the mouse does in the window)
  and 0053 (a pointer that is not to be seen)

## Context

A client tells its host where in the picture the user points. A game that
turns its view with the mouse has no use for a place: it hides the pointer,
has the desktop keep it where it is, and wants to know how far the hand has
gone. With places its view did not turn at all, and the hand ran into the
edge of the picture.

So the client has to change over to motion when a program holds the pointer,
and back when it no longer does, without the user doing anything. Nothing
tells the host when that is:

- KWin says in the stream of its screen that there is no pointer. It says the
  same when a program has hidden it and when it is on another display
  (ADR 0053). Where the pointer was last says little: a game may start with
  it at an edge.
- libei and the portal say nothing of a pointer that a program holds.

Read in the source of KWin 6.8.4, and seen on one that draws to memory, with
a window of SDL on it that holds the pointer, of what becomes of what we
inject then:

- a pointer that is locked does not move, wherever it is told to go;
- a place carries no motion: the program under the pointer is told of none;
- a motion reaches the program, whether the pointer is locked or not. What
  arrives over libei is told to it as both the accelerated and the plain
  motion: **the desktop does not accelerate it**. 100 motions of 400 in a
  row arrived as 40,000, and one of 0.25 as 0.25;
- once a program lets go, it may have the pointer put somewhere else.

## Decision

**A move tells**

- When the pointer is not to be seen, the host waits for its client to move
  it to a place in the picture. One on another display is seen there at
  once, and so is one that a player of films hides until it moves. One that
  is still not seen 100 ms after the first such move is held.
- A hand that rests over a film changes nothing, and neither does a pointer
  that is hidden while somebody types.
- A client that only watches moves nothing, so its host never finds that
  out for it, and says no more than that the pointer is not to be seen.
- There is no chord and no option to change over by hand: what the host goes
  by is what the desktop did, and not what it says.

**Motion takes the place of places until the pointer is seen**

- The host says *held* once. The client then sends how far the mouse is
  moved, and no places, until the host says a place again, which it does as
  soon as the pointer is seen, whoever has put it there.
- If the host was wrong, and the program would have shown the pointer a
  little later, nothing is lost: motion moves the pointer as well, from where
  the hand had it, it is seen, and the client is told where.
- Motion is in 1/256 of what the mouse counts, before any system has
  accelerated it: what a program on the host is told of a mouse of its own.
  Wayland counts in the same parts. What is less than one is kept for the
  next. The size of the picture has no part in it.
- It travels in the one stream of what the user does, in order with buttons
  and keys. Motions that wait with nothing between them are added up, and
  none waits for a frame.

**The window holds the mouse**

- It is SDL's relative mode: the pointer of the client is hidden and stays
  in the window. SDL gives the plain motion on Windows (raw input) and on
  Wayland, unless told otherwise.
- Only a hand that is over the picture is caught. One that has left it by
  the time the host says so is left alone until it is back.
- **When the pointer is given back**, the client puts its own where the
  host has its own, and the hand goes on from there. Not in a window without
  the focus: its user is elsewhere, and so is their pointer.
- **A button** that is held across the change, either way, stays down. It
  is told without a place while the mouse is held.
- **When the window loses the focus**, SDL lets go of the mouse, and holds it
  again once the focus is back. The host is told to let go of what is down,
  as before.
- **The way out** is the one there was: in a window, Alt+Tab and the like
  belong to the client's system. In full screen they go to the host, and
  Ctrl+Alt+Shift+F leaves it first. Ctrl+Alt+Shift+Q closes the client.
- When the control ends, the window lets go.

**The host moves by a device of its own**

- libei has one capability for places and another for motion. KWin gives both
  for the consent to the pointer that is asked for already, so its user has
  nothing new to agree to.
- It offers them as two devices, each with buttons and a wheel, and keeps
  track of what is down on each. A button that is let go of on the other one
  stays down. So buttons and the wheel go to the one that takes places,
  always, and the other is for motion alone.

## Consequences

- A game is played as with a mouse at the host. How late its view turns is
  how late the picture is.
- The first 100 ms and a round trip of the first move in a game do not turn
  its view. The same goes for each time it takes the pointer back, as after
  a menu.
- A few motions are on their way when the pointer is given back, for about
  a round trip. The host's pointer goes on by them, and jumps back to the
  hand with its next move.
- A program that hides the pointer without holding it, and has another
  display beside it, lets the pointer go there, as it would with a mouse at
  the host. It comes back the same way.
- On a desktop that only draws its pointer into the picture nobody is told
  that it is hidden, and a game gets places as before.
- A program that holds a pointer it goes on showing is not found out: the
  client's own goes on over the picture. None is known to do that.
- A pointer that is not to be seen is at no place now, in what a capture
  source says. One that is seen again is told with its place, also when that
  is the one it had.
- Ruled out:
  - motion whenever the pointer is hidden, as other programs of this kind
    have it: the window would catch the mouse of a user who watches a film
    or types;
  - the last place against the edge of the screen: it guesses, and is wrong
    for a game that starts with the pointer at an edge, and for a pointer
    that left the display faster than it was told;
  - sending motion beside places all the time: a program that shows the
    pointer would be moved twice;
  - keeping the pointer on the display by putting it back after each motion:
    a game that does not hold it would see it move back and forth.

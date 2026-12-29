# 0054. Gamepads

- Status: accepted; refined by 0071 (an installer puts the rule for `uinput`
  in its place)
- Date: 2026-12-28
- Refines: 0008 (what a client can make a host create), 0010 (what the
  third thread of a client sends), 0046 (`uinput` again, for what a desktop
  has no part in), 0047 (what a host tells a client that controls it) and
  0048 (what the queue merges, and what is let go of)

## Context

A client that controls its host points, clicks and types
([ADR 0048](0048-buttons-the-wheel-and-the-keyboard.md)). A gamepad in the
hands of its user was not told. It differs from a keyboard in three things:
most of what it says is where something is and not what was done, there may
be several and they come and go, and games answer it, by having it rumble.

The desktop's portal and libei, which take the pointer and the keyboard, know
no gamepads. Games on Linux read them from the devices of the kernel.

## Decision

**What travels**

- **Every gamepad as one of the Xbox 360**: two sticks, two triggers and
  fifteen buttons, by their place. SDL maps what is plugged into the client
  to that, and it is what every game knows. Sticks travel over the 16 bits
  SDL gives them and triggers over the 8 that such a gamepad has. Nothing is
  taken for a dead zone. Paddles, touchpads and motion sensors have no place
  on it, and are not sent.
- **How it is held as a whole**, each time that changes (`Pad`), instead of
  what changed. A state can be said twice, or put right by the next one, and
  needs no count of what went before. The first one plugs the gamepad in, and
  `Pad gone` takes it out.
- **Four at most**, by the number of their slot. A fifth takes the slot of
  the first that leaves.
- **How strongly each is to rumble** (`Rumble`), from the host, when it
  changes, and again every second while it goes on. The client lets a gamepad
  rest two seconds after it was last told: one must not go on by itself in
  the hands of a user whose host is gone.
- This is protocol 14.

**The queue of the client keeps what it promised**

- A state replaces one that waits for the same gamepad if the same buttons
  are down in both: of the sticks only the newest place counts, and a button
  that goes down and up is told as both, however slow the connection.
- Gamepads and the pointer move past each other in the queue, or two that
  move at once would fill it. Nothing moves past a key, a button of the
  mouse, the wheel or `Let go`.
- When the queue is given up because too much waits, the newest state of each
  gamepad is kept behind the `Let go`. It is not late, it is how they are
  held; and without it a host would never hear of one plugged in meanwhile.

**They rest by the rules of the keys**

- `Let go` covers them: they stay plugged in with nothing held. So a window
  that loses the focus, and a client that is silent for 1.5 seconds, have
  them rest. When the window has the focus again it tells what is held by
  then. A gamepad of a window without the focus does not rumble either.
- They are unplugged when the control ends in any way, and by the kernel if
  the host's program is killed.

**The host makes them with `uinput`**, whose faults for a pointer
([ADR 0046](0046-moving-the-pointer-on-linux.md)) do not count here: a
gamepad points at no place of the desktop.

- **It looks like a wired gamepad of the Xbox 360**, with the numbers, the
  name, the axes and their ranges that the kernel's own driver for it gives.
  SDL finds it in its database.
- **A contract of its own** (`Gamepads`) beside `Injector`. They need no
  portal and nobody's leave, no part of the picture, and no desktop can take
  them back: what an injector says of its errors would not be true of them.
- **The right over `/dev/uinput`** is the machine's to give. The rule in
  `packaging/linux/` gives it to the user who sits at it, as those of Steam
  and KDE Connect do. Without it a host says so once, when it starts, and
  goes on without gamepads. Whoever has that right can make up keyboards too:
  any program of that user can then type.
- **A client may be given four, and one a second in each place.** Each one
  makes the whole system look for what was plugged in.

**No game waits for the network**

- A game that uploads an effect, or erases one, waits in the kernel until
  whoever made the device answers. Each gamepad has a thread that does
  nothing else, and it takes note of what it is told.
- That thread also plays the effects: when each starts, how often and how
  long. The client is told only how strongly the motors turn.
- Only `FF_RUMBLE` is offered. The kernel turns other effects away, and games
  that find nothing else use this one.
- The thread that streams tells the client, between two frames: up to a frame
  later in a game, and up to 50 ms on a screen that stands still. A knock that
  is over before it could be told is told all the same, and then its end.

**`evdev`** makes the devices, a crate that is looked after. It has the
calls for force feedback, which it answers even where our code returns
early, and it keeps `unsafe` out of ours. `input-linux` depends on less, and
leaves the answering to its caller. The calls themselves would be a dozen
unsafe functions to write and keep.

## Consequences

- Measured on 2026-12-28 on one machine, with a gamepad that SDL makes up, a
  window in memory, both pipelines over the loopback, and a program that
  reads the host's gamepad as a game does: a button that goes down or up
  reaches the program in 1.1 ms in the median of 400, and in 3.9 at the
  most. A rumble it starts reaches the client's gamepad in 7.9 ms in the
  median of 20, and in 16.3 at the most, with a host that looks what there
  is to say every 16 ms. The network comes on top of both.
- A client whose window opens looks for gamepads, which took 0.14 seconds on
  that machine. Looking at them afterwards costs each round 3 µs.
- **Client and host on one machine find each other's gamepads.** The one the
  host makes is a gamepad like any other to the client, which tells it to the
  host again. It ends at four.
- The host has no gamepads on Windows, which has no such door in its kernel:
  that takes a driver, and is for M4.
- A game on the host sees a gamepad of the Xbox 360 whatever the user holds,
  and shows them its letters.

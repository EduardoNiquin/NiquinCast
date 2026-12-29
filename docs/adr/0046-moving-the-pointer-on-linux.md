# 0046. Moving the pointer on Linux

- Status: accepted; refined by 0048 (buttons, the wheel and the keyboard,
  on devices of their own), 0054 (`uinput` for gamepads, in which a
  desktop has no part), 0059 (one more device, for motion) and 0061 (the
  injector of a Windows host)
- Date: 2026-12-24
- Refines: 0001 (input on Linux hosts: libei instead of `uinput`), 0009
  (a backend that links no library)

## Context

A host is to move its pointer for a client. [ADR 0001](0001-technology-stack.md)
had named `uinput`, with which a program makes up an input device that the
whole system takes for a real one. On the desktop this is written for, KDE
Plasma on Wayland, that has three faults:

- It needs a right over `/dev/uinput`, which a system has to be set up to
  give.
- A device that points at places points at the whole desktop. KDE, by its
  source, spreads it over all displays together, so a host would have to
  find out by itself how they are arranged, and to notice when that changes.
- The user of the machine is not asked.

Wayland desktops have a way of their own since: the RemoteDesktop portal
asks the user, and hands out a socket that speaks the protocol of libei.

Tried on the real desktop on 2026-12-24, KDE 6.8 with a display of
2560x1440 beside an upright one of 1080x1920: a session that shares no
screen is offered a pointer whose places are those of the desktop, with one
region for each display. It went to the exact place on both.

## Decision

- **The portal and libei**, by the user's decision. The user of the host is
  asked once; the answer is remembered as that for the screen is, and those
  two files are now read and written by one module, `cast_core::answers`.
- **A session of its own**, apart from the one that shares the screen. The
  layers that capture and inject stay independent of each other, at the
  cost of a second question the first time.
- **Places on the desktop**, in the units it arranges its displays in, are
  what `Injector::move_pointer` takes. Which part of the desktop a picture
  shows is for whoever captures it to say.
- **`reis` speaks the protocol**: Rust alone, without `unsafe`, so there is
  no library to install.
- **Its waiting is not used.** The streams `reis` 0.7.1 offers for tokio
  forget to ask to be woken again after a wake-up that brought no whole
  message, and then wait for ever. In turns on the real desktop, none of 12
  connections made with them got as far as a pointer, and 12 of 12 did that
  differed only in asking again.
- **A thread listens to the desktop** all the time, since it may take its
  pointer back and offer another, or hold it for a while. Whoever moves the
  pointer writes to the desktop on their own thread, so a move waits for no
  other.
- **A move that cannot be made is left out**, and is no error: while the
  desktop holds the pointer, and while it does not read what it was sent.
  Kept, it would be gone through later, and a pointer is only ever wanted
  where it was sent last.

Not chosen:

- **The portal's own calls for moving the pointer.** Each move would be a
  message through the desktop's bus and its portal, and a place can only be
  given within a stream of the screen shared in the same session.

## Consequences

- A host on Linux needs a desktop whose portal hands out such a socket. KDE
  does; others were not tried.
- Once the desktop ends the session, every move is refused: whoever holds
  the injector decides what becomes of the stream. This was tried with a
  desktop played by a test, not yet by ending it in KDE.
- Tests play the desktop's part with the other half of `reis`, over a pair
  of sockets, also one whose messages come in pieces. What needs a real
  desktop is the conversation with the portal, and one test that is run by
  hand.
- A Windows host gets a backend of its own, with `SendInput`, in M4.

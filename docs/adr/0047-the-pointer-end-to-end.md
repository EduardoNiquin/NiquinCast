# 0047. The pointer, end to end

- Status: accepted; refined by 0049 (a renderer is told that it controls the
  host, and takes the keys of the system in full screen), 0048 (a queue
  instead of the slot, for what may not be left out), 0053 (the pointer of the
  client has the looks of the host's, and follows the hand), 0054 (what a host
  tells of its games to the client's gamepads), 0059 (motion instead of places
  while a program holds the pointer), 0061 (a part of the desktop that changes
  while it is shown) and 0064 (a client may control a host because it was
  paired to)
- Date: 2026-12-24
- Refines: 0010 (a third thread in a client), 0044 (what a proven identity
  is for) and 0045 (what the listening thread does itself)

## Context

A host knows which client it serves
([ADR 0044](0044-a-client-proves-who-it-is.md)), hears it at any moment
([ADR 0045](0045-a-host-that-listens-all-the-time.md)) and can move its own
pointer ([ADR 0046](0046-moving-the-pointer-on-linux.md)). What was missing
is the way between the hand and the desktop. What counts there is how long
it takes, and that nobody controls a machine who was not meant to.

## Decision

**Who controls**

- **The host names the clients that may**, by fingerprint, with
  `--allow-control`. Any other only watches, as every client did.
- **The host says so on the connection** (`Control`, protocol 10), and only
  then does a client send where it points. One that points without having
  been told it may ends its session, as one that says anything else it may
  not. So a client needs no option, and hides its own pointer only when
  there is one to follow it.
- **A desktop that takes its pointer back ends the control, not the
  stream.** The host tells the client, and lets go of what the client still
  sends meanwhile.

**What travels**

- **A place in the picture**, as shares of its width and height in 1/65,536
  (`Pointer`). A client shows the picture at any size, and the host knows
  which part of its desktop the picture shows: its capture source says so.
  Rounded up, a place comes back in the pixel it was made from, on pictures
  of up to 65,536 pixels a side. Outside the picture there is no place, and
  the pointer of the host stays where it was.
- **As a reliable message.** The last place is where the pointer stays, so
  it has to arrive. A lost packet holds up the places after it for a round
  trip or so; a class of its own for places waits until that is felt.

**Which thread**

- **In the client a third thread sends**, from a slot that holds only the
  newest place. The one that presents must not wait for the connection, and
  the one that receives may be decoding. The two that send share the sender
  behind a lock.
- **The window is asked every 2 ms** while the client controls its host,
  instead of every 10.
- **In the host the thread that listens moves the pointer**, at once. It
  waits for no frame and no encoder.

**Which pointer is seen**

- The host's own, which is part of the picture, and the client's is hidden
  over it. Two would be seen apart, by as much as the picture is late.

## Consequences

- Measured on 2026-12-24 on the user's machine, with the real host on KDE
  6.8 and a client on the same machine whose window was played by a
  program: from the moment the window said a place until KDE said its
  pointer was there, 0.6 ms at the median and 1.1 ms at the most, in 31 of
  31 moves to the exact pixel. A network adds the way there; a real window
  adds up to 2 ms.
- What the user sees is later than that by the whole way of a picture. It
  is the stream's own delay, and drawing the pointer in the client is what
  takes it out: a step of its own in the roadmap.
- A client and its host have to be of the same version again.
- Buttons, the wheel and the keyboard can go the same way, but not through
  a slot: none of them may be left out.

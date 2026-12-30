# 0079. The display that is shown

- Status: accepted
- Date: 2026-12-29
- Refines: 0011 (the desktop asks again when its user wants that), 0057 (a
  Windows host shows any display), 0061 (what a client does goes by the region
  of that one), 0066 (what a program finds out for another to read), 0069
  (what the interface asks of a host) and 0076 (what a window that is back sees)

## Context

A machine may have several displays, and a stream shows one. On Windows it was
the primary one, whatever its user wanted. On Linux the desktop asks its user,
once, and the answer is remembered in a file: to choose another they had to
find that file and delete it.

What control needs is there already: the region of the display that is shown
is asked for after each wait, and the pointer goes by it (0061).

## Decision

**On Windows the user chooses at the host**

- `cast-host displays` lists the displays, from left to right, each with a name
  that `--display` takes. The interface has the same list on *This computer*,
  and only if there is more than one: it says where each lies from the main
  one, and its size, which is what somebody sees who sits before them. Windows
  numbers its displays in its own settings by a rule that no program is told,
  so our numbers may be others.
- A display is known by its model and by where it is plugged in, out of the
  path that Windows gives its monitor. `\\.\DISPLAY2` is not kept: Windows
  hands these names out anew. One without a monitor, as that of a remote
  session, has only that.
- *The main one* is a choice of its own, and what there is without any: it is
  whichever is the main one by then.
- While the chosen display is not there, the main one is shown. A laptop that
  was taken off its desk can still be reached. The chosen one is back with
  the next stream, or once the stand-in goes away: a display that somebody
  looks at is not taken from them because a cable was plugged in.
- The choice is a setting like the others: it counts once the host starts
  again, for which there is a button (0073).

**A client that controls its host can go to the next display**

- Ctrl+Alt+Shift+D, in turn and from the last to the first. It is one more
  thing that its user does, in order with the rest, so it goes by the way of
  the keys (`Next display`, protocol 19).
- **Only a client that controls the host may.** Whoever watches sees what the
  user of the host has chosen. One that controls the machine can drag any
  window from the other display anyway, so nothing is given away. Once the
  desktop has ended the control, that client only watches, and the key does
  nothing.
- **The next one is the one after what is seen**, which need not be the one that
  would be chosen now: a chosen display that is back while the main one stands
  in for it is not taken for the one that somebody looks at.
- It holds for that window. The next one begins with what was chosen at the
  host, which nobody far away has changed.
- **A window whose connection was lost and is back (0076) sees the display that
  it had.** To its user it is the same stream, and it would be odd to have to
  turn to that display again after each moment without a network. The host keeps
  which display the last window was shown, for as long as no other window is
  streamed to and the host runs, and knows the window by the number in its
  greeting. So it is also after the graphics card was lost, which the host takes
  for its client to connect again: it opens the display that was shown, and not
  the first one. If that one is not there for the moment, the main one stands in
  for it as ever.
- One that may only watch by the time it is back sees what was chosen at the
  host, as whoever watches does.
- The stream goes on: the display is let go of and another is asked for, as
  after a change of its mode. The picture may change its size, which a stream
  could already.
- There is no list at the client, nor a word on the picture. Both take
  messages of their own, and with two displays, which is what most have, the
  next one is the other one.

**On Linux the desktop asks again when its user wants that**

- *Choose another*, on the same page, starts `cast-host displays --choose`. It
  asks the desktop without showing it the answer from before, keeps the new
  one, and ends.
- The host does not start again for that. It asks for the screen anew for each
  client, so the next one sees the new choice, and who is connected is not
  cut off.
- Who closes the question without an answer keeps what they had, and so does who
  chooses a screen that then shows nothing: the file is written once a picture
  has come. `--choose` waits for one, up to 5 s. The page tells the two apart, as
  the exit code does (*screen refused*).
- An answer that the desktop gives in place of the one it was shown is kept at
  once. It has taken that one back, and without the new one it would ask again.
- A client cannot change it. A Wayland desktop shows a program what its user
  picked in a window of its own, and nothing more. The portal may share
  several screens at once, of which a client could then see one after the
  other. That takes a capturer with several streams, and is left for later.

## Alternatives

- **All displays in one picture.** Larger than most encoders take, and small
  letters for whoever looks at it.
- **The number of the display as its name**, for the command line. It changes
  when one is unplugged, and a host that starts at login would show another
  display than the one that was chosen.
- **A host that starts again to ask the desktop.** It would cut off who is
  connected, and leave nobody able to come in when the answer is no.
- **The list in the interface refreshed all the time.** It starts a program
  each time. It is asked for whenever the user turns to the page.

## What was not tried

Nothing of the Windows part ran on a desktop. Its choice, its place in the
list and the switch during a stream are tested with displays that are played;
the calls to Windows are only compiled here, and one test of them runs in CI,
on a machine that may have no display. The same goes for the display of a window
that is back, and for a card that was lost. On Linux the desktop was not asked by
`--choose` in a trial.

By hand, on Windows with two displays:

1. `cast-host displays` lists both, with the sizes and places that the
   settings of Windows have.
2. *This computer* has them too. Choose the other one, *Start it again with
   these*, connect: it is the one that is seen, and the pointer is where it is
   pointed at. The same with the two at different scales.
3. In the client, Ctrl+Alt+Shift+D: the other display, in a second or less,
   and the pointer on it. Again: back.
4. With a client that may only watch, the same keys do nothing.
5. With one that controls, on the second display: the network of the client off
   for ten seconds, and on again. It is back on the second display. The same after
   Win+Ctrl+Shift+B at the host, which starts the driver of the card anew. A client
   that is closed and opened begins with the chosen one.
6. Unplug the chosen display while it is streamed: the main one is seen.

On Linux, *Choose another* opens the question of the desktop; what is chosen
there is seen from the next connection on. Closing the question changes nothing,
and the page says that none was chosen.

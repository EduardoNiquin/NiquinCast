# 0084. A picture taken while one is encoded

- Status: accepted
- Date: 2026-12-31
- Refines: 0057 (which thread asks Windows for a picture) and 0078 (what is
  done about the pictures a Windows host loses)

## Context

In a real trial a Windows host sent 21 to 43 frames of the 60 asked for in the
seconds with most motion. By its code, capture and encoding took turns on one
thread ([ADR 0078](0078-a-picture-in-heavy-motion.md)): a picture that came
while the one before was encoded waited for the end of that before it was even
copied, so a frame lasted as long as both together. Whether that is where the
frames went is not known: nobody has run the procedure of that record yet.

It was to wait for that. It is done before, because it costs nothing where the
encoder is quick, and the trial can then tell what is left: an encoder that is
slow by itself.

Direct3D keeps a device to the call that waits for a picture on it
([ADR 0057](0057-the-screen-of-windows.md)), and the encoder works on that
device. So a second thread that simply waited for pictures would hold up the
encoder it is there to help.

## Decision

**A second thread takes pictures while the first is away, and never waits at
the display.** It asks with no time to wait, and leaves the display and its
device alone for a millisecond before it asks again. The first thread gets the
same millisecond to come back before the second begins.

**Whoever waits for a picture still looks by themselves.** While the thread that
streams waits, the second does nothing. Where the encoder is done before the
next picture is due, all is as it was, and no picture waits for a thread to
wake up.

**One picture waits, and it is the newest.** The second thread begins to look
when the next frame is due, 16 ms after the last one, and goes on while a
picture waits: a newer one takes its place, and the older counts as `missed`.

**A display that is away is asked for by the first thread alone**, as it takes
long. A card found lost by the second thread is told to whoever asks for the
next frame.

**One place says when the next frame may go** (`host/gate.rs`): it waits for an
encoder that failed, for a client that decodes no more, or for the connection,
and until when is known for each. A frame that is held goes at that moment, and
no longer up to 5 ms after it. Only a connection that is full is looked at
every 5 ms, because it does not say when it has room.

## Consequences

- A frame lasts as long as its encoding, and no longer that and its capture.
  An encoder that takes longer than a refresh by itself, 16.7 ms, still loses
  pictures. Frames encoded two at a time would help there, and each would come
  later: that is not done.
- What it gains on a real host was **not measured**. The parts that decide are
  tested on any system, with a display that is played. That the second thread
  and the encoder do not stand in each other's way is for a card to show: a
  test of the group `screen` measures how long a thread is kept from the device,
  both while pictures are looked for ahead and while one is waited for.
- On a display faster than 60 Hz, pictures that nobody takes are converted for
  nothing while the encoder is behind: up to one for each refresh.
- A host whose encoder is behind asks the display up to a thousand times a
  second, for as long as it is behind.
- Linux is as it was: PipeWire calls a thread of the capturer already.

### To find out what it gains

On the Windows host, from a PowerShell in its desktop, with the source of this
version and of the one before it:

1. `cargo xtask hardware screen`, with something that moves on the screen. If
   `the_card_is_free_for_others_unless_somebody_waits_for_a_picture` fails, it
   says for how long the device was kept.
2. The procedure of [ADR 0078](0078-a-picture-in-heavy-motion.md), a game and a
   film for a minute each. Compare `fps`, `missed` and `capture_ms` of the
   seconds with most motion.
3. `missed` still high with `encode_ms` above 16: the encoder alone is too slow
   for that screen. `missed` high with `encode_ms` below it: something else
   holds the host up, and this record is wrong about where the frames go.

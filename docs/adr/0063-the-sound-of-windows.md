# 0063. The sound of Windows

- Status: accepted
- Date: 2026-12-28
- Refines: 0050 (capture, on Windows, and a source that comes back by
  itself) and 0055 (sound that failed and comes back before the next client)

## Context

A Windows host streamed its screen without sound. WASAPI lends any program
what an output plays, which it calls loopback, and asks nobody. It differs
from the monitor of PipeWire in what it leaves to the program:

- While nothing plays it gives nothing at all, not even silence.
- It listens to one output. When the user chooses another, or the one there is
  is unplugged or changes its format, the stream ends or goes on listening to
  an output that nobody uses.
- It gives sound in the format in which the output is mixed: 44.1 to 192 kHz,
  and as many channels as there are speakers.

A capturer owes its host stereo at 48 kHz in frames of 10 ms, stamped with
when they were captured, as soon as they are over, and 300 ms of silence
before it falls silent (ADR 0050).

## Decision

**Loopback of the default output, in shared mode, woken by an event.**
Microsoft documents events for loopback from Windows 10 1703 on. Before that
none come, and sound is taken every 100 ms, when the wait for one runs out:
such a Windows is not supported.

- The period is the one the output has, 10 ms unless its driver or a program
  on it chose a shorter one. Ours is not shorter: a frame lasts 10 ms, so a
  packet of that length is a whole one, and is given as soon as it comes. A
  shorter period would wake the processor more often for every program on the
  output and give no frame sooner.
- So a frame is given some 10 ms after its first sample was mixed, plus the
  time a thread takes to wake. Where packets and frames do not line up it
  waits for the next packet, a period more at the most.
- The stream is asked to hold 200 ms, as much as waits for the host. The
  documentation wants none asked for where there are events, and then holds a
  period or two, which a thread that is late loses. OBS Studio asks for five
  seconds in the same kind of stream. What it holds adds no delay.
- The thread runs before those of ordinary programs
  (`THREAD_PRIORITY_TIME_CRITICAL`), because a host that plays a game has its
  processors busy. MMCSS, which Windows has for sound, would put it higher
  still, and lives in a library of its own, `avrt.dll`. A host that is linked
  to it does not start where it is missing.

**A stream of silence keeps the output awake.** It is played by the host on
the output it listens to, so there is always something to give:

- Sound ends in silence that Windows itself mixed, sample after sample, and
  the frames of the 300 ms are neither late nor made up. The rest is what
  Linux does: the cutter of ADR 0050 is the same code, moved to
  `backend/capture`.
- The first sound after a pause meets an output that runs, so neither the host
  nor the client loses its beginning.

**Windows converts the rate, and we fold the channels.** The stream is asked
for at 48 kHz in 32-bit float with `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` and
`SRC_DEFAULT_QUALITY`, with the channels that the output has.

- The rate: most outputs run at 48 kHz, and nothing is converted. For the
  others Windows has a converter that it calls good enough to be listened to,
  and SDL3, which plays for our client on Windows, relies on the same one and
  folds channels itself, as is done here. A converter of ours
  would need a filter for each ratio, to be right on machines that nobody
  here has.
- The channels: the documentation promises a "channel matrixer" and does not
  say what it does with the speaker in the middle, which is where voices come
  from. Ours is a table that is tested on any system: the middle and the
  speakers at the sides and behind at -3 dB as in ITU-R BS.775, one behind in
  the middle at -6 dB, no subwoofer. Levels are not brought down to make
  room: stereo on an output of six speakers would be 8 dB quieter for nothing.
  A film that is loud on all of them at once is cut off at its peaks.

**A packet is dated by WASAPI, within reason.** It says what the performance
counter read at the first sample, so a packet that waited for a late thread is
dated right. A packet that ends in the future, because sound is mixed before
it is played, ends now. One that is said to have waited for longer than any
can, or has no date, is dated when it is taken, as on Linux.

**An output that fails is asked for again.** Whatever goes wrong with an
output, the listener lets go of it and opens the default one, at once, and
then every 250 ms until there is one. It does not tell failures apart: the
codes that Windows documents for this are not all it gives, and each of them
may pass. That covers an output that is unplugged or changes its format, a
program that takes it for itself, a sound service that starts anew, and a
machine that has no output yet. It warns once, and says when there is sound
again. What cannot be reached at all is COM, and that ends the sound of the
stream, which goes on.

**Whether another output is the default one is asked every 250 ms.** Windows
would tell, by calling an object of ours on a thread of its own. That object
would have to be written against COM and taken back in time, to save a quarter
of a second of sound when a user chooses another output.

What decides all this knows nothing of Windows: how an output is followed,
dated and folded is built and tested on every system. What is left to Windows
is opening the streams and taking packets.

## Consequences

- `cast-host` has sound on Windows without being asked, and `--no-sound` turns
  it off.
- The host appears in the volume mixer of Windows. Turning it down there
  changes nothing.
- An output that is listened to does not go to sleep, as on Linux, nor does
  a headset without a wire. Windows may count it as sound that plays and keep
  the machine awake; the procedure below looks.
- **A muted output depends on the machine.** Microsoft's documentation says
  that WASAPI copies what the engine mixed, unless the hardware has a loopback
  of its own, and then takes that one. In the first case the sound is the one
  before volume and mute where the driver has these in hardware, and by what
  others report also elsewhere: GStreamer has an option to be silent then,
  because it is not by itself. In the second it may be what comes after them:
  a report on machines with Intel's Smart Sound driver has silence while the
  output is muted, and Intel has not answered it. A user who wants to hear the
  host at the client alone mutes it, and if the client falls silent too, plugs
  in headphones that nobody wears.
- A program that takes the output for itself, in exclusive mode, cannot be
  heard. Its sound does not go through what is captured.
- Sound that Windows protects against copying is not given.
- Sound that stops because its output went away is taken for a loss at the
  client, 100 ms of guesses, as on Linux.
- What is left of "comes back by itself" is a PipeWire that fails, which on
  Linux still ends the sound until the next client, and the output of the
  client on either system.

**Ruled out**

- **Making up the silence** when no packet comes. It takes a while to be sure
  that none does, so each of the thirty frames would come late, and the buffer
  of the client would hold everything after it for as long (ADR 0050).
- **The event of a stream that plays**, which is how loopback is timed on
  versions of Windows before 1703.
- **Leaving out the sound of our own client on the same machine**, which
  Windows can do for the streams of one process and its children
  (`AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS`). It is not cheap:
  - It is another way of opening a stream, through
    `ActivateAudioInterfaceAsync`, which answers by calling a COM object of
    ours on another thread.
  - Its documentation asks for build 20348, which no Windows 10 for users has.
    OBS Studio offers it from 2004 on. Either way the loopback of an
    output has to stay beside it.
  - What it does in silence and when the output changes is not documented.
  - It wants the number of the process, and the host does not know which
    process its client is. The client would have to say so, or be looked for.

## Trying it

Nothing here has met an output of Windows. A test for CI, which has none, has
the capturer start, wait and end without one. The rest is from Microsoft's
documentation and the sources of OBS Studio, SDL 3.4.22 and miniaudio.

On the laptop, with the binaries of the `package` job of CI. The host's log
says "listening to the default output" with `rate`, `channels` and
`period_ms`: write them down.

1. With music playing: `cast-audio-tests.exe --ignored what_is_played`. It
   listens for five seconds and fails if a frame is missing, comes more than
   50 ms late or is dated in the future.
2. With nothing playing: `cast-audio-tests.exe --ignored an_idle_output`.
3. `cast-host.exe --listen 0.0.0.0:47800` on the laptop, and the client on
   another machine. Play a video with speech: the lips fit, and nothing
   crackles for a minute. The client's line of the second has `sound_ms` and
   `sound_guessed`: write both down.
4. Pause the video for ten seconds and go on: the first word is whole.
   `sound_guessed` does not rise.
5. Choose another output in Windows while the video plays, then unplug it if
   it can be. The sound goes on within half a second each time, and the host's
   log says why.
6. In the properties of the output, choose 44.1 kHz and then 96 or 192: the
   sound goes on, neither higher nor lower than it was.
7. Mute the output, and then unmute it and turn its volume to the least.
   Whether the client still hears it, each time.
8. In a terminal of an administrator, `powercfg /requests` with the client
   there and nothing playing: whether it names a stream of sound.
9. `cast-host.exe --no-sound`: the client hears nothing, and the host does not
   say that it listens.

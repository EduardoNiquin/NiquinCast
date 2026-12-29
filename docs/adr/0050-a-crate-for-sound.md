# 0050. A crate for sound

- Status: accepted; refined by 0055 (what a lost packet costs, and how
  sound and picture go together) and 0063 (what Windows plays)
- Date: 2026-12-28
- Refines: 0001 (audio: PipeWire and Opus as chosen there, and SDL3 instead
  of a WASAPI backend of our own) and 0009 (where libopus comes from)

## Context

Who watches a host is to hear what it plays, in time with the picture and
with as little delay as the network allows. This record is about the layer
that does it, `cast-audio`: capture on a Linux host, Opus both ways, the
buffer that evens out the network, and playback on the client. Joining it to
the stream is a step of its own.

Sound differs from pictures in what a mistake costs. A picture that comes
late is replaced by the next one and nobody sees it. A sound card takes its
samples at an even pace, and 10 ms that are not there are heard. So sound
has to wait for as long as the slowest packet may take, and every
millisecond of that is delay.

## Decision

**48 kHz, stereo, 32-bit float, in frames of 10 ms**

- Every frame is stamped with when its first sample was captured, on the
  clock that the pictures of the stream go by: a capturer is opened with the
  epoch of the capturer of the screen.
- Frames of 5 ms would come 5 ms sooner. They cost twice the packets, about
  50 kbit/s of headers more, and Opus needs some 30 kbit/s more for the same
  quality (see the measurements). 10 ms is one constant, `FRAME_LEN`, for
  when that is worth it.

**Capture: the monitor of the default output, through PipeWire**

- A stream with `stream.capture.sink` hears what goes to an output. The
  session manager joins it to the default one, whatever that is, and moves
  it when the user chooses another. No portal and no question are involved.
- It asks to be called every 256 samples. PipeWire runs in powers of two,
  and gives the same for the 480 of a frame. Half of that would save some 3
  ms and make everything on the user's output run at 375 periods a second.
- **While nothing plays there is nothing to give**, and `next_sound` times
  out, as `next_frame` does on a still screen. The capturer goes on for
  300 ms of silence first, so that the decoder at the other end falls quiet:
  Opus takes about 150 ms to. The next frame then follows in number, and
  only its timestamp has moved on. The other end needs no message to tell a
  pause from a loss: when nothing comes after sound that had fallen quiet,
  the host paused.
- Timestamps go on from one frame to the next and follow the clock of the
  output slowly, because the thread that is called wakes a little early or
  late every time.

**Opus: restricted low delay, 128 kbit/s**

- Its quality is that of the audio mode at every rate that was measured,
  and it looks ahead 2.5 ms instead of 6.5.
- A packet that never came is concealed by the decoder. After 100 ms it
  would go over to making noise; the buffer lets the tenth guess fade out
  and plays silence.
- The encoder can be told how many packets are lost, and then leans less on
  the frames before. At 5% told, it is back to -20 dB of error five frames
  after a loss instead of seven, and is 2 dB worse all the time. It is told
  nothing until something measures the losses.
- Bound through `opusic-c`, a safe wrapper that follows the releases of
  libopus. `opus`, better known, builds libopus with CMake on every system
  and cannot be told not to. On Linux it links the library of the system. On
  Windows its feature `bundled` builds the libopus it carries, as
  `sdl3` does with SDL3 and with the same CMake, so vcpkg and the action
  that builds FFmpeg have nothing to do with it.

**The buffer goes by when packets came of late**

- What a packet took is known up to a constant, because the clocks of the
  two machines have nothing to do with each other. The quickest of the last
  1,000 stands for no delay. Sound is held for what all but three of them
  took beyond that, 2 ms more, and one period of the player.
- The period is there because a player takes all the samples of a period
  when it begins. Without it, the drift between the clocks moves packets
  through the period until one is due a moment before it comes.
- Sound is brought to where it should be in three ways:
  - by playing up to half a percent faster or slower, through a resampler
    of 16 taps, which also takes out the drift;
  - at once where it is quiet, by leaving frames out or waiting;
  - at once where it is broken anyway: when packets were late and call for
    more to be held, what was guessed in their place is a delay, and they
    are played after it.
- It holds packets and decodes them when the player needs them, on the
  thread that feeds the sound card, so that a packet has until the last
  moment to come.
- It has no thread and no device, and is told what time it is. At most 100
  packets of at most 3,840 bytes wait, 1,000 arrivals are remembered, and
  sound is never held for longer than 100 ms and a period. Numbers and
  timestamps that a peer makes up spoil its own sound and nothing else.

**Playback: SDL3 on every system**

The roadmap said WASAPI. What SDL3 3.4.22 does on Windows was read in its
source (`src/audio/wasapi/SDL_wasapi.c`) and held against what a backend of
our own on the `windows` crate would do in shared mode:

| | SDL3 | Our own |
|---|---|---|
| Mode | shared, woken by an event | the same |
| Period | `IAudioClient3`: the nearest to the one asked for that the driver has; else the default one | the same |
| Written ahead | a period, once no more than one waits | the same, or a glitch is near |
| Thread | "Pro Audio" of MMCSS | the same |
| Another output becomes the default | followed | to be written |

- SDL adds nothing that WASAPI does not ask of everybody: between one and
  two periods wait before the sound card has them. It gives a Linux client
  sound with the same code, and it is in the client already.
- It is asked for periods of 256 samples. Most drivers on Windows have 480
  alone and give those.
- The wrapper frees the callback before it ends the stream that calls it.
  The backend pauses the stream first, which waits for a call to end.

Not chosen:

- **Decoding when a packet arrives.** The player's thread would have less
  to do, 20 µs a frame. A loss would have to be decided on before it is one.
- **Stretching time without changing the pitch**, as programs for calls do.
  It follows a network much faster, and is heard in music. Half a percent
  of pitch is not, and what does not fit into it is done where nobody
  hears it.
- **A flag for "the sound pauses now".** It would travel in the packet that
  may be lost. The silence that is heard says the same thirty times.
- **Exclusive mode of WASAPI.** It saves a period or two, and silences every
  other program of the client's machine.

## Consequences

- `cargo xtask ci` needs the development package of Opus on Linux. On
  Windows the first build takes a little longer.
- By the sum of the parts below, sound reaches the sound card of a Linux
  client some 40 ms after the host played it, and that of a Windows one 50
  to 60, with the way of the network on top. Nobody has measured the whole.
- While a host listens, its output does not go to sleep, and runs at a
  period of 5.3 ms.
- Sound that stops without a silence, because the output itself went away,
  is taken for a loss: 100 ms of guesses, then silence.
- Nothing puts sound and picture together yet. Both carry the time of one
  clock, and the buffer says how long it holds.

## Measurements

On the development machine, processor times on one core of it. PipeWire ran
as a private instance with two null sinks, without real-time priority; no
sound card was involved, and nothing was tried on Windows.

| Delay | ms |
|---|---|
| Period of PipeWire, 256 samples | 5.3 |
| From the end of a frame until it is given, median and most | 2.0, 4.7 |
| The frame itself | 10 |
| Look-ahead of Opus | 2.5 |
| Buffer (below), even network, period of 5.3 ms and of 10 | 7.5, 12.2 |
| Resampler, in that | 0.2 |
| SDL3 on PipeWire: from its asking until the output has it | 5.3 |
| SDL3 on Windows, by its source: one to two periods | 10 to 20 |

What the buffer adds, from when the quickest packet would have come until the
player takes its first sample, over 300 s made of numbers. Three packets in
1,000 may come late, and in these runs none did:

| Network | period 256 | period 480 |
|---|---|---|
| even | 7.5 | 12.2 |
| varies by 5 ms | 12.5 | 17.1 |
| varies by 20 ms | 27.4 | 32.1 |
| even, and frames given at PipeWire's pace | 12.2 | 16.8 |

With 2% of the packets lost it adds the same, whether they are lost alone or
four in a row, and guesses exactly the frames that were lost: 582 of 30,000
alone, 536 in fours. Clocks 100 millionths apart move it by 0.1 ms.

Capture, Opus and the buffer were run together for 12 s on that PipeWire,
with a player that takes 480 samples every 10 ms and plays none: a tone, a
pause of two seconds and another tone. No frame was guessed, late or left
out, nothing was sent in the pause, and the buffer settled at 17.0 ms.

How far what is played is from what it would have been without the loss, in
decibels, frame by frame from the lost one, over 14 short recordings:

| Lost | |
|---|---|
| one | -6 -8 -11 -13 -14 -17 -19 -22 -25 |
| four | -6 -4 -3 -1 -4 -7 -9 -11 -14 |

Quality is the error against what the sound itself masks, in 25 bands, by a
simplified measure of our own: good for comparing rows, not for saying what
is heard. Lower is better. 14 short recordings and a piece made of numbers:

| kbit/s | low delay, 5 ms | low delay, 10 ms | audio, 10 ms |
|---|---|---|---|
| 96 | 0.5 | -2.8 | -2.8 |
| 128 | -3.2 | -6.6 | -6.5 |
| 160 | -6.4 | -8.8 | -8.8 |

A frame of 10 ms takes 60 µs to encode, 17 to decode and 23 to conceal. The
buffer takes 2 µs for a packet that arrives, and 21 for 10 ms of samples,
decoding included.

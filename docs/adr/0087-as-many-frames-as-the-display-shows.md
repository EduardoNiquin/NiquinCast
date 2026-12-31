# 0087. As many frames as the display shows

- Status: accepted
- Date: 2026-12-31
- Refines: 0016 (the most pictures a second the desktop is told of), 0027 (the
  frames a second the encoder is told, and what a low bitrate is spent on), 0035
  (one more thing a client says of what it takes) and 0066 (a stream of H.264
  within level 5.2, by its frames a second too)

## Context

A stream had 60 frames a second at the most, whatever either side had: the
desktop was asked for 60, and the encoder and its rate control were told so. A
display of 144 or 165 Hz showed every picture two or three times, and motion on
it was no smoother than on one of 60 Hz. The host could not do better, because
it knew nothing of the display of its client: frames that are not seen cost
bits, and the encoder's time, for nothing.

## Decision

**A new message, the display rate (protocol version 20).** Tag `0x18` and a
`u16`: how often the client's display refreshes a second, to the nearest whole
number, 0 when the client does not know any more. Delivered reliably, once the
client knows and whenever the number changes.

- *Not in the greeting.* The number changes while a stream runs, so there has
  to be a message for it, and one way to say a thing is enough. The renderer
  also belongs to another thread than the one that greets.
- *The mode of the display that the window is on*, asked of SDL each time the
  window is attended to. A window that goes to another display, and a display
  that changes its mode, are both seen by that.
- *A client that shows no window says nothing*, and neither does one whose
  system does not know. The host then asks for 60, as before.

**The host asks its source for that many**, and the source says how many it
gives: the lower of that and what its screen has. PipeWire says it in the format
that is settled on, and Windows in the mode of the duplicated display. The rate
control goes by what the source says.

**What bounds it.** A client is a stranger
([ADR 0008](0008-clients-the-host-does-not-trust.md)), and this message can have
its host work more. A number is taken for one between 24 and 500, and no source
gives more than its own screen has. It takes effect at once and then once a
second at the most, with the newest the client said (`host/spaced.rs`, which the
decode rate now shares).

**The decode rate keeps the last word.** A client whose decoder does not keep up
is sent no more than it said, whatever its display shows.

**The encoder is told of more frames when they come, and of fewer at once.** A
source that is asked for 144 may show a film. The count of the last second, by
which the encoder has always been told, sees more frames within a quarter of a
second. Told of 144 before they come, the encoder would give each frame of a
video of 60 less than half of its bits for two seconds. The rates that it is
told of are that of the source, halved while it is above 60, and then 60 and 30:
a video of 60 frames a second on a display of 144 gets as many bits for a frame
as on one of 60.

**A bitrate that is too little for more than 60 frames is spent on fewer.**
At twice the frames each has half the bits. How much worse the picture gets by
that was to be measured and is not: the machine was in use. By the table of
[ADR 0078](0078-a-picture-in-heavy-motion.md) a picture in heavy motion goes on
getting better with every doubling of the bits, 2 dB each, up to the 40 Mbit/s
it was measured at. So there is no bitrate known at which more frames cost
nothing, and none was made up. The rule is one that needs no such number, and by
which a stream is no worse off than at 60 but for the moment before it acts. By
how it is built, that is: no card has shown it yet.

- A stream has more than 60 frames a second only while they take no more than
  three quarters of the bitrate. An encoder that spends less than it may has
  made its frames as fine as it makes them (a floor on the quantizer, ADR 0078),
  and more of them take nothing from each other.
- One that takes more, over a quarter of a second, goes on at 60, for a second
  at least, and spends what it did before there was a display rate. The host
  leaves frames out before it encodes them, as it does for a decode rate. The
  desktop is not asked again.
- It has every frame again once they would take half of the bitrate at the most,
  by what a frame took over the last second.

What this gives up: a game in heavy motion at the default of 20 Mbit/s is likely
to have 60 frames a second, whatever the display. More of `--bitrate` gives it
more frames, on a link that carries it. In the quarter of a second before it is
noticed, the frames of motion that begins are coarser than at 60.

The least bitrate that is worth asking for (ADR 0027) is that of 60 frames a
second at the most.

**H.264 stays within level 5.2.** That level has 2,073,600 macroblocks a second:
144 frames of 1440p, and 64 of 4K. An encoder writes the level that the frames a
second it is opened for call for, and `OpenH264` refuses level 6 before it looks
at a picture. So an encoder of H.264 is opened for no more than level 5.2 has,
and what comes beyond that gets its share by the bitrate, as any change of the
frames a second does. A decoder that does not keep up says so. HEVC has a level
for each, which its decoders know, and is opened for what it is told.

### What a change costs

- *The desktop.* The stream of PipeWire is negotiated anew, with new buffers.
  Against a PipeWire of its own and a desktop that the test plays, starting and
  three changes took 0.11 to 0.15 s together in six runs. What a real KWin takes
  to make its buffers again was not measured: the picture stands still meanwhile.
  So the desktop is asked only when the number is another one.
- *Windows.* Nothing: the same pictures are asked for more often.
- *NVENC.* Nothing: the rate is set by the bitrate, in the session that runs. No
  keyframe.
- *Media Foundation.* Nothing while the bits of a frame grow to less than 1.75
  times those it was started for. Beyond, as when 144 frames a second become 60
  at the same bitrate, the stream starts anew with a keyframe.

### What the desktop does with a limit

By the source of KWin 6.8.4, the most it offers is the refresh rate of the
screen, and what is settled on is a clock of its own: it records what the screen
shows at the ticks of a clock of that many a second, and not at every n-th
refresh. Asked for 144 on a screen of 165 Hz it gives 144, evenly, and not 82.
This is by its source, and was not run. A picture waits for the next tick, half
of one on average: 8 ms at 60, 3.5 at 144. A higher rate so takes some of the latency away as well.

Windows hands out a picture when it is asked, and the host asks when the next
one is due, with a twentieth to spare. By the test of that, a display of 165 Hz
asked for 144 gives between 144 and 151.

What mutter does was not looked at.

## Consequences

- Twice the frames are twice the work for the encoder, the decoder and the
  network's packets, on both machines.
- NVENC refers back to 16 frames at the most. At 165 a second that is 97 ms
  instead of 267: a frame lost on a longer round trip costs a keyframe sooner.
- A sender keeps the datagrams of its last 256 messages to send them again, and
  no longer its last 64, which were a second at 60. How many bytes it keeps is
  bounded as before. A receiver still puts 64 messages together at once: a
  connection that carries nothing for longer than 388 ms at 165 frames a second
  goes on by a recovery and not by repairs.
- An encoder that spends its bitrate whatever the picture needs, as one of Media
  Foundation may, has no more than 60 frames a second by the rule above. That is
  what it has today.
- A display of 60 Hz changes nothing: the source is asked for 60, as before, and
  the rule above holds for more than 60 alone. One of less, as 50 or 30 Hz, is
  sent that many.

### Still to be measured

None of it was, and no hardware encoded anything above 60 frames a second for
this yet. Nor were the tests that depend on time run beside busy processors.
On a machine that nobody uses meanwhile:

1. What a frame loses at a higher rate, on an NVIDIA card. The table has
   decibels and SSIM at 60, 120 and 165 frames a second, for 2 to 32 Mbit/s:

   ```bash
   CAST_QUALITY_TABLE=<file> cargo xtask hardware rates
   ```

   A bitrate from which 120 is within half a decibel of 60 would be one above
   which the rule can let every frame go, however much is spent.
2. That NVENC still passes its tests, and that `encode_ms` stays below a
   refresh, 6 ms at 165 Hz:

   ```bash
   cargo xtask hardware nvidia
   ```

   No test looks at the level it writes. After a stream of H.264 of 1440p to a
   client on 165 Hz, a decoder that accepts it is `OpenH264`, with
   `CUDA_VISIBLE_DEVICES=-1` in the environment of the client.
3. A narrow link at twice the frames. With a client in a window on a display of
   120 Hz or more, once as below and once with the display set to 60 Hz:

   ```bash
   cargo run --release -p cast-host -- --test-pattern --width 1920 --height 1080 --fps 120
   cargo run --release -p cast-link -- --listen 127.0.0.1:30000 --host 127.0.0.1:47800 \
       --rate 5 --delay 20
   cargo run --release -p cast-client -- 127.0.0.1:30000 --fingerprint <fingerprint>
   ```

   Then with `--rate 10` and `--rate 40`, and with `--lose-one-in 50`. In the
   line of the host, `asked_fps`, `asked_mbit`, `skipped_for_connection` and
   `keyframes`; in that of the client the latency and the frames lost. On the
   narrow ones both runs should say the same.
4. How long the picture stands still when a real desktop is asked for another
   rate: move the window of the client from a display to one of another refresh
   rate, and look for the gap in the host's `fps`.


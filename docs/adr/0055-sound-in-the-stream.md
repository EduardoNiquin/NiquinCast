# 0055. Sound in the stream

- Status: accepted; refined by 0063 (a source that comes back by itself, on
  Windows) and 0065 (by which way prompt messages go)
- Date: 2026-12-28
- Refines: 0002 (a third thread of a host), 0004 (a third way of sending),
  0030 (what a datagram may carry), 0037 (how much QUIC holds of what is to
  leave), 0050 (what a loss costs, and how sound and picture go together)
  and 0051 (what a factory opens)

## Context

`cast-audio` captures, codes, evens out and plays sound
([ADR 0050](0050-a-crate-for-sound.md)), and no stream carried it. A piece of
sound is some 160 bytes, a hundred times a second. The transport had two ways
of sending a message, and neither is right for it:

- **Reliable** messages wait for one that was lost. A round trip later the
  turn of a piece of sound is over.
- **Unreliable** ones leave in the order they were handed over, so a piece of
  sound waits behind a keyframe. Parity over a message of one datagram is a
  copy that leaves right behind it and is lost with it in a burst. A repair
  comes a round trip and more than 10 ms later. Sound would also push frames
  out of what is kept for repairs, the last 64 messages, which at 160 messages
  a second is 0.4 s; and count as something that waits, which holds frames
  back.

## Decision

**A third way of sending: prompt**

- `MessageSender::prompt` gives a `PromptSender`, which a thread of its own
  may use. A prompt message fits in one datagram, leaves ahead of every other
  message and of answers to requests, and is never waited for. It has no
  parity, no number and no repair. It counts neither as waiting nor as in
  flight, so it is never why a connection is called congested. When eight wait
  the next one is dropped: the connection is carrying nothing just then.
- It is a sender of its own and not a class of `send`, so that the thread of
  the sound shares no lock with the one that streams, which may be busy
  computing the parity of a frame.
- On the wire it is a third kind of datagram. The QUIC mapping is version 5.
- **QUIC is given 16 KiB of datagrams at a time, not 64.** They leave in the
  order they were given, so what QUIC holds is what a prompt message waits
  behind: at 2.5 Mbit/s, 200 ms of them. On a link of 1 Mbit/s, which sound
  fills together with the least that the encoder makes, all 64 were a queue
  that never drained, and picture and sound came 0.4 s later than with 16.

**Each piece of sound brings the one before it.** What a lost packet is worth
was decided by measuring (below). A loss that is concealed can be heard: with
2% lost, 7% of the frames are off by more than -20 dB. With the frame before
carried along, a packet lost alone costs nothing but the 10 ms that the next
one takes, and the buffer learns to wait for those only on a network that
loses: it goes by when pieces came, and a piece that came with the next packet
came late. It costs 130 kbit/s, always.

- Bursts it mends in part, where frames leave between the pieces of sound and
  fill most of the burst: of 110 pieces lost a minute 40 are guessed. Two
  frames carried along would leave 5, for as much again and 6 ms more of
  delay. On a narrow link the bits are worth more to the picture.
- Opus's own redundancy exists for speech at low rates alone: its codec for
  music, which low delay means, has none.
- After a pause the frame before is of no use, and is not sent.

**On the host** the sound is a field of `HostStages`, which the factory opens
for each client with the epoch of the screen, so that pictures and sound are
stamped by one clock. A thread waits for sound, encodes it and sends it,
whatever the stream does. What cannot be captured or encoded any more is said
once, and the stream goes on without it.

**On the client** the thread that receives puts what arrives in the buffer,
and the player takes from it. When a piece arrived is when it was put there:
what the thread did meanwhile, such as decode a frame, makes sound late as a
network does, and the buffer has to know. Without an output the client says so
once and shows the pictures.

**The picture never waits for the sound.** Both carry the time of one clock,
and the client says once a second how old each was: `latency_ms` and
`sound_ms`.

- Sound that comes behind its picture is noticed from some 125 ms on, and
  sound that comes ahead of it from some 45 ms (ITU-R BT.1359).
- On a network that carries the stream they are within some 30 ms of each
  other, once the buffer has settled.
- **The sound waits for a picture that is late.** Sound does not queue, and is
  not asked for again, so whatever holds the picture up leaves the sound
  ahead: 172 ms at a round trip of 260 ms with losses in bursts, 50 to 60 on a
  link of 1 Mbit/s. The buffer then holds it until it is 45 ms ahead and no
  more. It goes by how old the pictures of the last second were, and gets
  there as it does everywhere, half a percent faster or slower, 5 ms each
  second. It adds 100 ms at the most, because more would be left out at once,
  and heard, when the picture is in time again; so in the first of those
  cases sound stays some 110 ms ahead.
- **What came late in the first second is forgotten after the second one.** A
  client that opens its decoder and a connection that finds out what it
  carries hold up the first pieces, by 40 ms and by 120 at 260 ms. The buffer
  went by them for ten seconds.

**`--no-sound`** on both programs. A client without a window plays nothing
either: it is there to count.

## Alternatives ruled out

- **The unreliable class.** On a link of 20 Mbit/s and 7 ms the slowest
  hundredth of the sound took 35 ms in it and 25 as prompt messages, and the
  host held back 83 frames in place of 31; at 10 Mbit/s and 260 ms, 99 in
  place of 21.
- **A second connection for sound.** It would have a congestion controller of
  its own beside the other's, and a second path to find.
- **The client says whether it plays.** Sound to a client that does not costs
  300 kbit/s. It can be added to the greeting when somebody misses them.
- **The test pattern with a tone of its own.** Two machines that play a tone
  all day are no pleasure, and what is to be tried is the capture.

## Consequences

- Sound takes 300 kbit/s of a connection with its headers, whatever the link
  carries, while something plays.
- Host and client on one machine hear each other: the client plays into the
  output that the host captures, over and over. One of them needs
  `--no-sound`.
- The host goes on playing what its client hears. Its user can mute it: what is
  captured is the sound before the volume of the output.
- Sound is taken off the connection by the thread that decodes frames. A
  decoder that takes long over one holds the sound up for that long, and the
  buffer makes up for it with delay.
- Sound that failed comes back with the next client, not before.
- A client of an older version is refused by TLS now, which does not say that
  the versions differ, because the version of the mapping changed.

## Measurements

On the development machine, with `cast-link` or its relay between the two
ends. Nothing here was heard by a person or played on a sound card, and
nothing ran on Windows.

**What a lost packet is worth.** Packets of 10 ms beside a stream of 12 Mbit/s
over a link of 20, for a minute each, 2% of the datagrams lost; the buffer was
then run over what had arrived, with a player that takes 10 ms at a time. In
each cell: pieces guessed a minute, and how long sound was held in ms.

| Round trip, losses | lost a minute | alone | the one before | two before |
|---|---|---|---|---|
| 7 ms, alone | 120 | 120, 24 | 0, 28 | 0, 28 |
| 7 ms, five in a row | 113 | 113, 28 | 42, 32 | 6, 36 |
| 260 ms, alone | 114 | 114, 23 | 1, 29 | 0, 29 |
| 260 ms, five in a row | 106 | 106, 22 | 35, 28 | 0, 34 |

Without frames between the pieces a burst takes five pieces in a row, and the
one before mends one of them: 96 guesses of 120 at 7 ms, 92 of 115 at 260.

**How much QUIC holds.** The slowest hundredth of the sound, in ms from the
sender to the receiver, on a link of 2.5 Mbit/s with keyframes of 40 KB; and
frames sent of 482 on a connection without a link that is offered 1.5 Gbit/s,
three runs:

| KiB | 7 ms | 260 ms | frames |
|---|---|---|---|
| 64 | 118 | 254 | 259, 228, 348 |
| 32 | 110, 118 | 254 | 261, 224, 232 |
| 16 | 90 | 236 | 215, 181, 339 |
| 8 | 64, 71 | 226 | 177, 182, 227 |

The real host and client at 1 Mbit/s and 60 ms: frames waited 567 ms in the
host with 64 KiB and 173 with 16; without sound, 25 to 41.

**Beside the picture.** The real host and client, a test pattern of 1080p60, a
tone played into a private PipeWire and the client playing into another output
of it; picture decoded on the processor, a frame late. Medians of 21 s, from
the fifth on, of three runs without sound and of three with it. Where the link
carries the stream, the two differ by no more than the runs of one kind do.

| Link | frames/s | `host_ms` | `queue_ms` | `decode_ms` |
|---|---|---|---|---|
| none | 60, 60 | 4.7 to 5.1, 5.0 to 5.6 | 0.1, 0.1 | 22, 22 to 24 |
| 20 Mbit/s, 7 ms | 60, 60 | 5.2, 5.3 to 5.6 | 4.0, 4.0 | 22, 22 to 23 |
| 20 Mbit/s, 260 ms | 60, 60 | 4.8, 4.8 to 5.1 | 4.0, 4.0 | 22, 22 to 23 |
| 2.5 Mbit/s, 7 ms | 17 to 18, 19 to 49 | 9 to 10, 8 to 9 | 56 to 57, 27 to 53 | 63 to 68, 26 to 60 |
| 2.5 Mbit/s, 260 ms | 60, 60 | 5, 5 | 9 to 10, 9 to 15 | 21, 21 |
| 1 Mbit/s, 60 ms | 39 to 40, 21 to 22 | 8, 9 to 10 | 26 to 37, 172 to 173 | 29 to 30, 51 to 53 |

At 2.5 Mbit/s and 7 ms the stream with sound was the better one, because its
encoder was asked for less. At 1 Mbit/s the encoder makes no less than 0.5,
and sound costs the picture nearly half its frames and 170 ms.

How old the sound was, in ms, against the picture, once it had settled, which
takes 5 ms each second from some 35 above (at 260 ms, 85): 27 to 44 against 28
to 56 without a link, where the picture is as old as the refresh it meets makes
it, and 161 against 175 at 260 ms. Behind it by 60 to 70 at 2.5 Mbit/s and
260 ms. With 2% lost five in a row at 260 ms the picture was 350 to 390
old, and the sound ahead of it by 102 to 117 with the wait and by 139 to 172
without; at 1 Mbit/s by 42 and by 59.

What a client played was recorded: a tone without a step in it that is not its
own, with and without losses. A host without PipeWire and a client without an
output each said so once, and the pictures went on.

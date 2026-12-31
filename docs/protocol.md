# Protocol

Version: **19**. Implemented by `cast-proto`; its tests pin the layouts below.
`cast-session` implements the connection flow.

Host and client exchange messages over a transport that delivers each message
whole, so messages carry no length field. All integers are little-endian.

## Time

Every time in a message is a `u64` of microseconds.

A host has a **stream clock**, which counts from a moment the host fixes
before it greets its client or opens its screen, and runs on evenly from
there. What a host says about time is a reading of that clock. The readings
mean nothing on another machine by themselves: a client relates them to its
own clock with [Ping and Pong](#ping-and-pong).

## Delivery

Every message is sent with one of three delivery classes, which the transport
provides:

| Class | Guarantee |
|---|---|
| Reliable | Arrives exactly once, after every reliable message sent before it |
| Unreliable | Arrives whole or not at all, in any order relative to other messages |
| Prompt | Like an unreliable one, but leaves ahead of every other message, and is lost for good when it is lost |

| Message | Class | Why |
|---|---|---|
| Hello | Reliable | The connection cannot start without it |
| Video | Unreliable | A frame that arrives late is worthless: a newer one replaces it |
| Sound | Prompt | It is worth nothing after its turn to be heard, and must not wait behind a keyframe |
| Keyframe request | Reliable | The stream cannot go on without its answer |
| Missing | Reliable | The stream cannot go on without its answer |
| Ping, Pong | Reliable | A client waits for the answer to one ping before it sends the next |
| Decode rate | Reliable | It holds until the client says otherwise, so it has to arrive, after what the client said before |
| Control | Reliable | It holds until the host says otherwise |
| Pointer, Motion, Wheel, Button, Key, Let go, Next display | Reliable | A button that goes down has to come up, where the pointer was by then |
| Pad, Pad gone, Rumble | Reliable | Each holds until the next one |
| Pointer unseen, look, shape, place, following, held | Reliable | What the pointer looks like holds until it changes, and a number means nothing before the shape it stands for |
| Refused | Reliable | It is the last the client hears |
| Pairing share, pairing proof, server of the host | Reliable | Each step waits for the one before it |

The class of a message also limits its size. A side ends the connection when
it receives a larger one:

| Class | Largest message | Accepted by |
|---|---|---|
| Reliable | 64 KiB | The host |
| Reliable | 96 KiB | The client, for the largest shape of a pointer |
| Unreliable | 64 MiB | The client; a host accepts none |
| Prompt | What one datagram carries | The client; a host accepts none |

## Message

| Field | Type | Meaning |
|---|---|---|
| tag | `u8` | Message type |
| body | bytes | Depends on the tag |

| Tag | Message |
|---|---|
| `0x01` | Hello |
| `0x02` | Video |
| `0x03` | Keyframe request |
| `0x04` | Ping |
| `0x05` | Pong |
| `0x06` | Decode rate |
| `0x07` | Missing |
| `0x08` | Control |
| `0x09` | Pointer |
| `0x0A` | Wheel |
| `0x0B` | Button |
| `0x0C` | Key |
| `0x0D` | Let go |
| `0x0E` | Motion |
| `0x10` | Refused |
| `0x11` | Sound |
| `0x14` | Pad |
| `0x15` | Pad gone |
| `0x16` | Rumble |
| `0x17` | Next display |
| `0x20` | Pointer unseen |
| `0x21` | Pointer look |
| `0x22` | Pointer shape |
| `0x23` | Pointer place |
| `0x24` | Pointer following |
| `0x25` | Pointer held |
| `0x30` | Pairing share |
| `0x31` | Pairing proof |
| `0x32` | Server of the host |

Any other tag is an error.

## Hello

The first message each side sends.

| Field | Type | Meaning |
|---|---|---|
| magic | 4 bytes | ASCII `NQCT` |
| version | `u16` | Protocol version of the sender |
| count | `u8` | Number of codecs that follow |
| codecs | `count` × `u8` | Codec identifiers, see [Video](#video) |
| window | `u64`, or nothing | From a client: a number drawn by lot, the same for as long as its window is open |
| age | time, or nothing | How long ago that window was opened |

A host lists the codecs it can send, the one it wants most first. A client
lists the codecs it can show. One that lists none comes to
[pair](#pairing), and is streamed nothing.

There is no stream between sides whose magic or version differ.
Versions must match exactly. What follows the version belongs to that
version: a side that reads another version reads no further, so that the
difference in versions is what it reports. Between sides of the same version,
a codec identifier that is not in the table and extra bytes are errors. A
codec listed twice counts once.

The window and its age come together or not at all, and the message ends after
them. A host sends none, nor does a client that comes to pair. Without them a
client counts as a window that was opened just now. They tell the windows of one
client apart, which all prove the same identity, and give none of them any
right ([ADR 0076](adr/0076-streams-that-go-on.md)).

### What never changes

Peers of different versions have to find out that they are, whichever two
versions they are. So this holds in every version:

- The first message each side sends is Hello, on the reliable stream, and
  neither waits for the other's to send its own.
- Hello begins with these seven bytes: the tag `0x01`, `NQCT`, and the
  version, a `u16`, little-endian.
- A host that finds that the versions differ keeps the connection until its
  client has read its Hello: see [Refusing a client](#refusing-a-client).

Everything after those seven bytes, and every other message, may change with
the version.

## Video

One encoded frame, sent by the host.

| Field | Type | Meaning |
|---|---|---|
| sequence | `u64` | Frame counter, starting at 0 |
| independent from | `u64` | The frame depends on no frame numbered this or higher |
| captured | time | What the stream clock read when the frame was captured |
| sent | time | What it read when the host handed the frame to the transport |
| flags | `u8` | Bit 0: keyframe. Other bits are reserved, sent as 0 and ignored |
| codec | `u8` | Codec identifier |
| payload | bytes | The codec's bitstream; runs to the end of the message |

| Codec | Identifier | Payload |
|---|---|---|
| Raw | `0x00` | See [Raw payload](#raw-payload) |
| H.264 | `0x01` | One access unit, as an Annex B byte stream |
| HEVC | `0x02` | One access unit, as an Annex B byte stream |

A keyframe can be decoded without any frame before it. In H.264 and HEVC it
carries the parameter sets it needs, so a stream can be picked up at any
keyframe. Every other frame depends on frames before it, and on none after.

`independent from` says which of the frames before it a frame may depend
on: none numbered `independent from` or higher. A client that decoded
every frame before that number, and none from it on, decodes the frame
whole. It is the frame's own number for a frame that may depend on every
frame before it, zero for a keyframe, and the number a client said in
[Missing](#missing) for the frame that answers it. A value above the
frame's own number is an error. A frame never depends on a frame that a
frame before it said it is independent of: what the host left out of what
it refers to stays out.

H.264 and HEVC carry pictures of 8 bits a sample, with colour at half the
size in each direction (4:2:0), in the colours of BT.601 and in limited
range. The stream says so itself. Every sequence parameter set of H.264
allows gaps in the numbers of frames (`gaps_in_frame_num_value_allowed_flag`),
so that a decoder that never got the frames a later one is independent of
goes on from it.

### Raw payload

Uncompressed pixels, for trying the rest without a codec.

| Field | Type | Meaning |
|---|---|---|
| width | `u32` | Width in pixels |
| height | `u32` | Height in pixels |
| format | `u8` | Pixel layout |
| pixels | bytes | Rows from top to bottom, without padding between them |

| Pixel layout | Identifier | Bytes of a pixel |
|---|---|---|
| BGRA | `0x00` | Blue, green, red, alpha |
| BGRX | `0x01` | Blue, green, red, and one that means nothing |

A payload whose pixels are not exactly what its width, height and layout
call for is an error.

## Connection flow

1. Both sides send Hello as soon as the connection exists, without waiting for
   the other.
2. Each side waits for the other's Hello, for at most 5 seconds. A Video
   or Sound message that arrives first has overtaken the greeting; it is
   discarded, and at most 64 are. A side whose wait runs out, or that receives one more
   such message, ends the connection.
3. The two greetings settle the codec of the stream: the first of the host's
   codecs that the client lists too. Each side works it out for itself. If
   there is none, there is no stream. A client that listed no codec at all
   goes on with [Pairing](#pairing) instead.
4. The host opens its screen, which takes as long as its user takes to allow
   it. The client waits, without a limit: a host that has greeted it and has
   not [refused](#refusing-a-client) it will send it a stream. Until then the
   host serves nothing the client says, and it answers a ping once it does.
5. The host sends Video messages in that codec, and [Sound](#sound) if it has
   any, until the stream ends, then closes the connection in an orderly way. A client that leaves earlier
   closes the connection in an orderly way too, which ends the stream. A
   client ends the connection when it receives a frame of another codec.

A second Hello after the first is an error. After its Hello a client sends
requests for a keyframe, Missing, pings and decode rates, what its user does
once its host has [let it](#control), and nothing else: a host ends the
connection when it receives anything else from it. A client ends it when its
host asks for a keyframe, sends Missing, a ping, a decode rate or input,
or sends a pong that answers no ping the client is waiting on. A client
never sends Refused.

## Refusing a client

A host streams to one client at a time, of those it knows, and tells the
others why not.

**Refused**, sent by a host after its Hello, as its last message:

| Field | Type | Meaning |
|---|---|---|
| reason | `u8` | Why the client is streamed nothing, or nothing more |

| Reason | Identifier | When |
|---|---|---|
| Busy | `0x00` | Another client is streamed to |
| No screen | `0x01` | The screen could not be opened, or could no longer be captured or encoded |
| Replaced | `0x02` | The same client, by the identity it proved, connected again, and that connection takes the place of this one. It may come in the middle of a stream. Also to a window that is back after it had lost its connection, when another one of the client that was opened later has the stream |
| Unpaired | `0x03` | The host does not know the client. It may come in the middle of a stream, when the host has forgotten it |
| Not inviting | `0x04` | The client came to [pair](#pairing), and the host has no code: it shows none, or the one it showed was used, ran out or was guessed wrong too often |
| Wrong code | `0x05` | The client came to pair, and its proof was not the right one |
| Screen lost | `0x06` | The graphics card that the screen was on is gone, in the middle of a stream. It may be back in a moment, and the client may connect again |
| Rights changed | `0x07` | What the client may do was changed at the host in the middle of its stream. It may connect again at once, and is let in by what it may do now |

Any other reason, and extra bytes, are errors.

A host that has no code to pair with sends Unpaired and Busy right after its
Hello, without waiting for that of the client: whatever the client came for,
it is not to be had. One that has a code waits for the Hello first.

That the versions differ, or that there is no codec in common, has no reason
here: the Hello of the host says it, and a client reads no further.

In all these cases it is the client that ends the connection, once it has
read why. The host keeps it open until then, for at most 5 seconds, or 3 in
all from when it takes the stream from a client, and listens to nothing the
client says. A client that is not let in within 20 seconds is hung up on. It drops a client that breaks the rules
of this document at once.

## Pairing

A client and a host that do not know each other find out that their users
gave them the same code, and that nobody is between them
([ADR 0064](adr/0064-pairing.md)).

| Message | Body |
|---|---|
| Pairing share | 33 bytes: the letter `A` from the client or `B` from the host, and a point |
| Pairing proof | 32 bytes |
| Server of the host | The rest of the message: text in UTF-8, of 512 bytes at the most |

1. The client sends its share after its Hello, which lists no codec.
2. The host answers with its own, or with [Refused](#refusing-a-client).
3. The client sends its proof.
4. If that is right, the host remembers the client and sends its own proof. If
   it is not, it sends Refused, with *wrong code*.
5. Right after its proof, the host says through which server it is found from
   other networks, as `name:port/fingerprint`, or with nothing in the message if
   it is found through none ([ADR 0080](adr/0080-less-to-do-by-hand.md)). It is
   said to nobody who has not shown that they have the code. The name is an
   address, one of IPv6 in brackets, or up to 253 ASCII letters, digits, `-`, `.`
   and `_`; with anything else it is nonsense. The client asks there for this
   host and for no other.
6. If the proof of the host is right, the client remembers the host. It then
   reads what comes after it, closes the connection, and makes another one to be
   streamed to. The two are paired whether that is a server, nonsense, or never
   comes.

Each side waits for the next step for at most 5 seconds. Anything else in the
place of a step is an error and ends the connection, and so is a share that is
no point of the group of prime order. The host counts a guess when a proof is
wrong, and at no other time.

What is computed is SPAKE2 over edwards25519 as python-spake2 and the crate
`spake2` do it, with the constants `M` and `N` of theirs:

- The password is the eight digits of the code, in ASCII, without the hyphen.
- The identity of A is the ASCII text `niquincast pairing 1 client `, with the
  space at its end, followed by the 32 bytes of the fingerprint that the
  client proved on this connection. That of B is `niquincast pairing 1 host `,
  followed by those of the fingerprint of the host. Each side takes its own and
  the one that the other proved to it.
- Both get a key `K` of 32 bytes: the SHA-256 of the SHA-256 of the password,
  the SHA-256 of the identity of A and that of B, the point of A, the point of
  B and the one they share, in this order.

The proofs are the confirmation of RFC 9382, section 4, over the two shares
in the place of the transcript, which `K` has in it already:

- `KcA || KcB` = HKDF-SHA-256 of `K`, without a salt, with the info
  `ConfirmationKeys`, 64 bytes long, cut in two halves.
- The proof of the client is HMAC-SHA-256 with `KcA` over the share of the
  client followed by that of the host, 66 bytes. The proof of the host is the
  same with `KcB`.

### Pairing through a server

Two that share no address say the same through the pipe that a
[server](#signaling) gives them
([ADR 0085](adr/0085-paired-from-another-network.md)). They speak TLS 1.3 in it, the
client as the client, with the ALPN name `niquincast-pairing/1`, and each proves an
identity that the other takes whichever it is. Every message then goes as its length, a
`u32` of 4,096 at the most, and its bytes, and all of them are reliable. The end of the
connection is that of TLS: one without its last word is lost.

Both greet as on any connection, and neither lists a codec. A client that lists one is
refused with *unpaired*. What comes then is as above.

`crates/cast-identity/testdata/exchange.py` computes all of it once more, and
the tests of `cast-identity` hold the crate to its values.

## Sending video

While the transport reports that the connection is congested, the host holds
its newest captured frame back, before encoding it, and leaves it out when a
newer one comes first: a frame that would wait behind earlier ones is worth
less than the next one. `sequence` counts the frames that are sent, so a
frame left out is not a gap.

The first frame of a stream is a keyframe. After it the host sends one when
its client asks, in the next frame it sends, and no more often than every
250 ms: a client that asks more often is given fewer than it asks for.

A client that says it lacks the frames from a number on is sent, in the
next frame, one independent of them, where the encoder can leave them out
of what it refers to: it can while it still refers to a frame before them,
about the last 16 frames it made since its last keyframe, or fewer in H.264
of a picture larger than 1080p. Otherwise the
answer is a keyframe, at the spacing of keyframes. Several reports before a
frame are answered together, by the earliest number they say; a keyframe
answers them too. While the screen stands still, the host sends the last
picture again to answer.

A client that has said a [decode rate](#decode-rate) is sent no more
frames a second than it said. The host holds a frame back, before encoding
it, until the client is due one, and leaves it out when a newer one comes
first, as it does while the connection is congested. The next frame is due
a second divided by the rate after the last one was due, or after the last
one went if that was more than a frame's time later: two frames may go
close together, never more. Every frame waits its turn, the picture of a
screen that stands still sent again, a keyframe that was asked for and a
frame that answers Missing among them. What a client says takes effect at
once, and after that no more often than every second: what it says
meanwhile takes effect, the newest of it, a second after the last change.

## Receiving video

Unreliable delivery means frames can go missing or arrive out of order. The
client keeps the sequence number it expects next and, for each frame:

- **Lower than expected:** discards it. A newer frame arrived before it.
- **Higher, and dependent on the one expected:** the frame arrived before
  frames it depends on, which may still come: the network may have delayed
  them, or the transport may be asking for what it lost. It waits for
  them, no more than 128 frames or 32 MiB of them at once. When they come,
  they and the frames that waited are taken in order. Once the frame has
  waited as long as the transport takes to repair the one it waits for
  twice, by the round trip that frames see then, the client sends Missing
  with the number it expects, and the frame waits on: the frames it depends
  on and the answer may each come first. That round trip is the shortest
  the client knows from its pings and the least queue that the frames
  which wait found on their way; the wait is two of those round trips and a
  quarter and 65 ms, at most a second.
- **Equal, or independent of the one expected, or once the wait is given
  up:** the frames skipped in between count as lost. If any was skipped and
  the frame depends on one of them, it depends on a frame that is missing.
  The wait is given up when more frames would wait than may, and when the
  stream ends.

A frame that depends on a missing one cannot be decoded, and neither can
those after it, until a frame independent of the first missing one, or a
keyframe. The client discards such frames and sends Missing with the number
of the first frame it lacks. A frame that is no keyframe and fails to
decode breaks the stream until a keyframe: the client asks for one. It asks
again when another such frame arrives, or while frames wait beyond their
time, and no more often than every 500 ms: a request is delivered reliably,
and the host remembers it. A stream starts the same way: nothing is decoded
before its first keyframe, and a client that lacks frames from number 0 on
asks for a keyframe.

A client that falls behind its host may also leave frames out, and then
sends Missing with the first it left out, in the same way.

A client whose decoder is why it falls behind says so with a
[decode rate](#decode-rate). It measures how long its decoder takes over
each of its last 32 frames that are no keyframes. It asks to be sent nine tenths of the frames a
second its decoder decodes by them, once it has measured 8 at least, when
it is more than 100 ms behind, the bound by which it leaves frames out, its
decoder takes longer over a frame than there is between the last frames
that arrived, and that is fewer than it asked for before. Then it may leave
out what waits at once, however soon after its last catch-up: those frames
were sent before its host knew. Once its decoder has room for a fifth more
than it asked for, it asks for that; for twice as many, it asks for every
frame again. It says nothing within a second of the last thing it said.

A keyframe that cannot be decoded is an error, and ends the connection. A
client that decodes another codec too may connect again, and leave the first
out of its greeting.

A client may refuse pictures of more than 8,192 by 4,352 pixels, or as many in
another shape. A host may send a picture smaller than its screen, of the same
shape, where its encoder takes none as large.

## Sound

What the host plays, sent by the host: a piece of 10 ms, and the piece before
it once more.

| Field | Type | Meaning |
|---|---|---|
| number | `u64` | Counts the pieces, starting at 0 |
| captured | time | What the stream clock read when the first sample of the piece was captured |
| length | `u16` | Bytes of the payload that follows |
| payload | `length` bytes | One Opus packet that holds one frame of 10 ms, of 48 kHz, in stereo |
| captured before | time | The same of the piece numbered one less |
| payload before | bytes | Its payload; runs to the end of the message |

The last two fields are left out together: for the first piece, for one that
comes after a pause, and for one before which a piece was left out. In the
piece numbered 0, extra bytes are an error.

A host sends sound to every client it streams to, whether it plays it or not,
from when it has its screen until the stream ends. It sends nothing while
nothing plays. Numbers go on after a pause where they were, and only `captured`
moves on, so a client tells a pause from pieces that were lost: a number that
is missing is a piece that was lost. Before a host falls silent it sends 300 ms
of silence. It may have no sound at all, and does not say so.

A client that lost the message of a piece plays it from the next message,
which comes 10 ms later, and conceals what is still missing when its turn
comes. It takes pieces in any order, and each once. A payload that is no Opus
packet of 10 ms is a piece that was lost.

`captured` is of the clock that the `captured` of [Video](#video) is of, so a
client can tell how far apart the two are that it presents.

## Keyframe request

Sent by a client whose decoder failed, or that has decoded nothing. It has
no body; extra bytes are an error.

## Missing

Sent by a client that lacks the frames from a number on, and decoded
every frame before it: one never arrived, waited beyond its time, or was
left out to catch up.

| Field | Type | Meaning |
|---|---|---|
| since | `u64` | The first frame the client lacks |

Extra bytes are an error. See [Sending video](#sending-video) for the
answer.

## Decode rate

Sent by a client whose decoder decodes fewer frames a second than its host
sends: how many frames a second it is to be sent at the most.

| Field | Type | Meaning |
|---|---|---|
| most | `u16` | The most frames a second; 0 for every frame there is |

Extra bytes are an error. Any number is taken as it is: one above what the
host has changes nothing, and one below what the decoder decodes costs the
client its own frames. It holds until the client says another one.

## Control

How a client controls its host: with the pointer, its buttons and its wheel,
with the keyboard, and with gamepads.

**Control**, sent by a host:

| Field | Type | Meaning |
|---|---|---|
| allowed | `u8` | 1 if the client may control the host from now on, 0 if it no longer may |

A client may not control its host until it is told so. A host that lets it
says so before its first frame, and says when that ends; one that does not
says nothing. A host ends the connection when a client that was never let
sends any of the messages below. Once the control has ended it ignores what
was on its way.

What the user does travels in the order they did it, each thing in a message
of its own, sent by the client:

**Pointer**, the user moved the pointer:

| Field | Type | Meaning |
|---|---|---|
| x | `u16` | Where in the picture the user points, in 1/65,536 of its width from the left edge |
| y | `u16` | The same, of its height from the top edge |

**Motion**, the user moved the mouse while a program of the host holds the
pointer:

| Field | Type | Meaning |
|---|---|---|
| right | `i32` | How far to the right, in 1/256 of what the mouse counts, before the client's system accelerates it; to the left if negative |
| down | `i32` | How far down; up if negative |

**Wheel**, the user turned the wheel, or scrolled with a touchpad:

| Field | Type | Meaning |
|---|---|---|
| right | `i16` | How far to the right, in 1/120 of a notch; to the left if negative |
| down | `i16` | How far down, towards the end of a document; up if negative |

**Button**, a button of the pointer went down or came up:

| Field | Type | Meaning |
|---|---|---|
| button | `u8` | 0 left, 1 right, 2 middle, 3 back, 4 forward |
| down | `u8` | 1 if it went down, 0 if it came up |

**Key**, a key went down or came up:

| Field | Type | Meaning |
|---|---|---|
| usage | `u8` | Which key, by its place: its usage ID on the Keyboard/Keypad page (0x07) of the USB HID usage tables |
| down | `u8` | 1 if it went down, 0 if it came up |

**Pad**, the user holds one of their gamepads like this from now on. The first
for a slot says that one was plugged in:

| Field | Type | Meaning |
|---|---|---|
| slot | `u8` | Which gamepad, from 0 to 3 |
| buttons | `u16` | A bit for each button, set if it is down |
| left x | `i16` | The left stick, to the right; to the left if negative |
| left y | `i16` | The same, down; up if negative |
| right x | `i16` | The right stick, to the right |
| right y | `i16` | The same, down |
| left trigger | `u8` | How far the left trigger is pulled: 0 not at all, 255 all the way |
| right trigger | `u8` | The same of the right one |

| Bit | Button | Bit | Button | Bit | Button |
|---|---|---|---|---|---|
| 0 | South (A on an Xbox) | 5 | Guide | 10 | Right shoulder |
| 1 | East (B) | 6 | Start | 11 | Up |
| 2 | West (X) | 7 | Left stick | 12 | Down |
| 3 | North (Y) | 8 | Right stick | 13 | Left |
| 4 | Back | 9 | Left shoulder | 14 | Right |

**Pad gone**, a gamepad is not there any more:

| Field | Type | Meaning |
|---|---|---|
| slot | `u8` | Which one |

**Let go**, the user holds nothing down any more, on their gamepads neither,
has no body.

**Next display**, the user wants to see the next of the displays of the host,
has none either. A host that has another one to show goes on with that, and
after the last with the first; its frames may have another size from then on.
One that has not, or whose desktop has its user choose, goes on as it was.

And the other way, sent by a host to a client that controls it, **Rumble**, a
game has one of its gamepads rumble like this from now on:

| Field | Type | Meaning |
|---|---|---|
| slot | `u8` | Which one |
| strong | `u16` | How strongly its heavy motor turns; 0 is not at all |
| weak | `u16` | The same of its light one |

Any other value of `allowed`, `button`, `down` or `slot`, bit 15 of `buttons`,
and extra bytes in any of them, are errors. Every `usage` is valid. A host
leaves out a key it does not have.

A host moves its pointer to what the picture shows at that place: for a
display of `W` units at `X`, to `X + x · W / 65,536`. A client rounds a place
up to the next share, so that it comes back in the pixel it was made from. It
sends one when the pointer has moved within the picture, and before a Button
or a Wheel, which happen where the pointer is. While a button is held that
went down in the picture, a place outside it is told as the nearest one
inside; otherwise what happens outside is not sent.

Once it is told that the pointer is held, a client sends Motion instead of
Pointer, and none before a Button or a Wheel, until it is told a place (see
[The pointer of the host](#the-pointer-of-the-host)). A host takes either at
any time: what was on its way when that changed is done too. It hands the
counts on as those of a mouse and accelerates nothing itself; Windows moves
the pointer by them as its user has set it for a mouse.

Of places that wait to be sent with nothing between them, a client sends only
the newest; of Motions, likewise, their sum; and of Pads of one slot with the
same buttons down, the newest again. What the mouse does and the Pads of
other slots do not count as something between for a Pad, nor Pads for the
mouse. Everything else it sends. When it cannot, because more than 1,024
messages wait, it drops all of them and sends Let go in their place, and then
how each gamepad they spoke of is held by now.

A client sends a key that is held once, and not again when its system repeats
it: the host repeats it, or its desktop does. It sends Let go when its window
loses the focus, and nothing of its gamepads until it has the focus again but
which of them are there; then it sends a Pad for each on which something is
held.

A host holds down what the client said is down. It ignores a button or key
that goes down twice, and one that comes up without being down. It lets go
of all of it at Let go, when the control or the stream ends in any way, and
when it has heard nothing at all from the client for 1.5 seconds.

A host that has gamepads has one for each slot from its first Pad until Pad
gone, or until the control ends, and holds it as the last Pad says; at rest
where it lets go. One that has none ignores both. A gamepad that comes within
a second of the one before it in its slot may be left out until the next Pad
after that.

A host sends a Rumble when what games ask of a gamepad has changed, and again
every second for as long as it rumbles. A client lets a gamepad rest two
seconds after its last Rumble. It ignores one for a slot in which it has no
gamepad, and any that come after its control has ended.

## The pointer of the host

What a host whose pointer is no part of its picture says of it. A host whose
pointer is drawn into the picture sends none of these, and a client that has
been sent none takes the pointer to be there. A host that has sent some, and
whose pointer is drawn into the picture for a while, sends a shape of which
nothing is opaque, and its places.

**Pointer unseen**, there is none to be seen over the picture, because a
program has hidden it or because it is somewhere else, has no body.

**Pointer held**, a program holds it where it is, hidden, and the client's
moves do not bring it back, has no body.

**Pointer look**, there is one to be seen, and it looks like a shape the
client has:

| Field | Type | Meaning |
|---|---|---|
| number | `u8` | The number of the shape, below 64 |

**Pointer shape**, there is one to be seen, and it looks like this shape, for
which the number stands from now on:

| Field | Type | Meaning |
|---|---|---|
| number | `u8` | The number of the shape, below 64 |
| width | `u8` | Its width in pixels of the picture, from 1 to 128 |
| height | `u8` | Its height, from 1 to 128 |
| x | `u8` | The pixel it points with, from the left edge, below its width |
| y | `u8` | The same, from the top edge, below its height |
| pixels | 4 × `width` × `height` bytes | Red, green, blue and alpha of each, in rows from the top; the colours are not multiplied by alpha |

**Pointer place**, it is at this place, and it was not the client that has
moved it there, or it was held until now:

| Field | Type | Meaning |
|---|---|---|
| x | `u16` | Where in the picture it points, in 1/65,536 of its width from the left edge |
| y | `u16` | The same, of its height from the top edge |

**Pointer following**, it is where the client has moved it, after a place
was told, has no body.

Values outside of what is said here, and extra bytes, are errors. So is a
number in Pointer look that no shape was sent for. A host ends the connection
when a client sends any of these.

A host that has a pointer to tell of says how it looks before it says where
it is. It may leave out what a newer message of the same kind makes old. It
says every place to a client that does not control it. To one that does, it
says a place only when something else has moved the pointer there, and goes on
until the client has moved it: then it sends Pointer following, once. When
the control ends, it says the place.

A host says that the pointer is held only to a client that controls it: when
it is not to be seen, the client has sent a place since, and it is still not
to be seen 100 ms after the first of them. It stays held until the host says
a place, which it does as soon as the pointer is seen, wherever that is. A
look alone does not end it.

A client that controls its host shows a pointer of its own with these looks,
where its user has it, and draws the one of the host only from a place it is
told until its user moves theirs or it is told that the pointer follows.
When a pointer that was held is at a place again, the client moves its own
there.

## Ping and Pong

How a client learns what the stream clock of its host reads, and how long the
way to the host and back takes.

**Ping**, sent by a client:

| Field | Type | Meaning |
|---|---|---|
| asked | time | What the client's own clock read when it asked |

**Pong**, the answer of a host:

| Field | Type | Meaning |
|---|---|---|
| asked | time | The `asked` of the ping it answers, unchanged |
| heard | time | What the stream clock read when the ping arrived |
| answered | time | What it read when the host handed the pong to the transport |

In both, extra bytes are an error.

A client sends its first ping when the greetings are done, and the next one
500 ms after the answer to the last arrived. It has at most one ping without
an answer. Its clock is its own: it may count from any moment, and `asked`
means nothing to the host.

A host answers every ping with one pong, in the order the pings arrived. It
answers when it gets to it, which may be a frame later: `heard` and
`answered` say how long that was.

### Measuring latency

With `received` for what the client's clock read when the pong arrived, one
exchange gives:

- **Round trip:** `(received − asked) − (answered − heard)`. The time the
  host took to answer is no part of the way.
- **How far the stream clock is ahead of the client's:**
  `((heard − asked) + (answered − received)) / 2`, which is exact when the
  way there is as long as the way back, and off by half the difference when
  it is not.

The shorter the round trip, the less that difference can be. A client
remembers its last 16 exchanges and goes by the one with the shortest round
trip.

A frame is then as old, when the client shows it, as the client's clock says
since the moment the stream clock read `captured`. Between `captured` and
`sent` the frame was with its host; between `sent` and its arrival, on the
way.

## End of a connection

- **Orderly close:** the stream is over. Everything sent before the close was
  given the chance to arrive.
- **Anything else** (silence, a vanished peer): the connection was lost, and
  the side that notices reports an error. A client may connect again. It is a
  client like any other then: it proves its identity, greets, and is refused if
  its host no longer knows it, or another window of it was opened since. What it says and is sent begins anew, with the
  first numbers ([ADR 0076](adr/0076-streams-that-go-on.md)).

## QUIC mapping

Version: **6**. Implemented by the `quic` backend of `cast-transport`; its
tests pin what follows. See [ADR 0004](adr/0004-transport-contract.md),
[ADR 0006](adr/0006-real-time-flow.md),
[ADR 0008](adr/0008-clients-the-host-does-not-trust.md),
[ADR 0030](adr/0030-video-on-datagrams.md),
[ADR 0044](adr/0044-a-client-proves-who-it-is.md),
[ADR 0055](adr/0055-sound-in-the-stream.md),
[ADR 0065](adr/0065-a-direct-path-that-may-fail.md),
[ADR 0070](adr/0070-found-through-a-server.md),
[ADR 0072](adr/0072-a-relay-of-the-users-own.md) and
[ADR 0091](adr/0091-ways-that-come-back.md).

The connection uses TLS 1.3 with the ALPN name `niquincast/6`, where the
number is the version of this mapping. A side that looks for a
[direct path](#a-direct-path) offers or takes `niquincast/6+direct` too,
and prefers it. A client that is
[back](#a-first-connection-made-again) offers `niquincast/6+again` alone. The host proves an identity that the
client recognizes by its fingerprint
([ADR 0005](adr/0005-host-identity.md)). The client proves an identity of the
same kind: the host asks for its certificate in the handshake, and turns away
a client that shows none or does not hold its private key. Which identity it
is does not matter to the connection; the host is told, and
[refuses](#refusing-a-client) one it does not know. Only a client that comes
to [pair](#pairing) may take a host whose fingerprint it does not know.

Reliable messages travel on a unidirectional stream opened by their
sender, and unreliable and prompt ones in QUIC datagrams (RFC 9221), which
are never sent again. Both sides offer to receive datagrams.

### The reliable stream

The first byte of a stream says what it carries:

| First byte | Stream | Content after the first byte |
|---|---|---|
| `0x00` | Reliable | Any number of messages, each preceded by its length as a `u32` |

- A side opens at most one reliable stream. It finishes that stream when it
  closes the connection, and at no other time.
- One stream at a time may be open towards a side. A stream that ends
  before its first byte carries nothing, is ignored, and frees its place.
- No message is larger than 64 MiB. Below that, each side accepts what the
  protocol allows it to receive (see [Delivery](#delivery)), and the
  stream lets a sender send one such message before it is read.

### Unreliable messages in datagrams

The first byte of a datagram says what it carries:

| First byte | Datagram |
|---|---|
| `0x00` | A fragment of an unreliable message |
| `0x01` | A request for fragments of a message, from its receiver |
| `0x02` | A prompt message, which is all of the rest |
| `0x03` | A beat, of a connection that may [move](#a-connection-that-moves), and of no other |

An unreliable message is cut into fragments, each in a datagram of its
own: `k` of data, which hold the message, then `m` of parity. After its
first byte each has a header:

| Field | Type | Meaning |
|---|---|---|
| message | `u32` | Number of the message, counted by its sender from 0 on each connection, and from 0 again after the largest |
| length | `u32` | Length of the message, `L` |
| data | `u16` | `k`, at least 1 |
| parity | `u16` | `m`, at most `k` |
| index | `u16` | Which fragment this is: the data in order from 0, then the parity, below `k + m` |
| payload | bytes | `S` bytes, the same for every fragment of the message: an even number, at least 2 |

- Data fragment `i` holds the bytes of the message from `i·S`, `S` of them,
  the last one filled with zeros past the end of the message.
- Parity fragment `k + j` holds recovery shard `j` of Reed-Solomon over
  GF(2^16) as Leopard-RS defines it, for `k` original and `m` recovery
  shards of `S` bytes, in the high- or low-rate form that `reed-solomon-simd`
  3 chooses for those counts. Any `k` different fragments of a message
  give it back. The tests of the backend pin the parity of a message.
- A sender cuts a message into the fewest fragments that fit a datagram
  of the path, `k = ⌈L / R⌉` where `R` is the largest even payload the
  path carries after the header, and `S` is `L / k` rounded up to an even
  number. So `L ≤ k·S ≤ L + 2k`; a fragment that says otherwise breaks the
  rules. This sender takes the path to carry QUIC's least, a UDP payload
  of 1,200 bytes, and does not look for more: a path that QUIC found to
  carry more may stop, and a fragment cut for it could then not be sent,
  nor sent again ([ADR 0037](adr/0037-a-connection-that-keeps-to-its-path.md)).
  A receiver takes fragments of any size the rules allow.
- A sender sends the fragments of a message in order, data then parity,
  and every fragment of one message before any of the next.
- `m` is the least with which a message has to be asked for no more than
  once in 100 times, were the fragments lost at the share of its packets
  the sender found lost over the last one to two seconds, taken as 1/4 at
  the most, and as 1/100 at the least until the connection has sent 500
  packets, in runs of the length it found them lost in over the same
  time, at independent places; and no more than `k`, nor more than the
  code supports with `k`. A sender that found nothing lost sends no
  parity. The length of a run is what QUIC's acknowledgements say: a
  lost packet is one more of the run before it unless a packet sent
  between them was acknowledged, or acknowledgements reached further more
  than once since the last of that run was found lost. It is the bytes of
  the run a lost byte was in, on average, over those of the packet an
  acknowledged byte was in, to the nearest whole number. Where it is
  more than one, `m` covers whole runs: each run that reaches a message,
  beginning in it or up to a run's length before it, is taken to cost it
  a run's length of fragments. Where it is more than `k`, no `m` covers a
  run, and `m` is what it is in runs of one
  ([ADR 0040](adr/0040-parity-for-losses-in-bursts.md)). This is the
  sender's choice: a receiver takes any `m` the rules allow.

A **request** asks the sender of message `message` for the fragments at
`places`, or for every fragment of data when there is none:

| Field | Type | Meaning |
|---|---|---|
| message | `u32` | Number of the message |
| count | `u16` | How many places follow, at most 512 |
| places | `count` × `u16` | Places of fragments, each below `k + m` |

A receiver hands a message on as soon as `k` different fragments of it
have arrived; it has arrived when the last of them did. It ignores what
arrives of a message it has handed on or given up, and of one more than
1,024 numbers older than the newest it has heard of. It asks for a message
it cannot put together from what came:

- once a fragment of a later message, or the last fragment of this one,
  has arrived, an eighth of a round trip and 10 ms later; a later message
  that skips numbers makes the messages in between known, and nothing of
  them having come, they are asked for whole;
- once nothing of it has come for a retry time: a round trip, 25 ms, and an
  eighth of a round trip and 10 ms;
- for as many fragments as it lacks, those it lacks first in order, and as
  many again for each time it asked for it before;
- again after each retry time while it is still short, five times in all.
  The next retry time after the fifth, it gives the message up;
- while no later message, nor the last fragment of this one, has arrived,
  what it lacks may not have been sent yet: any fragment of it that comes
  starts the retry time again, and one that had not come before starts the
  five requests again. A message held up on its way is not given up while
  it goes on arriving
  ([ADR 0042](adr/0042-a-message-that-is-still-arriving.md)).

It also gives up a message when 64 others are being put together, or when
the fragments of incomplete messages would hold more than twice the
largest unreliable message it accepts, the oldest first.

A sender keeps the datagrams of the last 64 messages it sent, of 8 MiB in
all at the most, each for seven retry times by its own round trip after the
last of its fragments left. It answers a request for a message it keeps
with those of the fragments named that have left already, at most six times
for one message, ahead of the messages that wait to leave and within the
congestion window: the others are on their way. A request for a message it no longer keeps,
or asked for more often, is ignored. A side closes the connection when a
request names a message it never sent, or a place past the last fragment
of the message.

A **prompt** message leaves before the fragments and the answers to requests
that wait to leave. It has no number and no parity, and is not asked for. A
sender holds at most eight that wait, and drops what comes beyond them; it
does not count them when it judges whether the connection falls behind. A
receiver takes it as an unreliable message of its size.

A side closes the connection when a datagram of a kind not in the table,
shorter than a header, or a request whose count does not match what
follows arrives; when a fragment breaks a rule of the header, disagrees
with another fragment of the same message on `L`, `k`, `m` or `S`, or
announces a message larger than the side accepts; a side that accepts no
unreliable message closes it on any fragment, and on any prompt message.

### Pace, stalls and the end

- A side that has heard no acknowledgement for a round trip and 100 ms may
  send one packet every 50 ms although its congestion window is full
  ([ADR 0091](adr/0091-ways-that-come-back.md)).
- A side keeps taking and acknowledging what it is sent. It has stalled
  when, for 10 seconds, it lets no stream open or takes nothing of a
  message that waits for it on the reliable stream, or acknowledges nothing
  of what it was sent. A sender waits for the peer to acknowledge
  datagrams only while eight unreliable messages wait to leave, and that
  wait has the same limit.
- A receiver that does not take its messages loses unreliable ones: it
  holds eight complete messages, or fewer that take as many bytes as the
  largest it accepts, and what else arrives beyond its buffer
  of datagrams is dropped, the oldest first.

A side closes the connection when its peer does anything else: an unknown
first byte, a second reliable stream, a reliable stream that is reset or
ends inside a message, a message over the limit, a datagram that is no
fragment, or a stall.

| Close code | Meaning |
|---|---|
| 0 | Reserved: what QUIC sends when a connection is dropped |
| 1 | Orderly close, after delivering every message |
| 2 | The connection was dropped without being closed |
| 3 | The peer broke the rules above |
| 4 | This way is given up, or was never taken. What it carried goes on by another |

A host answers the first packet from an address with a QUIC Retry, and goes
on only with a client that proves it receives there. It lets a few clients
wait to be served and refuses the others before the handshake, as QUIC
refuses a connection. A host that stops listening closes the clients that
still wait with code 2.

A side that closes lets every datagram it was handed leave, then finishes
its reliable stream, and closes the connection once the peer has
acknowledged that: what left before had its chance to arrive. The
connection ended in an orderly way when the peer finished its reliable
stream or closed with code 1. Any other end means the connection was lost.

### A direct path

With the ALPN name `niquincast/6+direct`, and only then, the client opens a
bidirectional stream, and the two sides tell each other on it where the internet sees them
([ADR 0043](adr/0043-a-direct-path.md)). It carries words of 13 bytes:

| Field | Type | Meaning |
|---|---|---|
| kind | `u8` | `0x00` stay, `0x01` at, `0x02` off |
| kept address | 4 bytes | For *at*, the IPv4 address of the kept end, in network order; otherwise zero |
| kept port | `u16` | For *at*, its UDP port; otherwise zero |
| new address | 4 bytes | The same of the new end |
| new port | `u16` | |

Each side has two ends, which are sockets of its own: one that it keeps for
the whole search, and one that is new in each attempt.

1. The client says at which addresses the internet sees its two ends. The
   host answers with those of its own, or with *stay* if it does not know
   them, or does not know the client ([ADR 0064](adr/0064-pairing.md)), which
   it looks up anew for each search. The end that this host keeps is on port
   47810.
2. The kept end of each side goes with the new one of the other. Both sides
   send STUN binding requests (RFC 8489, no attributes) from each of their
   ends to the address of the one it goes with, every 50 ms, and answer each
   other's with a success response that has `XOR-MAPPED-ADDRESS`.
3. If none of the client's is answered in time, both sides open another
   end in place of the new one and start again at 1, up to five times. In time
   is within 200 ms for the first three attempts, and within a second for the
   others. The new end that is replaced goes on sending requests until a second
   after its first, and takes no notice of what comes
   ([ADR 0091](adr/0091-ways-that-come-back.md)).
4. If one is, and the path is the faster one, the client opens a second
   QUIC connection over it, with the ALPN name `niquincast/6`, on which it
   proves the identity it proved on the first. The host closes one that
   proves another, or whose client it no longer knows. The other end of each side is closed.
5. Otherwise the client says *stay*, and there is no direct path for now.

Either side names `niquincast/6+direct` unless its user turned the direct path
off, and so each knows whether the other did
([ADR 0080](adr/0080-less-to-do-by-hand.md)). A side whose user did asks no STUN
server and tells the other no address, by whichever way the two are connected.

A host takes no address of a private network, and accepts on either of its
ends nothing but one connection from the address that goes with it, of those
the client named last.

Messages go by the first connection from the start, and wait for none of that.
The client may begin a search whenever there is no direct path, each on a
bidirectional stream of its own; one such stream may be open at a time. This
client begins with the first one without a wait, and with none while the first
connection takes less than 10 ms there and back. For that it measures for up to a
second, each time before it would search, and the least counts: twenty times it
sends two [beats](#a-connection-that-moves) 5 ms apart, of which the host
acknowledges the second at once. If the least is 100 ms or more, that much and
150 ms are enough, and where there was a path until now it was measured already.
It waits a second after a search that found none, and twice as long
after each one more, up to five minutes. A path that stopped working before it had
lasted a minute counts as such a search, and after one that lasted longer the client
begins without a wait again. This host begins no more than one search a
second.

### A connection that moves

Where both sides named `niquincast/6+direct`, what this document calls the
connection may go by more than one QUIC connection, its ways
([ADR 0065](adr/0065-a-direct-path-that-may-fail.md)). The first connection
is way 0, and stays open until the end, or is
[made again](#a-first-connection-made-again). The direct path that the `n`th
search found is way `n`, counted from 1 by the streams the searches ran on.
Messages go by the direct path while there is one, and by way 0 otherwise.

**Unreliable and prompt messages** belong to the way they were sent by: each
way numbers its own from 0, and what was not whole when a way ended is
lost. Whatever arrives whole counts, by whichever way.

**Reliable messages** are numbered from 0 by their sender, whichever way
they go, and each comes with its number, a `u64`, between its length and its
content. When messages go by another way, the sender begins there with the
oldest that its peer has not confirmed. A receiver ignores one that it has.
One that leaves out a number breaks the rules. Each way has its own reliable
stream.

**A beat** goes by every open way at once, every 50 ms, ahead of whatever
waits. After its first byte it holds:

| Field | Type | Meaning |
|---|---|---|
| number | `u32` | Counts the beats of its sender, from 0 |
| taken | `u64` | How many reliable messages its sender has taken: it confirms all those numbered below this. More than were sent breaks the rules |
| over | `u32` | The last direct path that its sender gave up, or 0. Those before it are given up too |

**A direct path is given up** by either side, when

- way 0 has brought five beats, no two of them within 20 ms, since the
  direct path last brought a packet of any kind that proved to be the
  peer's, and the newest beat is five ahead of what the path had brought by
  then;
- the QUIC connection over it ends without being closed; or
- its peer gave it up: closed it with code 4, or says so in a beat.

A side that gives a path up closes it with code 4, sends a beat at once,
and never uses that path again.

**The end** of the connection is that of any of its ways that was closed in
order, or with code 2 or 3. A side that closes in order finishes the
reliable stream of the way in use, and closes every way once that is
acknowledged; if the way fails before, it does so on way 0. The connection
is lost when no way is left. If way 0 is, the connection goes on by the
direct path for as long as that works.

### A first connection made again

When way 0 is lost while there is a direct path, the client connects to the
address that it was given once more
([ADR 0091](adr/0091-ways-that-come-back.md)):

1. It opens a QUIC connection there with the ALPN name `niquincast/6+again`, and
   both prove the identities that they proved on the first one. A host that does
   not know the name refuses the handshake, and the connection goes on as it was.
2. The client opens a bidirectional stream, says the 36 bytes below, and
   finishes it:

   | Field | Type | Meaning |
   |---|---|---|
   | key | 32 bytes | What TLS exports from the first of all the connections, with the label `EXPORTER-niquincast-again` and an empty context |
   | searches | `u32` | How many searches for a direct path the client has begun, at least 1 |

3. The host answers with one byte, `0x01`, and finishes the stream too, if it has
   a connection with that key which began with a client of the same identity, that
   has not ended, that saw no more searches than that, and whose client it
   still knows. If not, it closes the new connection with code 4.
4. The new connection is way 0 from then on, in place of the one before, which
   either side closes with code 4 if it had not noticed that it is gone. This
   stream counts as the last search. So the next stream is one search more, and
   no number of a path comes twice.

This client tries at once, and then after a second, two, four and so on, up to
five minutes. One that was there for less than a minute counts as an attempt that
failed, and after one that was there for longer it begins at once again. A
connection that began by a relay is not made again so.

### An introduction

Two machines that share no address have no first connection to open a direct
path with. They say the same through a pipe that somebody else carries between
them ([ADR 0070](adr/0070-found-through-a-server.md)), such as the
[signaling](#signaling) service. The pipe is a stream of bytes each way, and
nobody trusts whoever carries it:

1. The two speak TLS 1.3 through the pipe, with the ALPN name
   `niquincast/6+introduced`, whose number is that of this mapping. The client
   opens it. Each proves its identity, as on any connection. The client goes on
   with the host it expects and no other, and the host with a client it knows
   and no other, that named the protocol. It goes on with each client once at a
   time.
2. Inside, they say the words of [a direct path](#a-direct-path), in the same
   order. Any path that is answered is taken, since there is none to compare
   it with. A host whose user turned the direct path off answers the first word
   with *off*, and a client whose user did does not begin at all: there is no
   other way for the two, and the client says which of them it was.
3. The client opens a QUIC connection over it with the ALPN name
   `niquincast/6`, on which both prove the same identities again.

That connection has one way, and is lost when its path is. The pipe is not
needed any more.

### By a relay

Whoever introduces the two may pass on whole datagrams between them instead, as a
[server with a relay](#the-relay) does
([ADR 0072](adr/0072-a-relay-of-the-users-own.md)). Then there is no pipe and no
introduction of the kind above:

1. The client opens a QUIC connection through the relay with the ALPN name
   `niquincast/6+direct`, or `niquincast/6` if either wants no direct path, and
   both prove their identities on it. The host goes on with a client it knows and
   no other.
2. That is way 0 of [a connection that moves](#a-connection-that-moves), and
   messages go by it at once. The client looks for [a direct path](#a-direct-path)
   from then on, beginning without a wait. A path is the faster one here if it
   takes no more than 20 ms longer, there and back, than the relay. By
   `niquincast/6` no path is looked for, and the connection stays with the relay
   until it ends.

Neither side sends more by the relay than the rate it was told.

## Signaling

Version: **3**. Implemented by `cast-rendezvous`, whose tests pin what follows.
See [ADR 0070](adr/0070-found-through-a-server.md), for the relay
[ADR 0072](adr/0072-a-relay-of-the-users-own.md), and for the names
[ADR 0085](adr/0085-paired-from-another-network.md).

A host and a client connect to a server over TCP, on port 443 unless its user
chose another, and speak TLS 1.3 with the ALPN name `niquincast-signal/3`, where
the number is the version of what is said. The server proves an identity whose
fingerprint its user gave to both. They prove theirs to the server.

Each side then sends messages: the length of what follows as a `u16`, at most
1,029, a byte that says what it is, and its fields.

| Kind | Message | Fields | From | Meaning |
|---|---|---|---|---|
| `0x01` | Here | | Host | It is there to be asked for. The first it says |
| `0x02` | Beat | | Host, server | The host is there still. The server answers each with one |
| `0x03` | Ask | host, 32 bytes | Client | It asks for the host with this fingerprint. The first it says |
| `0x04` | Asked | visit `u32`, client, 32 bytes | Server | To a host: the client with this fingerprint asks for it |
| `0x05` | Answer | visit `u32` | Host, server | From the host: it knows the client. From the server, to both: the pipe is open |
| `0x06` | Words | visit `u32`, 1 to 1,024 bytes | All | The next bytes in the pipe. Passed on to its other end |
| `0x07` | Over | visit `u32` | Host, server | The pipe is closed |
| `0x08` | Not there | | Server | To a client: the host is not there, or does not know it |
| `0x09` | Relay | visit `u32`, [pass](#the-relay), 169 bytes | Server | To both, in the place of its *answer*: the host knows the client, and the two are passed on. There is no pipe |
| `0x0A` | Enter | sealed part of a pass, 133 bytes | Host, client | It has come to the relay. The first it says, on a connection of its own |
| `0x0B` | Ready | | Server | Both have come. Datagrams follow |
| `0x0C` | Closed | | Server | The pass is good for nothing |
| `0x0D` | Invite | | Host | It shows a code, and wants a name. One that it had is over |
| `0x0E` | Invited | name `u32` | Server | To a host: its name from now on, a number below 1,000,000,000 |
| `0x0F` | Uninvite | | Host | It shows no code any more, and its name is over |
| `0x10` | Ask by name | name `u32` | Client | It asks for the host that has this name now. The first it says |
| `0x11` | Asked by name | visit `u32` | Server | To a host: a client asks for it by its name |

- A *visit* is a client that asks for a host. The server numbers those of each
  host. A client has one, which is number 0 to it.
- A host that does not know the client says nothing to the server either. A
  client that was not answered three seconds after it asked is told *not there*,
  whatever the reason, and never sooner.
- An answer may come for a visit that is over by then. It is ignored, and so are
  words.
- A pipe carries 16 KiB each way, and ends 40 seconds after the client asked. The
  server closes it with *over* to the host, and to the client by ending its
  connection.
- A host sends a beat every 10 seconds. It and the server give each other up after
  30 seconds without a word.
- A host that connects again takes the place of its older connection, which the
  server ends.
- The server ends the connection of whoever says anything else, and lets go of
  connections beyond its limits before the handshake, without a word. Whoever
  names no protocol in ALPN is let go of after the handshake.

- A name is shown and typed as nine digits, with zeros in front, in groups of
  three. The server makes it up at random. It ends with the connection of the host,
  and whoever has asked by it goes on.
- A host answers a client that asks *by name* while it shows a code, whoever that is.
  The two are always given a pipe and never a relay. A name that no host has, or that
  is asked for from an address that has tried 6 and then one every 10 seconds, is
  answered as a host that is not there is.

What goes through the pipe of a visit is [an introduction](#an-introduction), or for
one that asked by name [a pairing](#pairing-through-a-server).

### The relay

A server whose user wants that passes on the datagrams of the hosts that they named
and the clients these answer. A pass is

| Field | Type | Meaning |
|---|---|---|
| rate | `u32` | Thousands of bits a second that whoever has it may send, 28 bytes for the headers of each datagram among them |
| key | 32 bytes | What it signs with |
| sealed | 133 bytes | What the server knows of it, which nobody else can read |

What is sealed is for the server alone: a nonce of 12 bytes, and then, in
ChaCha20-Poly1305, the fingerprints of the host and the client, a number `u64`
that is larger with each introduction of the two, a byte that is 0 for the host and
1 for the client, the key again, and the tag of 16 bytes.

**By UDP** both sides go to the port of the server that has the number of its TCP
port. What begins with the eight bytes `\0nqrelay` is about the relay. All else is
passed on as it is, up to 1,500 bytes. One datagram of QUIC in 2^64 begins so too, and
is lost.

| Field | Type | Meaning |
|---|---|---|
| mark | 8 bytes | `\0nqrelay` |
| kind | `u8` | From a machine `0x01` enter, `0x02` leave; from the server `0x03` show, `0x04` wait, `0x05` ready, `0x06` closed |
| count | `u64` | From a machine: larger than in any that it sent before with this pass |
| sealed | 133 bytes | From a machine: of its pass |
| cookie | 16 bytes | From a machine, and in *show* |
| signature | 32 bytes | HMAC-SHA256 with the key of the pass, over all that comes before |

1. A machine says *enter* every 100 ms, with a cookie of zeros at first.
2. The server says *show* to one that comes without the cookie it gave to that
   address, which is good for one to two minutes. The machine says *enter* with that one
   at once.
3. The server says *wait* until both are there, and *ready* to both when they are.
4. A machine that has heard nothing for half a second says *enter* again, every
   100 ms, and from another port if it has heard nothing for two seconds. It gives
   the server up after ten.
5. One that needs the relay no more says *leave*, and the server says *closed* to
   the other. It says so too to both when either was silent for 15 seconds and
   their place is given back, when they are introduced again, and to all when the
   traffic of the month is used up.

The server says nothing to whoever is not signed for, to one whose count is not
larger than the last it heard with that pass, and to one with an old pass: of two that
were introduced again since, or that have no place. For a minute after its start it
takes passes of two that it does not know, which it may have given before.

**By TCP** come those that UDP brings no answer from in 1.5 seconds. They connect as
ever, and say *enter* as a message. After *ready* there are no messages on that
connection, but datagrams both ways, each after its length as a `u16`. A length
of 0 says that there are no more. The server leaves out what has waited for 100 ms
to be sent.

## Changing the protocol

Any change to the message layouts, to the connection flow or to what a
codec's payload may hold requires bumping `PROTOCOL_VERSION`, updating this
document and updating the tests in `cast-proto` and `cast-session`. Any change to the QUIC mapping requires
bumping the number in its ALPN name instead, with the tests of the backend.
Signaling has a number of its own, in its ALPN name too.

# Architecture

## Pipeline

```
Host:    capture -> encode -> transport ~~~ network
Client:  network ~~~ transport -> decode -> render
```

Input and audio travel over the same transport: input from client to host,
audio from host to client.

Today host and client run as separate programs connected over QUIC. The host
captures the screen, or generates a test pattern, and encodes the stream on
an NVIDIA card, in HEVC or H.264, or on Windows on any card whose driver
brings an encoder of H.264. Where a Linux desktop
lends its screen on that card, the picture stays there from the desktop to
the encoder. The client decodes it and shows it in a window: on the graphics
card the window draws with, where that is the card of a Windows machine or an
NVIDIA card of a Linux one and takes the stream, and in software otherwise.
Where either side lacks a codec the other has, the stream is sent
uncompressed. The host lets in clients alone that it was paired with, over a
code that its user reads there and types at the client. One that was paired to
control it moves the pointer of its desktop, clicks, scrolls and
types from its window. On a Linux host it also turns the view of games, and
plugs its gamepads into the host, where games have them rumble. Real backends replace the rest
one layer at a time.

The two find each other at an address, or through `cast-signal`, a small server
that their user runs on the internet: it carries a few words between them that
it cannot read, and they connect directly. Where no direct path opens, the stream
goes through that server if its user wants that, and it cannot read it either.

Another program, `niquincast`, is the window in which a user does all this
without a command line. It starts the host and the client, and has no part in a
stream. A user installs these three together, from an RPM on Fedora or an MSI on Windows
([ADR 0071](adr/0071-installers.md)).

## Workspace layout

```
crates/     Libraries, one responsibility each.
apps/       Thin binaries that assemble libraries. No logic of their own.
xtask/      Workspace automation: quality gates and installers.
packaging/  What the installers are made from, by system, the icon, and what the
            signaling service needs beside it.
docs/       Architecture, conventions, decision records (adr/) and audits (audits/).
```

## Crates

Crates are created when their first real code is written.

| Crate | Responsibility | Status |
|---|---|---|
| `cast-core` | Logging, metrics, paths, program start-up, whom a server takes for one and the same, the troubles that a program tells another by its exit code, what it puts back before it ends, which threads a stream waits for, what is said of how a stream goes, and the form in which a layer says what a machine can do, shared by everything | exists |
| `cast-identity` | Who a machine is and whom it knows: its certificate and fingerprint, the code and the exchange two machines pair with, the lists of paired clients and hosts, what a client may do, and how an identity is proved over TLS | exists |
| `cast-frame` | Raw and encoded frame types and encoded sound, exchanged between layers, what a user does to the picture, and the pointer that comes beside it | exists: packed pixels and planes in system memory; pictures on the graphics card: for a renderer and an encoder, on Windows and on Linux |
| `cast-proto` | Wire messages and versioning ([protocol.md](protocol.md)) | exists: greeting, video, keyframe request, sound, missing frames, clock, decode rate, control, what the user does, the pointer of the host, how gamepads rumble, refusal, pairing |
| `cast-capture` | Screen capture | exists: synthetic, PipeWire (Linux) and DXGI's duplication of a display (Windows), in memory or onto the encoder's graphics card; the pointer beside the picture where the desktop can leave it out |
| `cast-codec` | Video encoding and decoding | exists: raw; NVENC through its own interface, from memory or from the graphics card (Linux); H.264 on any vendor's card through Media Foundation, from either too (Windows); NVDEC through its own interface, to the graphics card or to memory (Linux); through FFmpeg, decoding on the graphics card (Windows) or in software |
| `cast-transport` | Message transport, and what waits for clients | exists: loopback, QUIC with a congestion controller for video, unreliable messages in datagrams rebuilt by parity, prompt ones ahead of them, and a direct path looked for between the public addresses of both sides, with the first connection kept for when it stops working, or without a first one through a pipe that somebody else carries. QUIC over a relay that somebody else is |
| `cast-rendezvous` | How two machines that share no address find each other through a server: its messages, the server, and the sides of a host and a client; and the relay by which the server passes a stream on, by UDP or TCP | exists |
| `cast-input` | Input: moves the pointer of this machine, presses its buttons and keys, turns its wheel, and holds gamepads | exists: synthetic; libei through the desktop's portal, and gamepads through `uinput` (Linux); `SendInput` (Windows) |
| `cast-audio` | Sound: capture, coding, the buffer that evens out the network, and playback | exists: synthetic, null, raw; PipeWire (Linux) and the loopback of WASAPI (Windows), Opus, SDL3 |
| `cast-render` | Presentation of decoded frames and of the host's pointer, and what the user does in the window | exists: null, SDL3 window |
| `cast-session` | Assembles host and client pipelines, serves the clients that come to a host, pairs the two, and has them find each other | exists |
| `cast-tray` | The icon on the desktop by which a user sees that others may come in and who is there, its menu, and the word when somebody comes | exists: `StatusNotifierItem` (Linux), the notification area (Windows) |
| `cast-awake` | Keeps a machine from going to sleep, with its screen or without, for as long as somebody needs it | exists: the desktop's portal (Linux), power requests (Windows) |
| `cast-priority` | Puts the threads that a stream waits for before those of other programs, as far as a user without rights may | exists: RealtimeKit (Linux), the priorities of threads (Windows) |
| `cast-updates` | Whether there is a newer version of the program, asked of GitHub once a day at the most | exists |
| `cast-words` | What more than one program says to its user, in English and Spanish: a sentence for each trouble, what the window of a stream says, and who is connected | exists |
| `cast-local` | The programs of one machine: how one starts another and learns how it ended, the desk where a host that runs is seen and asked for something, what a client says of its stream, and whether one starts when its user logs in | exists |
| `cast-ffi` | C ABI for non-Rust front ends | planned |
| `cast-impair` | A link made worse on purpose: a UDP relay with a chosen rate, queue, delay and loss, that can be cut either way and mended | exists; the transport's tests and `cast-link` use it |

| App | Responsibility | Status |
|---|---|---|
| `cast-host` | Streams this machine's display | streams the screen, or a test pattern |
| `cast-client` | Displays a host's stream | shows it in a window or in full screen |
| `cast-interface` | The window of `niquincast`: the computers that are known, whether others may come in to this one, also when nobody is at it, the settings, and whether there is a newer version, in English and Spanish | exists |
| `cast-link` | Stands between a client and its host as a link with a chosen rate, delay and loss, for trying a stream over a worse network | exists |
| `cast-signal` | The server through which hosts and clients find each other, and which passes their stream on where they find no way of their own. Runs on Linux, with `packaging/signal/` | exists |

## Dependency rules

Every workspace package has a role, and the role decides what it may depend on.

| Role | Packages | May depend on |
|---|---|---|
| Foundation | `cast-core`, `cast-identity`, `cast-frame` | Foundation crates listed before it |
| Layer | Every other crate in `crates/` | Foundation |
| Assembler | `cast-session` | Foundation, layers |
| Test equipment | `cast-impair` | Foundation |
| App | Everything in `apps/` | Foundation, layers, assembler, test equipment |
| Tool | `xtask` | No workspace package |

`cargo xtask arch` enforces this table on every run of the quality gates.
Development dependencies are exempt: the tests of the transport stand on test
equipment, which no shipped library does. Three consequences worth spelling
out:

1. Layers never depend on each other; they meet only through `cast-frame`.
2. `cast-session` receives every stage already built, as a trait object, and
   never names a backend. Apps choose the backends.
3. `cast-core` contains no platform-specific code.

The same gate reads the sources for what dependencies cannot show: a platform
is named (`target_os`, `cfg(unix)`, `std::os::windows`...) only under a
`backend/` directory, `cast-session` names no backend, and only binaries
depend on `anyhow`. It reads the manifests too: only an app turns on a
feature of a layer crate, because those features are its backends, whether
it is turned on in a dependency, through a feature of the crate's own or by
default; and every crate takes the lints of the workspace. And it refuses an
ignored test that is in no group of `cargo xtask hardware`, since nobody
would run it ([ADR 0067](adr/0067-gates-that-hold.md)).

## Execution model

Layer traits are synchronous: a call blocks until its frame or message is
ready. A pipeline runs on the thread that calls `run`, and every stage but
the renderer is `Send`, so the session decides how stages are spread over
threads. Backends that need an async runtime keep it to themselves, as the
QUIC transport does. See [ADR 0002](adr/0002-synchronous-layer-traits.md)
and [ADR 0004](adr/0004-transport-contract.md).

A renderer stays on the thread that made it, because a window does. The
client presents on the thread that calls `run`, which an app with a window
makes its first, and attends to the renderer between frames. A second thread
receives and decodes, and leaves each frame in a slot that holds only the
newest: a renderer that falls behind is handed what is current. A third one
sends what the user does, in order, from a queue of 1,024 in which only
places of the pointer that follow one another are merged, and those of the
sticks of a gamepad; motions of the mouse that do are added up. How the host
has the gamepads rumble goes the other way, from the second thread to the
first, which has the window. See
[ADR 0010](adr/0010-client-threads.md),
[ADR 0047](adr/0047-the-pointer-end-to-end.md),
[ADR 0048](adr/0048-buttons-the-wheel-and-the-keyboard.md) and
[ADR 0054](adr/0054-gamepads.md).

A client that the host refuses ends its connection and then says why in its
window, on the thread that calls `run`, until the user closes it.

A host waits for clients on the thread that calls `serve`, and attends to
each one on a thread of its own, from its greeting to its goodbye. One of
them at a time is streamed to; the others are told why not. The host greets
a client before it opens the screen for it, on one more thread, because a
desktop may ask its user and nothing interrupts that. See
[ADR 0051](adr/0051-a-host-that-says-why-not.md).

Whom the host lets in is read anew for each client, from a file. One it does
not know is refused after the greeting of the host, before anything is opened
for it. While the host shows a code it listens to strangers too, to at most
four at once: one that has the code is paired on the thread it is attended to
on, also while another client is streamed to. The thread that calls `serve`
looks twice a second whether the client that is streamed to may still do what
it could when it came, and ends its stream if not. It also ends the
connection of a client that should have left and has not, because a client
that is slow on purpose holds the thread it is attended to on. See
[ADR 0064](adr/0064-pairing.md).

A host that runs keeps a desk: a directory that the user of its machine alone
can look into. One more thread attends to it, ten times a second. It writes
there where the host listens, whom it streams to and the code that is good,
and does what is asked of it there: show a code, take it back, or stop. When
the desktop has to agree first, a thread of its own asks it, so that a host
can still be told to stop. The interface looks at the desk four times a
second, and starts hosts and clients as programs of their own: a driver that
crashes takes only those along, and a host goes on when the interface is
closed. They say by their exit code what went wrong. How a stream goes, by which
way and how fast, a host says at its desk, and a client in lines of JSON on its
output, which the interface reads
([ADR 0080](adr/0080-less-to-do-by-hand.md)). Pairing alone is done in
the interface, on a thread. See [ADR 0069](adr/0069-an-interface.md).

From when it listens until it ends, a host shows an icon on the desktop, which
says who is connected, opens the interface and stops the host. A thread of the
host looks ten times a second what is to be seen, and says so to the backend:
a runtime with a connection to the session bus on Linux, and on Windows a thread
with a window that is never seen. Who comes is announced by a notification. Of
the interface there is one window: a second one calls it to the front and ends.
See [ADR 0073](adr/0073-an-interface-in-use.md).

One more thread of the host looks as often whether somebody is connected, and
has the system keep the machine and its screen from going to sleep until they
leave. If its user wants that, the machine is kept while nobody is connected
too. What is held is let go of when the host ends, however it does.

The threads that a frame waits for say so when they begin: the one that streams,
the one of a QUIC endpoint, which sends and acknowledges, and those of a capturer
and an encoder that have one. `cast-core` passes that on to whatever the program
chose, and the host has the system put them before those of other programs, so
that a game or a browser that takes every processor does not hold a frame up. On
Linux RealtimeKit does it, asked on one more thread, and a thread that runs for
100 ms without a pause is an ordinary one again. A system that refuses leaves
them as they were, with a line in the log. See
[ADR 0089](adr/0089-a-host-under-load.md).

A host can also be started by the system when its user logs in: by a unit of
systemd that comes with the RPM, or by the user's own list on Windows. Both run
`niquincast --allow-access`, which reads the settings and shows no window. On
Linux `cast-host` takes its place in the same process, so that systemd watches
the host. See [ADR 0075](adr/0075-access-when-nobody-is-there.md).

The interface asks GitHub once a day, on a thread, which release is the
latest, unless its user has turned that off. All that it takes from the answer
is a version. See [ADR 0074](adr/0074-releases-and-newer-versions.md).

A host that is found through a server has a runtime of its own for the
connection to it, which is made again whenever it is lost. Each client that the
server announces is met on a thread, four at once, which opens the path to it
and leaves it with the listener: from there on it is a client like any other.
One that the host does not know, and that came by the name it has while it shows a
code, is paired with on a thread of its own and never gets to the listener
([ADR 0085](adr/0085-paired-from-another-network.md)).
Neither the thread that calls `serve` nor a stream has to do with the server, unless
it passes the stream on. Then each side has a thread more for as long as the
connection lasts, which carries datagrams between QUIC and the server through two
queues that lose what they have no room for.
The server itself has a task for each connection, and one lock around who is
there and who asks for whom, under which nothing waits. Its relay has a thread of its
own at the UDP port, and a lock of its own around who belongs with whom, so that
strangers who keep the tasks busy do not hold a stream up. See
[ADR 0070](adr/0070-found-through-a-server.md) and
[ADR 0072](adr/0072-a-relay-of-the-users-own.md).

A client that knows a server too tries the address on one thread, and a second
later the server on another. The first connection is used, and the other is
dropped before a word is said on it
([ADR 0073](adr/0073-an-interface-in-use.md)).

A host streams on the thread of its client. A second one listens to the
client all the time, so that what it says is taken as it arrives, however
long the other waits for a frame or takes to encode one. It leaves what it
heard in a queue of 64, which the thread that streams empties between two
frames. What the user of the client does it does itself, at once, and it
lets go of what they hold down when the client leaves, is lost, falls
silent or has to leave. See [ADR 0045](adr/0045-a-host-that-listens-all-the-time.md) and
[ADR 0048](adr/0048-buttons-the-wheel-and-the-keyboard.md).

The thread that streams asks the source after each wait which part of the
desktop it shows, and leaves the answer for the one that listens, so that the
pointer goes by a display that has changed its size as it is by then. On a
Windows host one more thread repeats the key that the client holds down, as a
keyboard does there, and goes on letting go of what Windows would not let go
of at first. It outlasts the client if it has to. See
[ADR 0061](adr/0061-a-windows-host-under-control.md).

Each gamepad a client plugs into a Linux host has a thread there that answers
the games that have it rumble, and nothing else: they wait for it in the
kernel. It leaves how strongly the gamepad rumbles for the thread that
streams, which tells the client between two frames. See
[ADR 0054](adr/0054-gamepads.md).

The thread of a client that receives takes every frame that has arrived before it decodes the next.
A frame that arrives before one it depends on waits for it instead of
costing a keyframe; a keyframe waits for nothing. Once the transport
would have repaired the frame awaited twice, by the round trip frames see
then, the client asks its host for a frame independent of it all the
same, and the frame waits on for whichever comes first. When the
frame it is about to decode has waited more than 100 ms for the decoder,
and a newer one waits behind it, it catches up: it goes on from the newest
keyframe that waits, or leaves every frame out and asks its host for a
frame independent of them. If its decoder is why, because it takes longer
over a frame than there is between frames, the client also tells its host
how many frames a second it decodes, and is sent no more. It measures its
decoder all along, and asks for more again once it has room for them. See
[ADR 0025](adr/0025-a-bound-on-how-late-a-client-falls.md),
[ADR 0026](adr/0026-frames-wait-their-turn.md),
[ADR 0033](adr/0033-recovery-from-a-lost-frame.md),
[ADR 0035](adr/0035-a-client-says-what-it-decodes.md),
[ADR 0036](adr/0036-nvenc-by-its-own-interface.md) and
[ADR 0038](adr/0038-a-wait-by-the-round-trip-frames-see.md).

The window waits for the display to refresh before it shows a frame, so
that a picture is never torn, unless the user of the client asks for each
frame at once. Where the system says when the display refreshes, as
Windows and the compositors of Wayland do, the renderer names the latest
moment a frame can be handed over for the next refresh; the
thread that presents waits until then and takes the newest frame, and
frames that arrive meanwhile replace one another in the slot. How long before
the refresh that is it learns from the frames before, by when the system
says it showed them, and it leaves a refresh out when frames wait behind one
another. Elsewhere it
hands over each frame as soon as it is ready, waits with the window for up
to a refresh, and frames that arrive then replace one another. What that
costs a frame is in the `present` stage of the report. Where the system says
when it showed a frame, the wait after it is in two more: `screen` until the
display refreshed next, and `desktop` for the whole refreshes after that one,
in which the desktop put the picture together. See
[ADR 0022](adr/0022-presentation-paced-to-the-display.md),
[ADR 0032](adr/0032-the-display-in-the-measured-latency.md),
[ADR 0034](adr/0034-the-newest-frame-just-before-each-refresh.md) and
[ADR 0077](adr/0077-on-time-everywhere.md).

When the connection is lost, the threads that receive and answer end with it.
The first one keeps the window and says so there. It has the program connect
again, each time on a thread of its own that may be left behind, attends to the
window meanwhile, and starts the other two anew once there is a connection. The
decoders, emptied, the player and the counts of the stream go on. See
[ADR 0076](adr/0076-streams-that-go-on.md).

The report drawn over the picture is drawn with each frame, and the title of
the window changes with one. The window is painted again without a frame when
the system lost what it showed, and when the report has changed and no frame
came for it. Where the system says when the display refreshes, that is once the
moment named for a frame has passed without one: sooner, the desktop would begin
to put its picture together before the next frame is there, and show that frame a
refresh late. Elsewhere it is after 100 ms. A title waits as long, and then for
that moment too. Such a picture is not counted as a frame. See
[ADR 0049](adr/0049-the-window-over-the-whole-display.md) and
[ADR 0083](adr/0083-nothing-just-before-a-frame.md).

The pointer of the host comes beside the picture where its desktop can leave
it out. The capturer wakes the thread that streams with what became of it,
and that thread tells the client at once, without a frame. The thread of the
client that receives leaves it in a slot of the newest, from which the one
that presents hands it to the renderer. While the client moves the pointer,
the system of the client draws it, with the shape it has on the host, where
the hand is. The host does not tell the client those places: it knows them
from what its listening thread was asked for in the last second. A pointer
that something else moves, or that a client only watches, is drawn over the
picture, with the next frame or without one, as the report is, but after 20 ms
where nobody knows when the display refreshes. See
[ADR 0053](adr/0053-a-pointer-that-follows-the-hand.md).

A pointer that is not to be seen, and that the client moves to a place
without it being seen within 100 ms, is held by a program, as games do. The
thread that streams finds that out from the same places, and tells the
client. The window then holds the mouse, and what the user does with it goes
to the host as motion, until the host says where the pointer is to be seen
again. See [ADR 0059](adr/0059-a-pointer-that-a-program-holds.md).

On Windows both threads use the graphics card the window draws with: the
second one decodes on it, and the first copies each picture from there
into the window. The device is protected for it, so that the calls of the
two take turns. Where the first one waits for a refresh, it waits without
the device. See
[ADR 0017](adr/0017-decoding-on-the-graphics-card.md) and
[ADR 0034](adr/0034-the-newest-frame-just-before-each-refresh.md).

On Linux they share it the same way where it is NVIDIA's and SDL draws with
OpenGL, as it does unless told otherwise. The window makes a context of CUDA
on the card it draws with, NVDEC decodes in it on the second thread, and the
first copies each picture into the textures of the window. What both ask of
the context the card does in the order it was asked. A picture that cannot be
copied so goes through memory, and the stream goes on. Where the window
shares no card, NVDEC decodes in a context of its own and its pictures come
in memory; without NVIDIA's driver FFmpeg decodes on the processor. It also
goes on, from the keyframe that failed, with a stream that NVDEC gives up on.
See [ADR 0060](adr/0060-a-linux-client-on-the-card.md) and
[ADR 0066](adr/0066-what-a-machine-can-do.md).

On Linux the host's capturer and its encoder share a card the same way,
unless the host is started with `--through-memory`: the app hands the
capturer the context of CUDA its hardware encodes with, which the encoder's
backend makes when the host starts, and the capturer copies each picture the
desktop lends on the card into memory of that context, on the thread of
PipeWire. A host that streams to a client with an encoder that takes nothing
on the card tells its source to keep to memory before the first frame. See
[ADR 0031](adr/0031-a-screen-that-stays-on-the-card.md),
[ADR 0036](adr/0036-nvenc-by-its-own-interface.md) and
[ADR 0056](adr/0056-on-the-card-without-being-asked.md).

On Windows the thread that streams asks Windows for a picture and copies it
there and then: on the card of the encoder, whose video processor turns it
into NV12, or through memory. While it waits for a picture, Direct3D keeps
the device from every other thread, so an encoder must have finished a frame
when it hands it over. While that thread is busy, as with encoding, a second
one of the capturer takes the pictures that come and keeps the newest. It
never waits for one, so that the encoder has the device. A display
that Windows keeps to itself, as while the desktop is locked, is asked for
again every 100 ms, and is a screen that stands still meanwhile. The same
wait ends when the pointer moves or looks different, which is told without a
frame. For up to 16 ms after a frame the display is not looked at, nor is its
pointer. See
[ADR 0057](adr/0057-the-screen-of-windows.md),
[ADR 0062](adr/0062-the-pointer-of-windows.md) and
[ADR 0084](adr/0084-a-picture-taken-while-one-is-encoded.md).

On Windows an encoder of Media Foundation works on its own and says when it
takes a picture and when it has a frame. A thread of the backend listens to
it and passes that on; the thread that encodes gives a picture when one is
wanted, waits for its frame, and gives up on the encoder after two seconds.
While its stream runs, the timer of Windows ticks every millisecond, because
drivers wait by sleeping.
See [ADR 0058](adr/0058-an-encoder-for-any-card-on-windows.md) and
[ADR 0068](adr/0068-an-encoder-served-on-time-on-windows.md).

Sound has threads of its own in its layer, on both sides. PipeWire calls
back on one of the capturer, which cuts what is played into frames of 10 ms
that wait for the caller, 200 ms of them at most. On Windows that thread waits
for WASAPI to say that there is sound, plays silence so that there always is
some, and opens the default output anew when it goes away or another takes its
place. On the client the player
takes samples on the thread that feeds the sound card, straight from the
buffer that the packets are put into: it decodes there, and waits for
nothing but the moment another thread takes to put a packet in. A third
thread of the host waits for sound, encodes it and sends it, by a way of its
own that no frame stands in. The thread of the client that receives puts it
in the buffer. Sound that fails ends alone, and is said once: the pictures
go on. See [ADR 0050](adr/0050-a-crate-for-sound.md),
[ADR 0055](adr/0055-sound-in-the-stream.md) and
[ADR 0063](adr/0063-the-sound-of-windows.md).

No call waits for a peer to speak without a time limit, none waits for a
peer that has stopped taking or acknowledging data, and none waits without
one for a frame: a screen that stands still gives none. A pipeline runs with a
stop signal, which it looks at between two such calls; the programs raise it
when they are interrupted, and the pipeline then closes its connection in an
orderly way. See [ADR 0007](adr/0007-bounded-waits-and-stopping.md).

Every client proves an identity, as its host does, and the listener tells
the program which, by a fingerprint. The session tells clients apart by it:
one that connects again while it is streamed to, as after a crash, takes
over from its own older connection, and from nobody else's. What a client
may do is what it was paired to do, or what the command line says of its
fingerprint: the program hands the pipeline of a
client that may control the machine what acts on its desktop, and the
pipeline of any other turns such input away. The part of the desktop that is
shown comes from the capture source. See
[ADR 0044](adr/0044-a-client-proves-who-it-is.md),
[ADR 0047](adr/0047-the-pointer-end-to-end.md) and
[ADR 0064](adr/0064-pairing.md).

The host treats its client as a stranger. Before every frame it serves what
the client has said: the end of the connection ends the stream, a request
for a keyframe or for what the clock reads, and a report of the frames it
lacks, are served, how many frames the client decodes is taken at once and
then no more often than every second, and anything else ends the session. Its connection accepts only what a client may send,
and its listener spends nothing on a client before the client has proved its
address and has a place to wait. See
[ADR 0008](adr/0008-clients-the-host-does-not-trust.md).

Video travels in QUIC datagrams. Each frame carries parity, as much as the
losses the connection has lately seen call for, their share and how many
come in a row, so that one that lost some of its datagrams is rebuilt at
once; one that lost more is asked for by
the client's transport and sent again. What parity and repairs take of the
connection is not counted in what it carries. Every datagram is of the
size QUIC requires every path to carry, 1,200 bytes, so that what is sent
again always fits. See
[ADR 0030](adr/0030-video-on-datagrams.md),
[ADR 0037](adr/0037-a-connection-that-keeps-to-its-path.md) and
[ADR 0040](adr/0040-parity-for-losses-in-bursts.md).

Sound travels in prompt messages, a datagram each, which leave ahead of what
waits and are never sent again. Each brings the piece before it once more, so
that one that is lost costs no sound: the buffer of the client learns to wait
the 10 ms that the next one takes. What sound takes of a connection is no
reason to hold frames back. Pictures and sound are stamped by one clock. The
picture never waits for the sound; the sound waits for a picture that is so
late that it would be noticed. See
[ADR 0055](adr/0055-sound-in-the-stream.md).

The address a client is given may lead to its host by a long way. The stream
begins there at once. If it takes 10 ms there and back or more, and neither of
the two has that turned off, they tell each other over that first connection
where the internet sees them, open a path between those addresses with the
connectivity checks of ICE, and go on over it if it is the faster one. See
[ADR 0043](adr/0043-a-direct-path.md) and
[ADR 0080](adr/0080-less-to-do-by-hand.md).

The first connection stays open beside the path. Both sides say twenty times
a second over each that it works; when the first goes on saying so and
nothing comes by the path any more, the path is dead, and what is said goes
on by the first connection. A quarter of a second of that is enough,
plus what the first connection takes longer. Reliable messages have numbers,
so that each arrives once whichever way it went. The host is told that it was
interrupted and sends a keyframe without being asked. The client then looks
for a direct path again, less and less often, and both take it as soon as
there is one. Nothing above the transport knows of any of it but the host's
keyframe. See
[ADR 0065](adr/0065-a-direct-path-that-may-fail.md).

The host works in real time. The transport says what the connection is
found to carry, and an encoder that keeps to a bitrate is asked for four
fifths of it, up to what the user of the host allows, and told how many
frames a second it is really given: on a slower link the frames get
smaller instead of fewer. The bitrate comes down at once and goes up one
step at a time. NVENC changes its rate in the stream that runs, without a
keyframe, and has the bits of four frames to run ahead by, the room it
needs to keep to a rate. Before encoding a frame the host still asks the
transport whether the connection is congested. If it is, the frame is held
back until there is room, and left out when a newer one comes first. A
frame is held back the same way until the client is due one, when the
client has said how many frames a second it decodes; the encoder is then
told that many, so that each frame gets more of the bitrate. See
[ADR 0006](adr/0006-real-time-flow.md),
[ADR 0016](adr/0016-second-audit.md),
[ADR 0027](adr/0027-rate-control.md),
[ADR 0035](adr/0035-a-client-says-what-it-decodes.md) and
[ADR 0039](adr/0039-an-encoder-that-keeps-to-its-rate.md).

Once the screen stops changing, the host sends its last picture again every
50 ms: while the encoder can make it finer, and once more after that, for a
decoder that is a frame late to show it. Then it sends nothing until the
screen changes. See
[ADR 0021](adr/0021-a-still-picture-and-the-floor-on-quality.md).

Both pipelines measure their stream. A capture source has an epoch that the
timestamps of its frames count from, which makes it the clock of the stream;
a frame says what that clock read when it was captured and when it was sent.
A client asks its host what the clock reads, and a transport says when each
message arrived, so that neither side's being busy is taken for the way
between them. A frame's way ends when its renderer says that a refresh of
the display began to show it, or, where the system does not say, when the
renderer has taken it. Once a second each side reports how long a frame
spent in each stage: as metrics, as one line of the log, and on the client
as the caption of its renderer. A host also says how many pictures its screen
had, and what became of those it did not send: more than it asks for, replaced
by a newer one before it was free, or left out for the connection or for the
client. See [ADR 0015](adr/0015-measured-latency.md),
[ADR 0032](adr/0032-the-display-in-the-measured-latency.md) and
[ADR 0078](adr/0078-a-picture-in-heavy-motion.md).

## Known limits

These gaps are deliberate and are closed by the step that first needs them.

- **Security:** whoever reaches a host learns that it is one, its version and
  its codecs, and no more. While it shows a code, they can spoil the pairing,
  with three wrong guesses or four connections held for twenty seconds at a
  time. From the address of a client, or from sixteen others, they can keep
  that client out before its handshake. A client that was paired can hold the
  only place for as long as it likes. The host listens on the loopback address by default. The
  code is on the command line of `cast-client`, where other users of its machine
  may read it before it is used; the interface does not put it there. On the
  side of the host it is in a file that its user alone can read, while it is
  good. The exchange is by a crate that nobody has
  audited independently, in a version before its release.
  The private key of a machine and the lists of what it is paired with are
  readable by its owner alone on Linux; on
  Windows they have the protection of the directory they are kept in. See
  [ADR 0005](adr/0005-host-identity.md),
  [ADR 0012](adr/0012-first-audit.md),
  [ADR 0044](adr/0044-a-client-proves-who-it-is.md) and
  [ADR 0064](adr/0064-pairing.md).
- **Pairing:** a client knows a host by the address it was paired at, letter
  for letter. To pair the two anew is to pair them at that address.
- **Interface:** a Windows machine without a driver for OpenGL cannot open its
  window. It was not heard with a screen reader yet. The details in the check
  of what a computer can do are in English. Names in scripts that Noto Sans has
  no letters for are shown as boxes. What is set for the host counts from its
  next start, for which there is a button. Of two hosts on one machine the
  interface shows the first. See [ADR 0069](adr/0069-an-interface.md).
- **Icon:** a desktop without a place for icons, as GNOME without an
  extension, shows a notification alone, and one without a session bus nothing.
  On Wayland a window that is open already is marked in the task bar and does
  not come to the front. Of the firewall of Windows, the interface knows the
  rules of this program alone. Neither was seen by a person yet. See
  [ADR 0073](adr/0073-an-interface-in-use.md).
- **Nobody at the machine:** a host can start when its user logs in, and not
  before. On Windows nobody comes in while the screen is locked. A Linux desktop
  that asks for the screen again waits until somebody answers there. A machine
  that sleeps is not woken. On Windows a host that crashed is not started again.
  None of it was seen on a machine that somebody uses yet. See
  [ADR 0075](adr/0075-access-when-nobody-is-there.md).
- **Updates:** a newer version is told of, and its user installs it. The
  installers are not signed, and what the checksums beside them say is as
  good as the account they are published by. See
  [ADR 0074](adr/0074-releases-and-newer-versions.md).
- **Control:** of a Linux desktop whose portal hands out a socket for libei,
  or of Windows 10, version 1703, or later, and with the pointer over the
  display that is shown. Nothing of it was tried on Windows yet. Windows takes
  nothing from a client for a program with more rights than the host, a
  question for an administrator or the lock screen, and does not always say
  so. There a game that holds the pointer is not found out, and gets places. The pointer
  follows the hand at once, and what it does is seen as late as the picture;
  on a desktop that only draws it into the picture, it is as late too. KDE
  says that it looks different only when it moves or the picture changes.
  A game that holds the pointer does not turn for the first 100 ms and a
  round trip of a move, and not at all on a desktop that only draws the
  pointer into the picture. A program that hides it without holding it lets
  it go to another display, where the client does not see it.
  A client on a Wayland desktop that is scaled by a fraction shows it a
  little soft. The keys the client's system
  keeps for itself reach the host in full screen alone, Ctrl+Alt+Delete
  never does, and neither do keys that are not on the HID page of keyboards,
  as play and pause. A key held through a gap in the connection of 1.5
  seconds comes up. See
  [ADR 0046](adr/0046-moving-the-pointer-on-linux.md),
  [ADR 0047](adr/0047-the-pointer-end-to-end.md),
  [ADR 0048](adr/0048-buttons-the-wheel-and-the-keyboard.md),
  [ADR 0053](adr/0053-a-pointer-that-follows-the-hand.md),
  [ADR 0059](adr/0059-a-pointer-that-a-program-holds.md) and
  [ADR 0061](adr/0061-a-windows-host-under-control.md).
- **Gamepads:** four at the most, on a Linux host whose user may write to
  `/dev/uinput`; games see each as one of the Xbox 360, without paddles,
  touchpads, motion or motors in the triggers. A game on a screen that stands
  still has one rumble up to 50 ms late. A client on the machine of its host
  finds the gamepads the host makes and plugs them in again, up to those
  four. See [ADR 0054](adr/0054-gamepads.md).
- **Host:** streams to one client at a time, because two sessions of NVENC in
  one process crash its driver now and then. Another client is told that the
  host is busy and has to try again by itself, also for the five seconds it
  takes to notice that the one before vanished. Of several windows of one
  machine the last one opened has the stream, and the others stop. Peers whose QUIC mappings differ are told
  so by TLS, not in words for their users. See
  [ADR 0051](adr/0051-a-host-that-says-why-not.md) and
  [ADR 0076](adr/0076-streams-that-go-on.md).
- **Lost connections:** it takes a client five seconds of silence to know that
  its connection is lost, and what it is sent from then on is a new stream, with
  a keyframe. It gives up after five minutes, in which streams that lasted less
  than one count too. See
  [ADR 0076](adr/0076-streams-that-go-on.md).
- **Direct paths:** the picture stands still while a path that died is
  noticed. A path that carries nothing for longer than a quarter of a
  second is taken for dead even if it would have come back. The first
  connection is not made again while the path goes on: when that dies too, or
  both share what broke, as the network at home, the client has to connect
  again. A path that loses nearly
  everything but not all of it is kept. Where a network that has to learn of
  a session before it takes it the short way is in front of both sides, no
  path opens. Until the first connection has shown
  what it carries, the frames that go by it are small or few. See
  [ADR 0065](adr/0065-a-direct-path-that-may-fail.md).
- **Found through a server:** unless the server passes streams on, a connection
  that began so has no other way: the client has to connect again when its path
  dies, and where no path opens there is no stream. Two machines behind one
  router may not find each other so. A network that lets its users out through
  a web proxy alone keeps them from the server. Who knows the fingerprint of a
  host can keep its clients from being heard for as long as they go on, if they
  have about 32 addresses: one customer has that many in IPv6, where a network
  of 64 bits counts as one. With eight it lasts some 15 seconds. Behind a web
  server that passes connections on, all share what one address may have, so it
  has a port or an address of its own. It was not tried over the internet yet.
  See [ADR 0070](adr/0070-found-through-a-server.md).
- **Passed on by the server:** a stream that goes by TCP, because UDP does not get
  out, stands still for each packet that is lost, and one of 5 Mbit/s with one in a
  hundred lost had half of its frames. One that began by UDP does not go over to
  TCP. The server cannot tell its user what TCP sends again, so the traffic that it
  counts is a little less than there is. See
  [ADR 0072](adr/0072-a-relay-of-the-users-own.md).
- **Flow:** the host asks its encoder for what the connection carries, in
  steps, which were made seldom while every change cost a keyframe; NVENC
  no longer needs one, and the steps and waits were not measured anew. On a
  link of 2.5 Mbit/s and 260 ms the stream then keeps closer to what the
  link carries, and its frames wait some 30 ms longer
  ([ADR 0036](adr/0036-nvenc-by-its-own-interface.md)). It still
  skips frames where the encoder cannot make them as small as it is asked,
  as for a 1080p picture that moves everywhere over 2.5 Mbit/s, and below a
  floor of 1/128 of a bit a pixel, which was set without looking. On a link
  the stream fills, the host tries a higher rate now and then, up to every
  16 seconds; such a step that is too much costs about a second of fewer
  frames. The transport's congestion controller goes by delay and takes
  a few lost packets for the path, not for a full queue; its limits were
  set on one path. On a queue it comes down at once to what came through
  it, and whether the connection is congested goes by the round trip of
  the newest packet acknowledged, until less is in flight than the path
  holds without a queue, so a link that narrows under a stream
  costs it frames for a round trip or two, not seconds. On a short path a
  packet is acknowledged long after the shortest round trip, and the window
  and what may be in flight allow for it, so one large frame does not hold
  back those after it. What came through a queue halves the rate at the most
  for each 25 ms it took, and a sender that uses little of its rate is not
  slowed down by a late packet, so a screen that stands still keeps what its
  path was found to carry ([ADR 0086](adr/0086-a-rate-that-holds.md),
  [ADR 0037](adr/0037-a-connection-that-keeps-to-its-path.md),
  [ADR 0041](adr/0041-a-start-judged-by-what-came-through.md),
  [ADR 0052](adr/0052-a-queue-that-has-drained.md)). A frame that loses a packet waits a round trip for its
  retransmission, and the frames after it wait with it: the picture stands
  still meanwhile. Error correction is a step of M3. A frame that does not
  come before the frame asked for in its place costs a frame that NVENC
  makes from an older one, as long as it still refers to one before it:
  the last 16 frames it made, which the waits of a stream of 60 frames a
  second outlast on a round trip longer than about 45 ms. In H.264 it is 12
  at 1440p and 5 at 4K, as many as level 5.2 has room for
  ([ADR 0066](adr/0066-what-a-machine-can-do.md)). Beyond, and for
  a frame that fails to decode, it costs a keyframe, with its burst on the
  link; see
  [ADR 0006](adr/0006-real-time-flow.md),
  [ADR 0019](adr/0019-congestion-control-for-video.md),
  [ADR 0026](adr/0026-frames-wait-their-turn.md),
  [ADR 0027](adr/0027-rate-control.md),
  [ADR 0033](adr/0033-recovery-from-a-lost-frame.md),
  [ADR 0036](adr/0036-nvenc-by-its-own-interface.md),
  [ADR 0037](adr/0037-a-connection-that-keeps-to-its-path.md) and
  [ADR 0038](adr/0038-a-wait-by-the-round-trip-frames-see.md).
- **Losses:** parity is sized for the share of losses and the length of
  their runs that the connection saw over the last second or two, and
  leaves one frame in a hundred short of what it lost. Such a frame is
  asked for again: it waits a round trip and a little more, and the frames
  after it wait with it. A frame held up on its way is asked for too, and
  what of it was in flight is sent twice
  ([ADR 0042](adr/0042-a-message-that-is-still-arriving.md)). A frame of
  fewer datagrams than a run has gets the parity of losses that fall
  apart, and waits when a run hits it: at 5 in a row, those of 720p at
  4 Mbit/s that take four, and most over a link
  of a few megabits a second. The length is an average: where short and
  long runs mix, the longest are not covered. Losses that begin on a clean
  path meet frames without parity. Parity is at most as much as the frame,
  and takes its share of the rate from the encoder: at 2% of losses, about
  a fifth of what a 720p stream sends, and about a third of a 1080p stream
  at 8 Mbit/s where they come five in a row. Over a link that the stream
  fills, parity for runs gains nothing. See
  [ADR 0026](adr/0026-frames-wait-their-turn.md),
  [ADR 0030](adr/0030-video-on-datagrams.md) and
  [ADR 0040](adr/0040-parity-for-losses-in-bursts.md).
- **Slow decoders:** a client asks for nine tenths of what its decoder
  decodes, and falls behind first: a decoder is judged only once it is
  more than 100 ms late. A software decoder takes longer over the larger
  frames a lower rate brings, so the stream may settle below what the
  decoder would take of smaller ones. A client times its decoder by the
  clock, so a machine that pauses inside a decode makes it ask for fewer
  frames than it could take, until it has timed enough frames since. The host takes what a client says once a second at the
  most. See
  [ADR 0025](adr/0025-a-bound-on-how-late-a-client-falls.md) and
  [ADR 0035](adr/0035-a-client-says-what-it-decodes.md).
- **Sockets:** each one asks for buffers that hold a keyframe of up to
  768 KiB that arrives at once. Linux before 6.18 grants 208 KiB of the
  1.5 MiB asked unless its limit is raised, and Windows counts what a
  socket drops only for the whole machine: the count of drops is logged on
  Linux alone, when a socket closes, and is not in the report of every
  second. See
  [ADR 0028](adr/0028-socket-buffers-for-a-keyframe.md).
- **Slow peers:** a peer is given up on when it stops taking or
  acknowledging data, not when it does so slowly. One that takes a little
  every few seconds holds a `send` or a `close` for as long as it keeps that
  up. A host that serves ends that for a client that has to leave, and when it
  stops itself; a client that the host may stream to keeps its place, and a
  client that is told to stop waits behind such a host. See
  [ADR 0008](adr/0008-clients-the-host-does-not-trust.md) and
  [ADR 0012](adr/0012-first-audit.md).
- **Protocol:** all a client that is streamed to can say after its greeting is that it needs a
  keyframe, which frames it lacks, how many frames a second it decodes and,
  if it may, what its user does, with their gamepads too, and ask what the
  clock of its host reads.
- **Latency:** what is measured runs from the moment the desktop hands a
  picture to the host, or on Windows from the moment it drew it, until a refresh of the client's display begins to
  show it, where the system says when that was: on Windows, by the
  statistics of the swap chain, and on Wayland, by `wp_presentation`.
  Elsewhere, as on X11, it ends when the renderer has
  taken the frame, and the wait for the refresh that shows it is outside
  it. What a display's panel adds is outside it
  everywhere. A frame the system does not date is not measured. The
  clocks are related as if the way to the host were as long as the way
  back; where it is not, the time on the way is off by half the
  difference. See
  [ADR 0032](adr/0032-the-display-in-the-measured-latency.md) and
  [ADR 0077](adr/0077-on-time-everywhere.md).
- **Codec:** on Linux hardware encodes on NVIDIA cards alone, through NVENC's
  own interface, which has no device on Windows yet. There Media Foundation
  encodes, in H.264 alone, and one card has run it, Intel's Iris Xe: what
  other drivers make of what they are asked for is not known. On a machine
  whose processors are busy, one frame in twenty takes 13 to 33 ms there
  ([ADR 0068](adr/0068-an-encoder-served-on-time-on-windows.md)). A lost frame costs it a keyframe unless
  the host is started with `--long-term-references`, which the decoder of
  Fedora may not take. It takes no picture of odd size
  ([ADR 0058](adr/0058-an-encoder-for-any-card-on-windows.md)). For NVENC, a
  frame captured in memory is copied twice on its way to the card, one captured
  on the card not at all. A frame a client lacks is left out of what later
  frames refer to while NVENC still refers to one before it; long-term
  references would reach further, and OpenH264 does not decode NVENC's
  of H.264. Two sessions of NVENC in one process, opened and closed side by
  side, now and then crash a thread of driver 620.85.02; a host has one at
  a time ([ADR 0033](adr/0033-recovery-from-a-lost-frame.md),
  [ADR 0036](adr/0036-nvenc-by-its-own-interface.md)). The client copies an encoded frame once, out of the
  packets it arrived in, and a picture decoded on the processor once more,
  out of FFmpeg's memory
  ([ADR 0020](adr/0020-a-frame-where-it-arrived.md)). Decoding is on the
  graphics card on Windows, and on Linux on NVIDIA cards, where the card
  takes the stream; elsewhere it is in software, on one thread: 6 ms a
  frame at 1080p. What a client without such a card decodes depends on the
  FFmpeg of its system. Fedora's has no HEVC, and its H.264 is a frame late.
  Where a card gives up on a stream the processor goes on with it, if it
  decodes the codec, and otherwise the client connects again without it, which
  the user sees. A screen wider or higher than NVENC encodes, 4,096 in H.264,
  is made smaller by the processor, and with it all that is written there. The
  encoder of Windows has a limit too, which nobody asked it for: a larger screen
  ends the stream there ([ADR 0066](adr/0066-what-a-machine-can-do.md),
  [ADR 0076](adr/0076-streams-that-go-on.md)). The floor on
  quality was set by the brightness of a desktop and of pictures in motion made
  for the purpose, not by eye on a real screen, and that of Media Foundation
  was not measured. The colours of a stream are at half the width and height of
  its picture, which blurs coloured letters. The most a stream takes is
  20 Mbit/s unless the host is told otherwise, whatever the size of its screen
  ([ADR 0078](adr/0078-a-picture-in-heavy-motion.md)). See
  [ADR 0013](adr/0013-hardware-encoding.md),
  [ADR 0014](adr/0014-decoding-and-keyframes-on-request.md) and
  [ADR 0021](adr/0021-a-still-picture-and-the-floor-on-quality.md).
- **Frame:** a picture on the graphics card is, on Windows, a texture of
  Direct3D 11 that a decoder or a capturer made, and on Linux memory of
  CUDA that a capturer or a decoder filled: NVIDIA's alone, so that no other
  vendor's encoder, decoder or window could take it as it is. The encoder on
  Windows takes a texture only if it is exactly as large as its picture. See
  [ADR 0031](adr/0031-a-screen-that-stays-on-the-card.md),
  [ADR 0057](adr/0057-the-screen-of-windows.md),
  [ADR 0058](adr/0058-an-encoder-for-any-card-on-windows.md) and
  [ADR 0060](adr/0060-a-linux-client-on-the-card.md).
- **Window:** in a window beside others, a frame waits a refresh in the
  desktop's composition on Windows, unless the system gives the window a layer
  of the display; whether full screen skips it there has not been looked at
  yet, and the log says it. The host captures without regard to when the
  client's display refreshes, which costs half a refresh on average. After a
  reset of the graphics card the window is black until the next frame, and may
  lack its report and its notices, and video is decoded by the processor from
  then on; none was seen yet
  ([ADR 0076](adr/0076-streams-that-go-on.md)). On Wayland a window as large as its display
  may open behind the bars of the desktop. See [ADR 0049](adr/0049-the-window-over-the-whole-display.md). Where
  the system does not say when the display refreshes, as on X11, a frame
  that waits for the display is shown at the first refresh after the one
  that shows the frame before: a stream as fast as its display may keep
  each frame a refresh behind another. Where it says, how long before a
  refresh a frame is handed over is learned, which costs a few late frames
  now and then; it was measured with KWin without a display alone. See
  [ADR 0022](adr/0022-presentation-paced-to-the-display.md) and
  [ADR 0077](adr/0077-on-time-everywhere.md).
- **Capture on Windows:** one display, the main one or the one that the user of
  the host chose, and nobody is asked. A client that controls the host can go
  to the next, without being told which there are
  ([ADR 0079](adr/0079-the-display-that-is-shown.md)).
  Capture and encoding take turns, so a frame that takes longer to encode than
  a refresh lasts costs pictures; the report counts them
  ([ADR 0078](adr/0078-a-picture-in-heavy-motion.md)).
  Nothing of it was tried on a real desktop yet. When the graphics card is lost,
  as when its driver starts anew, the client connects again and the host opens
  both on a new device; on Linux a context of CUDA that is lost ends the stream,
  and those after it until the host is started again
  ([ADR 0076](adr/0076-streams-that-go-on.md)). While the desktop is locked
  or asks for an administrator, the client goes on seeing the last picture,
  and a host started or connected to then has no screen to show. A display
  on another card than the encoder's comes through memory. A pointer that
  the card does not draw over the desktop is part of the picture, and as late
  as it. One that inverts what is under it, as the beam over a text, is
  shown black with a white edge. A computer without a mouse shows none. The
  colours of a display in HDR were not looked at. See
  [ADR 0057](adr/0057-the-screen-of-windows.md) and
  [ADR 0062](adr/0062-the-pointer-of-windows.md).
- **Capture on Linux:** one screen, picked by the user of the host at their
  desktop, which no client can change. The desktop has to draw in BGRX or
  BGRA. With an NVIDIA card and its driver, every frame is copied once on the card, out of the DMA-BUF the
  desktop lends; elsewhere, or when the desktop lends none, once out of
  the memory PipeWire lends. A desktop that offers explicit
  synchronization is not asked for it: what the card reads is what its
  implicit synchronization gives. On KDE with an NVIDIA card nothing is
  drawn late; other desktops were not looked at. If the remembered answer is
  lost, the desktop asks its user again when a client connects, and that
  client waits for the answer, and says so in its window. See
  [ADR 0011](adr/0011-screen-capture-on-linux.md),
  [ADR 0031](adr/0031-a-screen-that-stays-on-the-card.md) and
  [ADR 0056](adr/0056-on-the-card-without-being-asked.md).
- **Sound:** a host whose client is there keeps its output awake, on Linux at
  periods of 5.3 ms. Nothing was tried on a sound card or on Windows: what
  playing adds there is known from the source of SDL3, and is not in what the
  client reports. The capture there has not met an output yet. It needs Windows
  10 1703 or later, hears nothing of a program that takes the output for itself,
  and on some machines nothing of an output that is muted. An output that the
  user chooses instead of another is heard after up to a quarter of a second.
  Losses in bursts are heard: a packet brings only the piece before it. Sound
  takes 300 kbit/s whatever the link carries, and is sent to a client that does
  not play it. Host and client on one machine hear each other, over and over.
  Sound that failed comes back by itself where a Windows host lost its output;
  that of a Linux host, with the next client. A stream starts unevenly, so its
  sound comes up to 60 ms later than it has to for its first 10 to 20 seconds. A
  picture that is held up for long, as by losses in bursts at a round trip of
  260 ms, comes some 110 ms after its sound. On a link of 1 Mbit/s sound costs
  the picture nearly half its frames and 170 ms: such a link is better off with
  `--no-sound`. Sound is held for a period of the player beyond what the network
  calls for, 10 ms on most Windows machines, and three packets in ten seconds
  may come too late for it. Opus is not told how many packets are lost. See
  [ADR 0050](adr/0050-a-crate-for-sound.md),
  [ADR 0055](adr/0055-sound-in-the-stream.md) and
  [ADR 0063](adr/0063-the-sound-of-windows.md).
- **Stopping:** a stop takes effect between two frames, or within 50 ms
  when there are none. A stop while the desktop asks its user for the screen
  leaves the thread that waits for the answer behind, to end with the
  process.

## Layer crate shape

Every layer crate with more than one implementation has the same shape: its
traits and error type at the root, its implementations under `backend/`
(`cast-proto` has a single wire format and no backends):

```
crates/cast-render/src/
  lib.rs            Trait and error type.
  backend/
    mod.rs          Module list, gated by feature and by platform.
    null.rs         Always built; hardware-free, used by tests and CI.
    sdl3/           #[cfg(feature = "sdl3")]
      mod.rs        The window.
      d3d11.rs      #[cfg(target_os = "windows")]: pictures on the card.
      cuda/         #[cfg(target_os = "linux")]: the same, NVIDIA's.
      no_gpu.rs     Elsewhere: no picture on the card to show.
      ...           A file for each thing the window does.
```

- Each layer has one hardware-free backend, so the whole pipeline is testable
  without a GPU, a display or a network. It is always built.
- A backend that binds a native library is a Cargo feature of its crate,
  turned on by the app that uses it. Where the library comes from is set for
  each platform in the crate's manifest. See
  [ADR 0009](adr/0009-native-backends.md).
- `#[cfg(target_os)]` keeps a backend to the platforms it exists on.
- `cast-frame`, a foundation crate, has a `backend/` too: what a picture on
  the graphics card is on each system, which the stages that make and take
  such pictures there share: on Windows the decoder and the renderer, and
  the capturer (`d3d11.rs`), on Linux the capturer and the encoder, and the
  decoder and the renderer (`cuda.rs`).
- A layer whose backends differ by platform offers one function that opens
  the one this system has, as `cast_capture::backend::screen` does, so that
  an app chooses a backend without naming a platform.
- Beside it, each layer with backends of the system has a function that tries
  them and returns an `Ability` of `cast-core`: which backend works here, and
  why another does not, as `cast_capture::backend::screen_ability` does. It
  asks the user nothing. `cast-host check` and `cast-client check` log them,
  and a program with windows can show them. `cast-host displays` hands over
  the displays there are in the same way. See
  [ADR 0066](adr/0066-what-a-machine-can-do.md).

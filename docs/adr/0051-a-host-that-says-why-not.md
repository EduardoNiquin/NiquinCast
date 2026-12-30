# 0051. A host that says why not

- Status: accepted; refined by 0055 (a factory opens the sound too), 0064
  (more reasons for a refusal, one of them in the middle of a stream, four
  strangers at the door at the most, and an end to the time a client takes to
  leave), 0069 (a client that another program started leaves the explaining to
  it), 0073 (it says so in the language of the user) and 0076 (a client whose
  connection is lost says so and connects again, and an older window does not
  take the stream from a newer one)
- Date: 2026-12-28
- Refines: 0002 (the threads of a host), 0004 (what waits for clients is a
  contract), 0005 (where the fingerprint lives), 0007 (what a stop may leave
  behind), 0008 (a busy host, and what is logged of a client), 0011 (a
  client while the user is asked for the screen), 0012 (a greeting that is
  refused), 0044 (the session hears of identities) and 0049 (what a window
  draws over the picture)

## Context

A host served its clients one after another, on one thread. A second client
waited behind the first, heard nothing, and gave up after five seconds. A
client of another version, or one the host had no screen for, saw a lost
connection: the host dropped it, and what was still on its way went with it.
The host opened its screen before it had heard a word, so whoever connected
made the desktop share it. And a client that crashed was kept out by its own
old connection until five seconds of silence gave that one away.

The loop that did this was in the program, where nothing tested it.

## Decision

**One client at a time.** Two sessions of NVENC side by side crash the
driver now and then ([ADR 0036](0036-nvenc-by-its-own-interface.md)). So
there is one place, and the stages of a stream, which hold the encoder, are
dropped before the place is free again.

**Who gets the place**

- The first client that has greeted. Any other is told at once that the host
  is busy, before it has said a word.
- **A client takes over from itself.** One that connects again while it is
  streamed to crashed, or its network changed. Its older stream ends within
  a tenth of a second, without a goodbye that would wait for a peer that is
  not there, and the newer connection has the place. It is known by the
  fingerprint it proved, so no client pushes out another. The older
  connection is told, in case somebody is still there to read it.
- That holds for a second window on the same machine too: a machine has one
  identity ([ADR 0044](0044-a-client-proves-who-it-is.md)).

**What a client is told**

- `Refused` (protocol 12) carries one of three reasons: busy, no screen,
  replaced. Nothing else travels: what went wrong is in the log of the host.
- **That the versions differ, or that there is no codec in common, the
  greeting says.** It names both, each side works it out for itself, and no
  client reads further than a greeting of another version, neither those that
  are out there nor this one. A reason for it in `Refused` would be written
  and never read. What was missing is that the greeting arrives.
- **The first seven bytes of a greeting never change**, nor that it is the
  first message on the reliable stream: they are what a client of any other
  version can read. `docs/protocol.md` says so, and a test of `cast-proto`
  holds them.
- **The client hangs up, not the host.** A host that has said why keeps the
  connection until its client has ended it, for five seconds at the most. An
  orderly close was not chosen: it waits without a limit for a peer that
  acknowledges a little now and then
  ([ADR 0008](0008-clients-the-host-does-not-trust.md)). A client that broke
  the protocol is dropped, as before.
- The words the user reads are the client's, with what to do about it.

**Where its user reads it**

- **In the window, which stays until it is closed.** A client started
  without a terminal had a window that flashed and was gone. The pipeline
  ends the connection first, so the host does not wait for a reader, gives
  the pointer and the keys back, and shows why in the middle of the window
  (`Renderer::notice`), with the chord that closes it: nothing else says so
  in one that covers the display. This is for what the user can act upon: a
  refusal, another version, no codec in common.
- Not opening the window before the host has accepted the client was not
  chosen. The greeting names the codecs of the client, those depend on the
  graphics card the window draws with, and so the window comes first.
- A renderer nobody looks at says so, and the client ends at once.
- **A client whose picture does not come within a second of the greeting**
  says that somebody may have to allow it on the host. The first picture
  takes the notice away.

**The host greets, and then opens its screen**

- Nothing is opened for a stranger that does not greet as it has to.
- **The greeting is what a client is told meanwhile.** It has it at once, and
  after it no client counts the time, so the user of the host can take
  theirs to answer the desktop. A message for it was not chosen: a client
  that was greeted and not refused knows that the picture is coming, and
  says so in its log, and in its window if it takes long.
- The clock a client is told of counts from its arrival, not from the
  screen's epoch: it asks what the clock reads right after the greeting,
  and a clock that did not run yet would put the first half second of the
  stream off by half the wait.
- **The screen is opened on a thread that can be left behind.** Nothing
  interrupts a desktop that asks its user. A stop no longer waits for the
  answer; the thread ends with the process.

**Each client has a thread**, from its greeting to its goodbye, so that one
that says nothing keeps nobody waiting. Nine at the most: the one that is
streamed to and eight at the door. More wait with the listener, which has
four places and refuses the rest before their handshake.

**Where it lives**

- `cast_session::serve` is the loop. It takes a `Listener`, a contract of
  `cast-transport` that QUIC and the loopback transport implement, and a
  `StageFactory`, with which the program opens a capturer, encoders and an
  injector for a client.
- `Fingerprint` moves out of the QUIC backend to the root of
  `cast-transport`, because the contract names clients by it. The session
  compares and prints it, and knows nothing else of it. The certificate and
  the key stay in the backend until M5.

**What is logged** of a client that is not streamed to is logged at `debug`,
whatever it did, that it connected included. A busy host lets go of a client
in no time, so one that comes back over and over could otherwise fill the
log faster than before.

## Consequences

- A refused client ends with an error that says why, within a round trip or
  two.
- Eight strangers that say nothing hold the door for five seconds, and as
  often as they like. Until pairing, whoever reaches a host can keep others
  out, as they could by being streamed to.
- Two windows of one machine take the place from each other. Neither comes
  back by itself, so they do not do it for ever.
- A client on another machine that comes in the first tenth of a second after
  the one before has left, or in the five seconds after it vanished, is told
  that the host is busy. It has to try again.
- A client that leaves while the desktop asks for the screen keeps the place
  until the user has answered, and is only then found to be gone. If it
  comes again meanwhile it waits for that answer, and the desktop may ask a
  second time.
- A panic on the thread of a client takes the host down, as one in a stream
  did.
- A host older than protocol 12 still drops a client of another version. Its
  greeting mostly arrives first.
- Peers whose QUIC mappings differ do not get as far as a greeting: TLS
  refuses the connection, in its own words.

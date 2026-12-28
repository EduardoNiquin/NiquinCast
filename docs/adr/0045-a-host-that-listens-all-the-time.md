# 0045. A host that listens all the time

- Status: accepted; refined by 0047 (the listening thread moves the pointer),
  0048 (and does all else the user of the client does) and 0053 (the
  listening thread says where the client has asked for the pointer)
- Date: 2026-12-24
- Refines: 0002 (how the stages of a host are spread over threads) and
  0008 (when a host takes what its client says)

## Context

A host ran on one thread. Before every frame it took one message of its
client off the connection, and between two looks it waited for a frame, for
up to 50 ms while the screen stood still, encoded it and handed it to the
connection. [ADR 0008](0008-clients-the-host-does-not-trust.md) had weighed
a thread that listens all the time and left it for when clients send input.

That is next. A mouse reports its place 125 times a second or more. One
message a frame falls behind it at 60 frames a second, and one every 50 ms
further still: 40 messages that a client sent at once to the host of a still
screen took 2 seconds to be served.

## Decision

- **A second thread listens** (`cast-listen`), from the greeting until the
  stream has ended. It takes each message off the connection as it arrives
  and leaves what it says for the thread that streams.
- **The thread that streams serves**, as before, between two frames: now all
  that waits, and not one message. Everything a client can say today
  concerns the frames or the clock of the stream, which belong to that
  thread, and nothing is shared between the two but the queue.
- **64 messages may wait.** A client that says more is not listened to until
  some were served, and QUIC's flow control then holds it back. What a
  client can make a host hold stays bounded.
- **What the client said before the stream begins is taken before the first
  frame**, on the thread that streams. A client that says in one breath with
  its greeting how many frames it decodes is heard from the first frame on;
  a thread that had just been started might come too late for it.
- **The last word ends the listening**: that the client left, that the
  connection was lost, or what it may not say. It waits in the queue behind
  what was said before it.

Not chosen:

- **Serving everything that waits without a second thread.** It takes a
  message as late as the wait for a frame or the encoding of one ends. A
  pointer would move in steps of up to 50 ms on a still screen, which is
  where it is moved most.
- **Waking the thread that streams for each message.** The capturer would
  need a way to be interrupted, and nothing a client asks of the stream is
  worth it.

## Consequences

- The 40 messages are served in 0.1 seconds.
- What is to be done with a message at once, as moving the pointer, can be
  done on the thread that listens, and waits for no frame.
- A stream takes up to 50 ms longer to end, the time the thread that listens
  takes to look at its signal.
- The answer to a ping still waits for the thread that streams. It says
  when the ping arrived and when the answer left, so what a client works
  out from it does not change ([ADR 0015](0015-measured-latency.md)).

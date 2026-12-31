# 0089. A host under load

- Status: proposed. Nothing of it is in the program: the code waits on a branch
  until it is measured what it gains
- Date: 2026-12-31
- Refines: 0086 (what it left out: the threads that encode and send), 0068 (no
  priority is raised on Windows)

## Context

A game or a browser takes the processors of the host, and a frame passes through
several threads there: PipeWire wakes the one that captures, that one the one that
encodes and hands the frame over, which wakes the one that sends. Each may wait
until an ordinary thread has had its turn.

The log of a real stream at 1440p has such minutes. Medians of the lines of a
second each, in milliseconds, before
[ADR 0086](0086-a-rate-that-holds.md):

| | Capture | Encode | Slowest encode of a second |
|---|---|---|---|
| A browser on ten of sixteen threads, 50 s | 9.0 | 9.3 | 20.4 |

The frames left out then were the congestion window's. The delay is not. A later
stream of the same host, of 60 pictures a second, took 0.7 ms to capture, 2.3 to
encode and 2.5 for the slowest of a second. What else ran then the log does not
say. It fits threads that were late, and does not show it, nor what a priority would
win back.

In those 50 seconds the screen itself gave 34 pictures in the median. Whether the
desktop drew no more, or found no buffer free because the thread that captures was
late, the log does not say either. If it is the first, no priority of the host's
brings a frame back, and only the delay gets less.

## Decision, if it is worth it

**A thread says that it is urgent, and the program decides what comes of it.**
`cast_core::urgent` passes the one on to the other. So each layer marks its own
threads with one line, none depends on another, and a program that decides nothing,
as the client, changes nothing. A parameter for it would have gone through every
constructor from the program to the threads.

**Urgent are** the thread that streams, which encodes; the one of a QUIC endpoint,
`cast-quic`, the only one it has, which sends every packet and takes every
acknowledgement; the one that follows the screen through PipeWire; and on Windows
the one that takes pictures ahead and the one that hears the encoder. Each waits
most of the time.

**On Linux RealtimeKit makes them real-time threads**, of the least priority there
is. It is on the system bus of every desktop with PipeWire, asks nobody, and is
what PipeWire and KWin use. KWin has the same priority, and sound a higher one.

**A thread that runs for 100 ms without a pause is an ordinary one again.**
RealtimeKit lends nothing without a limit of at most 200 ms. Linux sends a signal
at a first limit and ends the process at a second. The host sets 100 and 150 ms and
takes the signal: the thread gives its priority back, the stream goes on, and the
log says so. Linux moves the first limit when it sends the signal, so it is set
again there.

The limits are set when the host starts. PipeWire sets both to 200 ms once it is
used, with which a thread is ended and not told, and it cannot raise what is lower.
It goes on when that fails.

**On Windows they get the priority that the thread of the sound has**
([ADR 0063](0063-the-sound-of-windows.md)), `THREAD_PRIORITY_TIME_CRITICAL`.
[ADR 0068](0068-an-encoder-served-on-time-on-windows.md) found no gain in
priorities on a machine that was at least 60% busy, so with processors to spare.
There are none to spare beside a game that takes all.

**A system that refuses changes nothing**, and the log has one line.

Not chosen:

- *A lower nice value*, which RealtimeKit lends too, down to -15, and which needs
  no limit. It counts among the threads of one control group, and a desktop gives
  each program a group of its own. Not measured.
- *The portal's `Realtime`*. It passes the question on to RealtimeKit, for programs
  in a sandbox. This one is in none.
- *MMCSS*, which would put a thread higher on Windows. It gained nothing in
  ADR 0068 either, and is one more service that may be missing.
- *The priority of the process on the card.* On Windows it takes rights that a user
  has not got.

## Consequences

- A thread of the host may take a processor from a game at once. What the threads
  do for a frame is short, except where no hardware encodes.
- `cast-quic` also greets strangers. A flood of them makes it run without a pause,
  and then it is an ordinary thread again until the host is started anew.
- The threads of the graphics card's driver stay as they are, and so do those that
  carry a stream passed on by a server, the sound, and what the client says.
- Whatever else the process does with real-time threads has 150 ms and not 200.

## What is to be measured

Nothing here was. Runs were made once, and the stream of the machine's user began in
the middle of them, so their numbers are left out. That includes how RealtimeKit
itself takes the question: the tests play it.

With nobody at the machine or streaming from it, on 16 threads of which the client
has two for itself. Each program in a control group of its own, as a desktop has it,
and host and client with a temporary `HOME` and `XDG_RUNTIME_DIR` and an empty
`DBUS_SESSION_BUS_ADDRESS`:

```
S="systemd-run --user --scope -q --slice=app.slice"
$S taskset -c 0-6,8-14 cast-host --listen 127.0.0.1:47911 --test-pattern \
    --width 2560 --height 1440 --no-sound --no-direct --pair watch
$S taskset -c 7,15 cast-client 127.0.0.1:47911 --no-direct --no-window --pair <code>
$S taskset -c 0-6,8-14 <load>
```

1. The loads: none; 14 busy threads; 28; 28 that work for 1 to 5 ms and then wait for
   less than one, as a game's; 14 that copy memory; and the fourth beside a kernel of
   CUDA that never ends.
2. For each, by turns: the host without this, with it, and without it but its threads
   `cast-attend` and `cast-quic` at a nice value of -11:

   ```
   busctl --system call org.freedesktop.RealtimeKit1 /org/freedesktop/RealtimeKit1 \
       org.freedesktop.RealtimeKit1 MakeThreadHighPriorityWithPID tti <pid> <tid> -- -11
   ```
3. 20 seconds each, after four of the load. From the log of the host `fps`, `missed`,
   `capture_ms`, `encode_ms` and `host.latency.max`; from that of the client `fps`,
   `lost` and `client.latency.max`. For each thread, how long it waited each time it
   was woken: the second number of `/proc/<pid>/task/<tid>/schedstat` over the third.
4. The first run and the last have no load, and have to agree. If not, something else
   took processors, and the runs between them say nothing.
5. `cargo xtask hardware priority`, on the branch: a thread that never pauses becomes
   an ordinary one, and the process goes on.
6. A host that captures a real screen: `Max realtime timeout` in `/proc/<pid>/limits`
   is still 100000 and 150000 once a client is there.

If a nice value does as well, it is the better one: it needs no limits. If neither
brings frames back or takes some milliseconds from the slowest of each second, the
branch is dropped, and this record says so.

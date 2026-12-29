# 0067. Gates that hold

- Status: accepted
- Date: 2026-12-29

## Context

`cargo xtask ci` is what decides whether a change is done, and it could be
stopped by the change it was to judge. A test that hung blocked the run for
as long as nobody looked, and on Windows nothing was there to wrap the
command in. A test that allocated without end took the whole machine down,
twice. Over fifty tests need a graphics card, a node of PipeWire or a
desktop; they are ignored, no gate runs them, and each was run from a command
in a comment, if its author remembered it.

## Decision

**A gate has a time limit, and what it started ends with it**

- Each gate may take from 2 minutes (`fmt`, `arch`) to 20 (`lint`, `test`).
  The limits leave room for a first build on a slow machine: they are there
  to end a gate that hangs, not to judge one that is slow. A gate that is
  stopped has failed, the ones after it run, and its line says why.
- A test program names a test that has run for a minute, so the line names
  the test that hung. If the gate is stopped earlier than that, it names the
  test program.
- A test that hangs is a grandchild of `cargo test`, and stopping Cargo would
  leave it running. On Linux `xtask` has whatever loses its parent handed to
  itself, looks for everything below it, and kills that until nothing is
  left. Its programs stay in its process group, so that an interrupt, or
  `timeout`, reaches them as before; a group of their own would have cost
  that. On Windows each gate is a job object, which also ends with `xtask`.
  A program started before Cargo is in the job, in its first instants, would
  be missed.
- The same is done after a gate that ended by itself: a program that outlived
  it would keep files and ports from the next.

**The test gate has 8 GiB of memory on Linux**

- It runs in a scope of systemd with that limit and without swap, which is
  what people wrapped the command in by hand. The kernel counts what all of
  its programs take together.
- Where there is no systemd of the user's, as in a container or in CI, each
  program is limited by `prlimit` instead. That is weaker: many small ones
  could still fill the machine.
- Neither is believed for having been asked: before the gate runs, a program
  is run the same way that finds out whether it is within the limit. The line
  of the gate says which limit it had, or that it had none.
- **What a stop by this limit looks like.** The kernel kills the largest
  program of the scope, and the gate fails and says that a program was
  killed. A desktop such as KDE's announces each such kill: that the system
  is low on memory, and that applications should be closed. It is the gate
  that ran out of its 8 GiB, and not the machine. There is nothing to close;
  there is a test, or a build, to look at. For the same reason no test goes
  past the limit to see it work: they read it from inside the scope.
- On Windows nothing limits memory, and the line says so.

**The tests that need hardware are in groups, and none is forgotten**

- `cargo xtask hardware` runs the ignored tests by what they need: an NVIDIA
  card, a session with PipeWire, a node of it, and so on. Without a name it
  runs the groups that leave the person at the machine alone, and skips those
  whose needs are not met, each with the reason.
- A group that looks at the desktop, clicks on it, needs the speakers to play
  or to be silent, plugs in a gamepad or writes into the source tree runs
  only when it is named.
- The groups are a table in `xtask`, by the names of the tests. `cargo xtask
  arch` reads the sources and refuses an ignored test that is in no group or
  in two, so that a new one gets a place when it is written.
- They run as the programs ship, with `--release`: in a debug build those of
  NVENC run out of time. A group of which no test exists on the system has
  not passed: it is skipped, or has failed if it was named.

**Two checks more, and one of them for nothing**

- `bare` runs Clippy on the layers that have features, without them. The apps
  turn them on and the other gates take them all, so nobody built a layer
  without its backends. It leaves the apps out, which would turn the features
  on again, and the crates without features, which `lint` has checked.
- Cargo 1.100, the pinned one, knows which dependencies the compiler never
  looked into, on stable. The workspace denies them
  (`cargo.unused_dependencies`), and the gate `lint` fails on one. It judges
  what is built for the system at hand, optional dependencies too; it does
  not see one that only tests would use.

## Consequences

- A hang costs at most the limit of its gate, and says where it was. Nobody
  has to wrap the command any more.
- The gates take no longer: on sixteen threads, 84 s before and after when
  nothing changed, and 96 s and 92 s after a change to the crate at the
  bottom. `bare` is 0.1 s to 0.3 s of that.
- `cargo xtask ci` prints one line more, and the lines say more.
- Ruled out: `cargo-machete`, which reads the sources as text and has to be
  told of its false alarms, and `cargo-udeps`, which needs a nightly
  compiler. Both would have to be installed; Cargo is there.
- Ruled out: a limit on silence instead of on time. Building FFmpeg's
  bindings or SDL is silent for minutes, and a test that hangs is announced
  only once.
- Ruled out: the group of a test in the reason it is ignored for. It would
  have kept the two together, at the price of reasons that a program reads.

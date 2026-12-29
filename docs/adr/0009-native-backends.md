# 0009. Native backends: a feature each, and where their libraries come from

- Status: accepted; refined by 0011 (a backend of one platform, opened
  without naming it), 0013 (FFmpeg), 0014 (FFmpeg on Windows), 0031
  (the libraries of a card's driver, loaded when a program runs), 0036
  (bindings of a driver's library, written by hand and held to its
  header), 0046 (a backend that links no library), 0050 (Opus), 0058
  (a library of Windows' own, loaded when a program runs), 0060 (NVDEC's,
  the same way as NVENC's) and 0066 (each layer says which of its backends
  work)
- Date: 2026-12-16
- Refines: 0001 (technology stack), 0002 (injected backends)

## Context

Every backend so far was plain Rust, so the quality gates needed nothing but
a toolchain. The client window is the first backend that links a native
library, SDL3. Capture with PipeWire, the codecs of FFmpeg and Direct3D
follow.

Three things had to be decided before the first of them:

- who decides that a backend is compiled,
- what the quality gates build, and
- where the library comes from on each system.

The gates build with `--all-features`. That was free while no feature
existed.

## Decision

**A native backend is a feature of its layer crate**

- The feature is named after what the backend binds (`sdl3`), and its
  dependencies are optional. Backends that need no hardware have no feature
  and are always built.
- The app that uses a backend turns its feature on, in its own manifest. No
  other crate does: `cast-session` names no backend, in its code or in its
  dependencies. `cargo xtask arch` rejects any crate but an app that turns
  on a feature of a layer crate.
- A backend that exists on one platform only is still kept to it with
  `#[cfg(target_os)]`, inside `backend/`. A feature says that the backend is
  wanted; the condition says where it can exist.

**The gates build every backend**

- The gates keep `--all-features`. Every backend is compiled, linted and
  documented on Linux and Windows in every run, and its tests run.
- The machine that runs the gates therefore needs the libraries. CI installs
  them, and a developer does so once.
- The tests of a native backend need no hardware, like all others. SDL3
  draws into a window that exists in memory only, and the tests read back
  what it shows.

**Where a library comes from is not a feature**

- With `--all-features` every feature is on at once, so two features that
  choose differently how a library is obtained could not both be honoured.
  A feature says that a backend is built, never how.
- How is decided for each platform, in the manifest of the layer crate:
  - **Linux:** the library the system provides, found with `pkg-config`.
    How a program meets the desktop (Wayland, X11, the portal) is the
    distribution's work, and its SDL3 carries that work.
  - **Windows:** built from source and made part of the program. Windows
    has no shared place for such a library, and a program that needed a DLL
    beside it could not be copied as one file.

**Bindings**

- The window uses the `sdl3` crate, a safe wrapper, so the backend holds one
  line of `unsafe`: freeing a texture before its renderer, which the wrapper
  offers no safe way to do.

Not chosen:

- **Gates that build no native backend.** They would need nothing
  installed, and a backend that the gates do not build breaks unnoticed
  until somebody builds it by hand.
- **No features, every backend always built.** Every crate that depends on
  the layer would need the library, including the session's tests, and a
  host would need the libraries of the client.
- **SDL3 from source everywhere.** One way for all systems, but on Linux it
  needs the development packages of every windowing system it should speak
  to, and gives a program that ignores the SDL3 of the system it runs on.

## Consequences

- `cargo xtask ci` needs the development package of SDL3 on Linux, and
  CMake with the MSVC tools on Windows. The first build on Windows compiles
  SDL3, which takes minutes; it is cached afterwards.
- Building one app needs only the libraries of its own backends:
  `cargo build -p cast-host` does not need SDL3. Building the whole
  workspace needs all of them.
- A Linux build needs SDL3 installed where it runs, as desktop
  distributions have. A Windows build is one file.
- Each later native library gets the same three answers: a feature in its
  layer crate, a place in CI, and a source per platform in the manifest.

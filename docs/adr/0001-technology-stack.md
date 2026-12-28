# 0001. Technology stack

- Status: accepted; refined by 0004 (video on streams, not datagrams), 0009
  (native backends), 0011 (screen capture on Linux), 0013 (hardware
  encoding), 0046 (input on Linux hosts through libei, not `uinput`) and
  0050 (sound played through SDL3, not a WASAPI backend)
- Date: 2026-12-15

## Context

NiquinCast aims for lower latency than existing remote-desktop tools and must
run as host and client on both Linux (Wayland first) and Windows. The first
development host is Fedora KDE Plasma on Wayland with an NVIDIA RTX 3060 Ti;
the first client is a Windows PC. Modularity and the ability to add platforms,
codecs and transports later matter more than reaching a first demo quickly.

## Decision

- **Language:** Rust, in a single Cargo workspace.
- **Shape:** one crate per pipeline layer, each exposing a trait with
  per-platform backends and a hardware-free synthetic backend.
- **Capture:** xdg-desktop-portal ScreenCast with PipeWire on Linux; Windows
  Graphics Capture on Windows.
- **Codec:** hardware encoding through FFmpeg. NVENC first, HEVC preferred and
  H.264 as fallback. AV1 stays negotiable in the protocol; the RTX 30 series
  cannot encode it.
- **Transport:** QUIC, with streams for control and input and datagrams for
  video, behind a transport trait.
- **Input:** `uinput` on Linux hosts, `SendInput` on Windows hosts.
- **Audio:** Opus; PipeWire on Linux, WASAPI on Windows.
- **Client:** SDL3 for window and input; D3D11VA decoding and D3D11 rendering
  on Windows.

## Consequences

- Adding a platform or codec means adding a backend, not changing the pipeline.
- A custom protocol has to be designed and maintained, and there is no browser
  client until a WebRTC or WebTransport transport is added.
- FFmpeg, PipeWire and D3D11 bindings need `unsafe`, confined to backend
  modules.
- VAAPI and NvFBC are ruled out for the first host: NVIDIA's driver does not
  encode through VAAPI, and NvFBC works only on X11.
- Vulkan Video is kept as a possible vendor-neutral encoder backend.

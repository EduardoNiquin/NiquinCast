# 0005. Host identity by pinned fingerprint

- Status: accepted; refined by 0012 (the real screen may be streamed before
  pairing; input may not), 0043 (a second connection to the same host, over a
  direct path, proves the same identity), 0044 (a client proves an identity in
  the same way), 0051 (the fingerprint leaves the QUIC backend, the
  certificate and the key do not), 0064 (a client learns the fingerprint of
  its host by pairing, and the identity leaves the QUIC backend) and 0070 (a
  server that machines find each other through is known in the same way)
- Date: 2026-12-15

## Context

QUIC requires TLS, and TLS requires the client to decide whether the server is
who it should be. NiquinCast hosts are personal machines: they have no domain
names and no certificate authority vouches for them. Accepting any certificate
would encrypt the stream while letting anyone on the path impersonate the host.

## Decision

- A host creates a self-signed certificate and private key on first run and
  keeps them in its data directory, the key readable by its owner only.
- The host is identified by the SHA-256 fingerprint of that certificate, which
  it prints when it starts.
- A client must be given the fingerprint and refuses any host that proves a
  different identity. There is no option to skip the check.
- The usual certificate checks (issuer, name, validity period) do not apply;
  the proof that the host holds the private key is still verified.
- TLS 1.3 only, with the `ring` cryptography provider, which builds on Linux
  and Windows with nothing but a C compiler.

## Consequences

- A client that connects knows it reached the intended host, and nobody on the
  path can read or alter the stream.
- **The host does not authenticate clients yet**: anyone who can reach its
  port can watch the stream. This is acceptable only while the stream is a
  test pattern. Client authentication, with a pairing flow that also removes
  the manual copying of fingerprints, must land before real capture or input.
  Until then the host listens on the loopback address unless told otherwise.
- An identity that is deleted or damaged is not recreated silently when only
  part of it remains; every client would have to be given the new fingerprint.
- `ring` offers no post-quantum key exchange, for which rustls now marks it as
  deprecated. Switching provider is a local change in the backend, to revisit
  when the alternative builds as easily on both platforms.

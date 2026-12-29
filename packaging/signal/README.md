# The signaling service

`cast-signal` is the server through which a NiquinCast host and its clients
find each other when they share no network. It runs on a small Linux machine
that both can reach, such as a virtual one that is rented. It is trusted with
nothing: it carries a few words that it cannot read, and the stream never
passes through it ([ADR 0070](../../docs/adr/0070-found-through-a-server.md)).

It needs about 20 MB of memory, no domain name, no certificate and no database.

## The port

TCP 443, open to the internet: in the firewall of the machine, and in that of
whoever rents it out. No UDP. Networks that let little out let out 443, so
another port works for some clients and not for others.

If a web server has that port already, there are two ways:

- another port, with `--listen 0.0.0.0:8443`;
- the web server passes on, *without opening them*, the connections that say
  `niquincast-signal/1` in ALPN. nginx does that with `ssl_preread` in a
  `stream` block, by `$ssl_preread_alpn_protocols`. To `cast-signal` they then
  all come from the web server's address, and share the limits of one: 16
  connections at once.

## Installing it

Build it on the server, or on a machine whose C library is not newer. It needs
the Rust toolchain and a C compiler, and none of the libraries of the other
programs:

```bash
cargo build --release --locked -p cast-signal
```

As root on the server, in the root of the repository:

```bash
install -m 755 target/release/cast-signal /usr/local/bin/
install -m 644 packaging/signal/cast-signal.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now cast-signal
journalctl -u cast-signal
```

The journal has a line like this, which is what both machines need:

```text
start `cast-host` and `cast-client` with: --signal <name or address of this machine>:443/3f9c…
```

## Using it

Pair the two machines first, over an address that both can use, as on one
network or in a VPN. Then, with the name or the address of the server:

```bash
cast-host --signal signal.example:443/3f9c…
cast-client --signal signal.example:443/3f9c… 192.0.2.7:47800
```

The address after it is the one that the host was paired at. It is only its
name here, and nobody connects to it; `cast-client --paired` lists them.

## Options

In `/etc/cast-signal.conf`, which is not there at first, and then
`systemctl restart cast-signal`:

```bash
OPTIONS="--listen 0.0.0.0:443 --host 1b22…"
```

- `--host`, once for each host, lets those alone be found, by the fingerprint
  that `cast-host` prints when it starts. It keeps others from using the server.
- `--listen` is the address and the port.

## What it keeps

`/var/lib/cast-signal` has its identity and its log. **Keep a copy of the
identity**, `.local/share/niquincast/identity/`: without it the server is
another one, and both machines have to be given its new line.

The log has no address and no fingerprint of anybody. Every ten minutes in
which something happened it has four counts: hosts that are there, clients that
asked, those that a host answered, and connections it let go of. Many of the
last are normal on the internet.

To update it, put the new program in the place of the old one and restart it.
Hosts connect again by themselves, and streams do not notice.

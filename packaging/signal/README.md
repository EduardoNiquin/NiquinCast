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

**If the machine has a web site on that port already**, give this another one.
Before the service is started, write into `/etc/cast-signal.conf`:

```bash
OPTIONS="--listen 0.0.0.0:8443"
```

and open TCP 8443 in the firewalls in the place of 443. The web server stays as
it is. If one of your machines is in a network that does not let it out to that
port, the way around it is a second public address for the server: the web
server listens on the first one alone, and this on the second, with
`--listen 192.0.2.10:443`.

Do not have the web server pass these connections on, as nginx can with
`ssl_preread`. To `cast-signal` they would all come from one address, that of
the web server, and what one address may have is all that keeps strangers from
taking the rest: whoever opens 16 connections and proves a made-up identity on
each would shut out your machines and everybody else.

## In a container

With podman or Docker, in the root of the repository. It listens on TCP 8443,
which needs no right:

```bash
podman build -t localhost/cast-signal -f packaging/signal/Containerfile .
podman run -d --name cast-signal --network host --restart unless-stopped \
  --read-only --cap-drop all --security-opt no-new-privileges \
  --memory 256m --pids-limit 64 -v cast-signal:/data localhost/cast-signal
podman logs cast-signal
```

or `podman compose -f packaging/signal/compose.yaml up -d`, or the same with
`docker`. The log has the line that both machines need, as below.

- **Options** go at the end of `podman run`, or into `command` of
  `compose.yaml`, and replace what is there:
  `--listen 0.0.0.0:8443 --host 1b22…`.
- **`--network host` stays.** Through a network of containers all connections
  may seem to come from one address, with what is said above of a web server.
- **The volume `cast-signal` is the identity of the server.** To move the
  server with its line to another machine, stop it and take both along:

  ```bash
  podman volume export cast-signal -o identity.tar
  podman save localhost/cast-signal -o cast-signal.tar
  ```

  and there, before `podman run`:

  ```bash
  podman load -i cast-signal.tar
  podman volume create cast-signal
  podman volume import cast-signal identity.tar
  ```

  `identity.tar` is a secret: whoever has it can pass for the server. Only the
  name or the address in the line changes.
- **After a restart of the machine**, podman without root starts it again only
  with `systemctl --user enable podman-restart` and `loginctl enable-linger`.

## Installing it without one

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

The address after it is the one that the host was paired at;
`cast-client --paired` lists them. The client tries it first and the server a
second later, so the same command works on the network of the host and away from
it. In the window of `niquincast` the server has a field in *Settings*, on both
machines.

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

#!/bin/sh
# Installs the RPM that is given, looks at what is there, and removes it. For a
# machine that can be thrown away, as the container of CI is: it needs root,
# and a NiquinCast that is installed would be replaced and removed.
set -eux

dnf install --assumeyes "$1"
rpm --verify niquincast
cast-host check
cast-client check
niquincast --version
# Installed, and left to the user to turn on.
test -f /usr/lib/systemd/user/app-niquincast.service
test -z "$(find /etc/systemd/user -name 'app-niquincast*')"
dnf remove --assumeyes niquincast
test ! -e /usr/bin/niquincast

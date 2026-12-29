# The RPM for Fedora. `cargo xtask package` builds the programs, says where they
# and the version are, and runs rpmbuild with this; nothing is compiled here.
#
# It belongs to the release of Fedora it was built on: another one may have
# another FFmpeg.

# There is nothing to debug a program with that was built without it.
%global debug_package %{nil}
# There is no list of changes to take a date from.
%global source_date_epoch_from_changelog 0

Name:           niquincast
Version:        %{cast_version}
Release:        1%{?dist}
Summary:        Low-latency screen streaming between computers
# What the crates that are built in leave to choose between is taken as MIT.
# Each of them is in the list of their licences, and `deny.toml` lets in no
# others.
License:        MIT AND Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND ISC AND MPL-2.0 AND OFL-1.1 AND Unicode-3.0 AND WTFPL AND Zlib
URL:            https://github.com/EduardoNiquin/NiquinCast
ExclusiveArch:  x86_64

BuildRequires:  desktop-file-utils
BuildRequires:  systemd-rpm-macros

# What the programs link, rpmbuild finds by itself, by the name and version of
# each library and not by the package. So either FFmpeg does: that of Fedora,
# and the one of RPM Fusion that decodes more.
#
# What they load when they run, it cannot see. The window needs these.
Requires:       libEGL.so.1()(64bit)
Requires:       libwayland-client.so.0()(64bit)
Requires:       libwayland-egl.so.1()(64bit)
Requires:       libxkbcommon.so.0()(64bit)
# The directory of its icon.
Requires:       hicolor-icon-theme
# And these on a desktop of X11.
Recommends:     libX11.so.6()(64bit)
Recommends:     libX11-xcb.so.1()(64bit)
Recommends:     libXcursor.so.1()(64bit)
Recommends:     libXi.so.6()(64bit)
Recommends:     libxkbcommon-x11.so.0()(64bit)
# A host asks these for the screen, the pointer and the sound. A computer that
# only shows others does without.
Recommends:     pipewire
Recommends:     xdg-desktop-portal
# NVIDIA's own, to encode and decode on the card: only for a computer that has
# its driver, as RPM Fusion packages it. There they are not part of the driver.
Recommends:     (xorg-x11-drv-nvidia-cuda-libs if xorg-x11-drv-nvidia)
%{?systemd_requires}

%description
NiquinCast shows the screen of one computer on another, with its sound, and
lets it be controlled from there with the mouse, the keyboard and gamepads.
This package has both sides, and the window from which they are used.

%install
install -Dpm 0755 -t %{buildroot}%{_bindir} "%{programs}/niquincast" "%{programs}/cast-host" "%{programs}/cast-client"
install -Dpm 0644 -t %{buildroot}%{_datadir}/applications "%{workspace}/packaging/linux/niquincast.desktop"
install -Dpm 0644 -t %{buildroot}%{_datadir}/icons/hicolor/scalable/apps "%{workspace}/packaging/icon/niquincast.svg"
install -Dpm 0644 -t %{buildroot}%{_userunitdir} "%{workspace}/packaging/linux/niquincast-host.service"
install -Dpm 0644 -t %{buildroot}%{_udevrulesdir} "%{workspace}/packaging/linux/60-niquincast-uinput.rules"
install -Dpm 0644 -t %{buildroot}%{_defaultlicensedir}/%{name} "%{workspace}/LICENSE" "%{licences}"

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/niquincast.desktop

%post
%systemd_user_post niquincast-host.service

%preun
%systemd_user_preun niquincast-host.service

%postun
%systemd_user_postun niquincast-host.service

%posttrans
# Gives the user who sits here the right over /dev/uinput now, and not only
# after they have logged in again.
udevadm control --reload >/dev/null 2>&1 || :
udevadm trigger /dev/uinput >/dev/null 2>&1 || :

%files
%license %{_defaultlicensedir}/%{name}
%{_bindir}/niquincast
%{_bindir}/cast-host
%{_bindir}/cast-client
%{_datadir}/applications/niquincast.desktop
%{_datadir}/icons/hicolor/scalable/apps/niquincast.svg
%{_userunitdir}/niquincast-host.service
%{_udevrulesdir}/60-niquincast-uinput.rules

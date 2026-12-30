#!/bin/sh
# Proves an AppImage of Onda as it was built, by running it: that it plays, that it asks nothing of the network,
# and what it carries. One line for each point; ends with an error if one of them fails.
#
#   scripts/appimage/provar.sh <file.AppImage>
#
# Everything runs in a sandbox of its own: no network but the sandbox's own loopback, no sound device, a screen
# that is only in memory, and a home folder that is thrown away. Needs bubblewrap, D-Bus, AT-SPI, Python with
# PyGObject, readelf, GStreamer (it makes the songs) and kwin_wayland or weston (the screen).
set -eu
[ "$#" -eq 1 ] && [ -f "$1" ] || { echo "usage: $0 <file.AppImage>" >&2; exit 2; }
file=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
missing=
for program in bwrap dbus-daemon python3 readelf gst-launch-1.0 gst-inspect-1.0; do
  command -v "$program" > /dev/null || missing="$missing $program"
done
command -v kwin_wayland > /dev/null || command -v weston > /dev/null || missing="$missing kwin_wayland-or-weston"
[ -z "$missing" ] || { echo "cannot prove anything here, not installed:$missing" >&2; exit 2; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/run" "$work/home"
# the sandbox's /tmp is that folder; the file comes in before the home folders are hidden
bwrap --unshare-all --die-with-parent --new-session --clearenv \
  --ro-bind / / --dev /dev --proc /proc --tmpfs /run --bind "$work" /tmp \
  --ro-bind "$file" /tmp/onda.AppImage --ro-bind "$here/provar.py" /tmp/provar.py --tmpfs /home --tmpfs /root \
  --setenv PATH /usr/local/bin:/usr/bin:/bin --setenv HOME /tmp/home --setenv XDG_RUNTIME_DIR /tmp/run \
  --setenv LC_ALL C.UTF-8 --setenv TMPDIR /tmp --chdir /tmp \
  python3 -I /tmp/provar.py "$(basename "$file")"
